//! One `FixedPage` → one PDF page.
//!
//! The page content works in XPS units (1/96 inch, y downwards): the
//! content stream starts with a matrix that maps them to PDF points, so
//! every coordinate of the document is written as it is.

use std::collections::HashMap;
use std::fmt::Write as _;

use lopdf::{dictionary, Object};
use roxmltree::Node;

use crate::geom::{num, numbers, parse_data, parse_geometry, Matrix, Path};
use crate::package::resolve;
use crate::writer::{name, real, PageRes, Writer};
use crate::{Limits, XpsError};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Color {
    Rgb(f64, f64, f64),
    Cmyk(f64, f64, f64, f64),
    Gray(f64),
}

/// A colour with its alpha (0…1).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgba(Color, f64);

fn linear_to_srgb(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// `#RRGGBB`, `#AARRGGBB`, `sc#A,R,G,B` (scRGB), `ContextColor uri a,c…`.
fn parse_color(s: &str) -> Option<Rgba> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix('#') {
        let v = u32::from_str_radix(h, 16).ok()?;
        let byte = |shift: u32| ((v >> shift) & 0xFF) as f64 / 255.0;
        return match h.len() {
            6 => Some(Rgba(Color::Rgb(byte(16), byte(8), byte(0)), 1.0)),
            8 => Some(Rgba(Color::Rgb(byte(16), byte(8), byte(0)), byte(24))),
            _ => None,
        };
    }
    if let Some(sc) = s.strip_prefix("sc#") {
        let v = numbers(sc);
        return match v.len() {
            3 => Some(Rgba(
                Color::Rgb(
                    linear_to_srgb(v[0]),
                    linear_to_srgb(v[1]),
                    linear_to_srgb(v[2]),
                ),
                1.0,
            )),
            4 => Some(Rgba(
                Color::Rgb(
                    linear_to_srgb(v[1]),
                    linear_to_srgb(v[2]),
                    linear_to_srgb(v[3]),
                ),
                v[0].clamp(0.0, 1.0),
            )),
            _ => None,
        };
    }
    if let Some(rest) = s.strip_prefix("ContextColor") {
        // The ICC profile is not read: the channels are taken as gray, RGB
        // or CMYK by their number.
        let vals = numbers(rest.trim().split_once(' ').map_or("", |(_, v)| v));
        let a = vals.first().copied().unwrap_or(1.0).clamp(0.0, 1.0);
        let c = &vals[vals.len().min(1)..];
        return match c.len() {
            1 => Some(Rgba(Color::Gray(c[0]), a)),
            3 => Some(Rgba(Color::Rgb(c[0], c[1], c[2]), a)),
            4 => Some(Rgba(Color::Cmyk(c[0], c[1], c[2], c[3]), a)),
            _ => None,
        };
    }
    None
}

fn color_ops(c: Color, stroke: bool) -> String {
    match c {
        Color::Rgb(r, g, b) => format!(
            "{} {} {} {}\n",
            num(r),
            num(g),
            num(b),
            if stroke { "RG" } else { "rg" }
        ),
        Color::Gray(g) => format!("{} {}\n", num(g), if stroke { "G" } else { "g" }),
        Color::Cmyk(c, m, y, k) => format!(
            "{} {} {} {} {}\n",
            num(c),
            num(m),
            num(y),
            num(k),
            if stroke { "K" } else { "k" }
        ),
    }
}

fn color_components(c: Color) -> (Vec<f64>, &'static str) {
    match c {
        Color::Rgb(r, g, b) => (vec![r, g, b], "DeviceRGB"),
        Color::Gray(g) => (vec![g], "DeviceGray"),
        Color::Cmyk(c, m, y, k) => (vec![c, m, y, k], "DeviceCMYK"),
    }
}

fn to_rgb(c: Color) -> Color {
    match c {
        Color::Gray(g) => Color::Rgb(g, g, g),
        Color::Cmyk(c, m, y, k) => Color::Rgb(
            (1.0 - c) * (1.0 - k),
            (1.0 - m) * (1.0 - k),
            (1.0 - y) * (1.0 - k),
        ),
        rgb => rgb,
    }
}

/// What fills or strokes: resolved from an attribute or a property element.
enum Brush<'d, 'p> {
    Solid(Rgba),
    Node(Node<'d, 'p>),
}

struct Ctx<'w, 'a, 'd, 'p> {
    w: &'w mut Writer<'a>,
    key: String,
    out: String,
    res: PageRes,
    resources: HashMap<String, Node<'d, 'p>>,
    /// Opacity of the enclosing elements, multiplied.
    opacity: f64,
    /// Alpha in effect in the graphics state (fill, stroke), per q level.
    alpha: Vec<(u16, u16)>,
    depth: usize,
    max_depth: usize,
}

fn alpha_key(a: f64) -> u16 {
    (a.clamp(0.0, 1.0) * 1000.0).round() as u16
}

impl<'w, 'a, 'd, 'p> Ctx<'w, 'a, 'd, 'p> {
    fn q(&mut self) {
        self.out.push_str("q\n");
        let top = *self.alpha.last().unwrap_or(&(1000, 1000));
        self.alpha.push(top);
    }

    fn qq(&mut self) {
        self.out.push_str("Q\n");
        self.alpha.pop();
    }

    fn set_alpha(&mut self, fill: f64, stroke: f64) {
        let k = (alpha_key(fill), alpha_key(stroke));
        if self.alpha.last() == Some(&k) {
            return;
        }
        let id = self.w.gstate(k.0, k.1);
        let n = format!("GS{}", id.0);
        let _ = writeln!(self.out, "/{n} gs");
        self.res.gstates.insert(n, id);
        if let Some(top) = self.alpha.last_mut() {
            *top = k;
        }
    }

    fn cm(&mut self, m: &Matrix) {
        if !m.is_identity() {
            let [a, b, c, d, e, f] = m.0;
            let _ = writeln!(
                self.out,
                "{} {} {} {} {} {} cm",
                num(a),
                num(b),
                num(c),
                num(d),
                num(e),
                num(f)
            );
        }
    }

    /// `{StaticResource key}` → the element, or the attribute value as it is.
    fn lookup(&self, v: &str) -> Option<Node<'d, 'p>> {
        let inner = v.trim().strip_prefix('{')?.strip_suffix('}')?;
        let k = inner.trim().strip_prefix("StaticResource")?.trim();
        self.resources.get(k).copied()
    }

    /// Property of element `n`: attribute `attr` or child `Elem.attr`.
    fn prop(&self, n: Node<'d, 'p>, attr: &str) -> Option<PropVal<'d, 'p>> {
        if let Some(v) = n.attribute(attr) {
            if let Some(node) = self.lookup(v) {
                return Some(PropVal::Node(node));
            }
            return Some(PropVal::Text(v));
        }
        let child_name = format!("{}.{}", n.tag_name().name(), attr);
        let c = n.children().find(|c| c.tag_name().name() == child_name)?;
        c.children().find(|c| c.is_element()).map(PropVal::Node)
    }

    fn transform(&self, n: Node<'d, 'p>, attr: &str) -> Matrix {
        match self.prop(n, attr) {
            Some(PropVal::Text(t)) => Matrix::parse(t).unwrap_or(Matrix::ID),
            Some(PropVal::Node(m)) => m
                .attribute("Matrix")
                .and_then(Matrix::parse)
                .unwrap_or(Matrix::ID),
            None => Matrix::ID,
        }
    }

    fn geometry(&self, n: Node<'d, 'p>, attr: &str) -> Option<Path> {
        match self.prop(n, attr)? {
            PropVal::Text(t) => Some(parse_data(t)),
            PropVal::Node(g) if g.tag_name().name() == "PathGeometry" => Some(parse_geometry(g)),
            PropVal::Node(_) => None,
        }
    }

    fn brush(&self, n: Node<'d, 'p>, attr: &str) -> Option<Brush<'d, 'p>> {
        match self.prop(n, attr)? {
            PropVal::Text(t) => parse_color(t).map(Brush::Solid),
            PropVal::Node(b) if b.tag_name().name() == "SolidColorBrush" => {
                let Rgba(c, a) = b.attribute("Color").and_then(parse_color)?;
                Some(Brush::Solid(Rgba(c, a * opacity_of(b))))
            }
            PropVal::Node(b) => Some(Brush::Node(b)),
        }
    }

    fn clip(&mut self, n: Node<'d, 'p>) {
        if let Some(p) = self.geometry(n, "Clip") {
            p.write_pdf(&mut self.out);
            self.out
                .push_str(if p.nonzero { "W n\n" } else { "W* n\n" });
        }
    }

    fn children(&mut self, n: Node<'d, 'p>) -> Result<(), XpsError> {
        for c in n.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "Canvas" => self.canvas(c)?,
                "Path" => self.path(c),
                "Glyphs" => self.glyphs(c),
                _ => {}
            }
        }
        Ok(())
    }

    fn canvas(&mut self, n: Node<'d, 'p>) -> Result<(), XpsError> {
        self.depth += 1;
        if self.depth > self.max_depth {
            return Err(XpsError::Limit(format!(
                "Canvas nested deeper than {}",
                self.max_depth
            )));
        }
        let saved = self.opacity;
        self.opacity *= opacity_of(n);
        if self.prop(n, "OpacityMask").is_some() {
            self.w.warn("Opacity masks are not drawn");
        }
        self.q();
        let m = self.transform(n, "RenderTransform");
        self.cm(&m);
        self.clip(n);
        if self.opacity > 0.0 {
            self.children(n)?;
        }
        self.qq();
        self.opacity = saved;
        self.depth -= 1;
        Ok(())
    }

    fn path(&mut self, n: Node<'d, 'p>) {
        let Some(geo) = self.geometry(n, "Data") else {
            return;
        };
        if geo.is_empty() {
            return;
        }
        let opacity = self.opacity * opacity_of(n);
        if opacity <= 0.0 {
            return;
        }
        if self.prop(n, "OpacityMask").is_some() {
            self.w.warn("Opacity masks are not drawn");
        }
        let fill = self.brush(n, "Fill");
        let stroke = self.brush(n, "Stroke");
        if fill.is_none() && stroke.is_none() {
            return;
        }
        self.q();
        let m = self.transform(n, "RenderTransform");
        self.cm(&m);
        self.clip(n);
        match fill {
            Some(Brush::Solid(Rgba(c, a))) if a * opacity > 0.0 => {
                self.set_alpha(a * opacity, 1.0);
                self.out.push_str(&color_ops(c, false));
                geo.write_pdf(&mut self.out);
                self.out.push_str(if geo.nonzero { "f\n" } else { "f*\n" });
            }
            Some(Brush::Node(b)) => self.fill_with(b, &geo, opacity),
            _ => {}
        }
        if let Some(sb) = stroke {
            self.stroke(n, sb, &geo, opacity);
        }
        self.qq();
    }

    fn stroke(&mut self, n: Node<'d, 'p>, b: Brush<'d, 'p>, geo: &Path, opacity: f64) {
        let Rgba(c, a) = match b {
            Brush::Solid(c) => c,
            Brush::Node(node) => {
                self.w
                    .warn("Lines drawn with a gradient or image are drawn in one colour");
                match representative(node) {
                    Some(c) => c,
                    None => return,
                }
            }
        };
        if a * opacity <= 0.0 {
            return;
        }
        let t: f64 = n
            .attribute("StrokeThickness")
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.0);
        if t <= 0.0 {
            return;
        }
        let cap = |v: Option<&str>| match v {
            Some("Round") => 1,
            Some("Square") => 2,
            // Triangle has no PDF equivalent: round is closest.
            Some("Triangle") => 1,
            _ => 0,
        };
        let join = match n.attribute("StrokeLineJoin") {
            Some("Bevel") => 2,
            Some("Round") => 1,
            _ => 0,
        };
        let miter: f64 = n
            .attribute("StrokeMiterLimit")
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(10.0)
            .max(1.0);
        self.set_alpha(
            self.alpha.last().map_or(1.0, |a| a.0 as f64 / 1000.0),
            a * opacity,
        );
        self.out.push_str(&color_ops(c, true));
        let _ = writeln!(
            self.out,
            "{} w {} J {} j {} M",
            num(t),
            cap(n.attribute("StrokeStartLineCap")),
            join,
            num(miter)
        );
        if let Some(d) = n.attribute("StrokeDashArray") {
            let v: Vec<f64> = numbers(d).iter().map(|x| x * t).collect();
            if !v.is_empty() && v.iter().any(|x| *x > 0.0) {
                let off: f64 = n
                    .attribute("StrokeDashOffset")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0.0)
                    * t;
                let arr: Vec<String> = v.iter().map(|x| num(*x)).collect();
                let _ = writeln!(self.out, "[{}] {} d", arr.join(" "), num(off));
                if n.attribute("StrokeDashCap").is_some_and(|c| c != "Flat") {
                    // The dash cap replaces the line cap for the dashes.
                    let _ = writeln!(self.out, "{} J", cap(n.attribute("StrokeDashCap")));
                }
            }
        }
        geo.write_pdf(&mut self.out);
        self.out.push_str("S\n");
    }

    /// Fill `geo` with a gradient or image brush: clip to it and paint.
    fn fill_with(&mut self, b: Node<'d, 'p>, geo: &Path, opacity: f64) {
        let bo = opacity_of(b) * opacity;
        if bo <= 0.0 {
            return;
        }
        match b.tag_name().name() {
            "ImageBrush" => {
                self.q();
                geo.write_pdf(&mut self.out);
                self.out
                    .push_str(if geo.nonzero { "W n\n" } else { "W* n\n" });
                self.image_brush(b, geo, bo);
                self.qq();
            }
            "LinearGradientBrush" | "RadialGradientBrush" => {
                self.q();
                geo.write_pdf(&mut self.out);
                self.out
                    .push_str(if geo.nonzero { "W n\n" } else { "W* n\n" });
                self.gradient(b, bo);
                self.qq();
            }
            "VisualBrush" => {
                self.w.warn("Visual brushes are not drawn");
            }
            other => {
                self.w.warn(format!("Brush {other} is not drawn"));
            }
        }
    }

    fn image_brush(&mut self, b: Node<'d, 'p>, geo: &Path, opacity: f64) {
        let Some(src) = b.attribute("ImageSource") else {
            return;
        };
        if src.trim_start().starts_with('{') {
            self.w
                .warn("Colour-converted images are drawn without their colour profile");
        }
        let uri = src
            .trim()
            .trim_start_matches("{ColorConvertedBitmap")
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches('}');
        let key = resolve(&self.key, uri);
        let Some((id, (iw, ih))) = self.w.image(&key) else {
            return;
        };
        let rect = |s: Option<&str>| -> Option<[f64; 4]> {
            let v = numbers(s?);
            (v.len() == 4).then(|| [v[0], v[1], v[2], v[3]])
        };
        let bbox = geo.bbox().unwrap_or([0.0, 0.0, 0.0, 0.0]);
        let mut vbox = rect(b.attribute("Viewbox")).unwrap_or([0.0, 0.0, iw, ih]);
        if b.attribute("ViewboxUnits") == Some("RelativeToBoundingBox") {
            vbox = [vbox[0] * iw, vbox[1] * ih, vbox[2] * iw, vbox[3] * ih];
        }
        let mut vp = rect(b.attribute("Viewport")).unwrap_or([0.0, 0.0, 1.0, 1.0]);
        if b.attribute("ViewportUnits") == Some("RelativeToBoundingBox") {
            let (bw, bh) = (bbox[2] - bbox[0], bbox[3] - bbox[1]);
            vp = [
                bbox[0] + vp[0] * bw,
                bbox[1] + vp[1] * bh,
                vp[2] * bw,
                vp[3] * bh,
            ];
        }
        if vbox[2] <= 0.0 || vbox[3] <= 0.0 || vp[2] <= 0.0 || vp[3] <= 0.0 {
            return;
        }
        if b.attribute("TileMode").is_some_and(|t| t != "None") {
            self.w.warn("Tiled image brushes are drawn once");
        }
        let (sx, sy) = (vp[2] / vbox[2], vp[3] / vbox[3]);
        let (x, y, w, h) = (vp[0] - vbox[0] * sx, vp[1] - vbox[1] * sy, iw * sx, ih * sy);
        self.set_alpha(opacity, opacity);
        let t = self.transform(b, "Transform");
        self.cm(&t);
        let _ = writeln!(
            self.out,
            "{} {} {} {} re W n",
            num(vp[0]),
            num(vp[1]),
            num(vp[2]),
            num(vp[3])
        );
        // The image paints the unit square with its first row at y = 1.
        let _ = writeln!(
            self.out,
            "{} 0 0 {} {} {} cm",
            num(w),
            num(-h),
            num(x),
            num(y + h)
        );
        let n = format!("Im{}", id.0);
        let _ = writeln!(self.out, "/{n} Do");
        self.res.xobjects.insert(n, id);
    }

    fn gradient(&mut self, b: Node<'d, 'p>, opacity: f64) {
        let mut stops: Vec<(f64, Rgba)> = Vec::new();
        let stops_node = b
            .children()
            .find(|c| c.tag_name().name().ends_with(".GradientStops"));
        for s in stops_node
            .iter()
            .flat_map(|n| n.children())
            .filter(|c| c.tag_name().name() == "GradientStop")
        {
            if let (Some(o), Some(c)) = (
                s.attribute("Offset").and_then(|v| v.parse::<f64>().ok()),
                s.attribute("Color").and_then(parse_color),
            ) {
                stops.push((o, c));
            }
        }
        if stops.is_empty() {
            return;
        }
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        if b.attribute("SpreadMethod").is_some_and(|s| s != "Pad") {
            self.w
                .warn("Reflected and repeated gradients are drawn padded");
        }
        let alphas: Vec<f64> = stops.iter().map(|s| s.1 .1).collect();
        let amin = alphas.iter().cloned().fold(1.0, f64::min);
        let amax = alphas.iter().cloned().fold(0.0, f64::max);
        if amax - amin > 0.01 {
            self.w
                .warn("Gradients with varying transparency are drawn with uniform transparency");
        }
        let alpha = alphas.iter().sum::<f64>() / alphas.len() as f64 * opacity;
        if alpha <= 0.0 {
            return;
        }
        // One colour space for all stops: RGB unless all are CMYK or gray.
        let same = |f: fn(&Color) -> bool| stops.iter().all(|s| f(&s.1 .0));
        let space_all =
            if same(|c| matches!(c, Color::Cmyk(..))) || same(|c| matches!(c, Color::Gray(..))) {
                None
            } else {
                Some(())
            };
        let comp = |c: Color| {
            if space_all.is_some() {
                color_components(to_rgb(c))
            } else {
                color_components(c)
            }
        };
        let cs = comp(stops[0].1 .0).1;
        let mut funcs = Vec::new();
        let mut bounds = Vec::new();
        let mut encode = Vec::new();
        let clamp = |o: f64| o.clamp(0.0, 1.0);
        if stops.len() == 1 {
            stops.push(stops[0]);
        }
        for i in 0..stops.len() - 1 {
            let (c0, _) = comp(stops[i].1 .0);
            let (c1, _) = comp(stops[i + 1].1 .0);
            funcs.push(Object::Dictionary(dictionary! {
                "FunctionType" => 2,
                "Domain" => Object::Array(vec![real(0.0), real(1.0)]),
                "C0" => Object::Array(c0.iter().map(|v| real((v * 1000.0).round() / 1000.0)).collect()),
                "C1" => Object::Array(c1.iter().map(|v| real((v * 1000.0).round() / 1000.0)).collect()),
                "N" => 1,
            }));
            if i > 0 {
                bounds.push(real(clamp(stops[i].0)));
            }
            encode.push(real(0.0));
            encode.push(real(1.0));
        }
        let function = if funcs.len() == 1 {
            // One pair of stops: the function spans their offsets.
            let mut f = funcs.remove(0);
            if let Object::Dictionary(d) = &mut f {
                let (a, b) = (clamp(stops[0].0), clamp(stops[1].0));
                d.set(
                    "Domain",
                    Object::Array(vec![real(a), real(b.max(a + 1e-6))]),
                );
            }
            f
        } else {
            Object::Dictionary(dictionary! {
                "FunctionType" => 3,
                "Domain" => Object::Array(vec![real(clamp(stops[0].0)), real(clamp(stops[stops.len() - 1].0).max(clamp(stops[0].0) + 1e-6))]),
                "Functions" => Object::Array(funcs),
                "Bounds" => Object::Array(bounds),
                "Encode" => Object::Array(encode),
            })
        };
        let p2 = |s: Option<&str>| -> (f64, f64) {
            let v = s.map(numbers).unwrap_or_default();
            if v.len() >= 2 {
                (v[0], v[1])
            } else {
                (0.0, 0.0)
            }
        };
        let t = self.transform(b, "Transform");
        let (o0, o1) = (clamp(stops[0].0), clamp(stops[stops.len() - 1].0));
        let domain = Object::Array(vec![real(o0), real(o1.max(o0 + 1e-6))]);
        let (shading, extra) = if b.tag_name().name() == "LinearGradientBrush" {
            let (x0, y0) = p2(b.attribute("StartPoint"));
            let (x1, y1) = p2(b.attribute("EndPoint"));
            // Offsets map onto the line from start to end point.
            let lerp = |o: f64| (x0 + (x1 - x0) * o, y0 + (y1 - y0) * o);
            let (a0, b0) = lerp(o0);
            let (a1, b1) = lerp(o1);
            (
                dictionary! {
                    "ShadingType" => 2,
                    "ColorSpace" => name(cs),
                    "Coords" => Object::Array(vec![real(a0), real(b0), real(a1), real(b1)]),
                    "Domain" => domain,
                    "Function" => function,
                    "Extend" => Object::Array(vec![Object::Boolean(true), Object::Boolean(true)]),
                },
                Matrix::ID,
            )
        } else {
            let (cx, cy) = p2(b.attribute("Center"));
            let (ox, oy) = p2(b.attribute("GradientOrigin"));
            let rx: f64 = b
                .attribute("RadiusX")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0);
            let ry: f64 = b
                .attribute("RadiusY")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0);
            if rx <= 0.0 || ry <= 0.0 {
                return;
            }
            // An ellipse is a circle scaled in y about the centre.
            let k = ry / rx;
            let m = Matrix([1.0, 0.0, 0.0, k, 0.0, cy - cy * k]);
            (
                dictionary! {
                    "ShadingType" => 3,
                    "ColorSpace" => name(cs),
                    "Coords" => Object::Array(vec![real(ox), real(cy + (oy - cy) / k), real(0.0), real(cx), real(cy), real(rx)]),
                    "Domain" => domain,
                    "Function" => function,
                    "Extend" => Object::Array(vec![Object::Boolean(true), Object::Boolean(true)]),
                },
                m,
            )
        };
        self.set_alpha(alpha, alpha);
        self.cm(&t);
        self.cm(&extra);
        let id = self.w.doc.add_object(shading);
        let n = format!("Sh{}", id.0);
        let _ = writeln!(self.out, "/{n} sh");
        self.res.shadings.insert(n, id);
    }

    fn glyphs(&mut self, n: Node<'d, 'p>) {
        let opacity = self.opacity * opacity_of(n);
        if opacity <= 0.0 {
            return;
        }
        let Some(uri) = n.attribute("FontUri") else {
            return;
        };
        let (path, frag) = uri.split_once('#').unwrap_or((uri, ""));
        let face: u32 = frag.parse().unwrap_or(0);
        let font_key = resolve(&self.key, path);
        let Some(slot) = self.w.font(&font_key, face) else {
            return;
        };
        let em: f64 = n
            .attribute("FontRenderingEmSize")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);
        if em <= 0.0 {
            return;
        }
        let Rgba(color, ca) = match self.brush(n, "Fill") {
            Some(Brush::Solid(c)) => c,
            Some(Brush::Node(b)) => {
                self.w
                    .warn("Text filled with a gradient or image is drawn in one colour");
                match representative(b) {
                    Some(c) => c,
                    None => return,
                }
            }
            None => return,
        };
        if ca * opacity <= 0.0 {
            return;
        }
        let x0: f64 = n
            .attribute("OriginX")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);
        let y0: f64 = n
            .attribute("OriginY")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);
        let rtl = n
            .attribute("BidiLevel")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0)
            % 2
            == 1;
        if n.attribute("IsSideways") == Some("true") {
            self.w.warn("Sideways text is drawn upright");
        }
        let sim = n.attribute("StyleSimulations").unwrap_or("None");
        let mut text: Vec<char> = n.attribute("UnicodeString").unwrap_or("").chars().collect();
        if text.starts_with(&['{', '}']) {
            text.drain(0..2);
        }
        let glyphs = layout(
            &self.w.slots[slot].font,
            n.attribute("Indices").unwrap_or(""),
            &text,
        );
        if glyphs.is_empty() {
            return;
        }
        let res_name = self.w.slots[slot].res_name.clone();
        let font_id = self.w.slots[slot].id;
        self.res.fonts.insert(res_name.clone(), font_id);
        self.q();
        let m = self.transform(n, "RenderTransform");
        self.cm(&m);
        self.clip(n);
        self.set_alpha(ca * opacity, ca * opacity);
        self.out.push_str(&color_ops(color, false));
        let skew = if sim.contains("Italic") {
            em * 0.364
        } else {
            0.0
        };
        self.out.push_str("BT\n");
        if sim.contains("Bold") {
            self.out.push_str(&color_ops(color, true));
            let _ = writeln!(self.out, "2 Tr {} w", num(em / 30.0));
        }
        let _ = writeln!(self.out, "/{res_name} 1 Tf");
        // Positions of all glyphs; runs break where a glyph is offset
        // vertically.
        let dir = if rtl { -1.0 } else { 1.0 };
        let mut pen = x0;
        let mut run: Option<(f64, f64, String)> = None; // y, pen after last glyph, TJ body
        let flush = |out: &mut String, run: &mut Option<(f64, f64, String)>| {
            if let Some((_, _, body)) = run.take() {
                let _ = writeln!(out, "[{body}] TJ");
            }
        };
        for g in &glyphs {
            let adv = g.advance * em;
            let gx = if rtl { pen - adv } else { pen } + g.u * em * dir;
            let gy = y0 - g.v * em;
            let w_pdf = self.w.slots[slot].font.advance(g.gid) * em;
            let continues = matches!(&run, Some((ry, _, _)) if (*ry - gy).abs() < 1e-6);
            if !continues {
                flush(&mut self.out, &mut run);
                let _ = writeln!(
                    self.out,
                    "{} 0 {} {} {} {} Tm",
                    num(em),
                    num(skew),
                    num(-em),
                    num(gx),
                    num(gy)
                );
                run = Some((gy, gx, String::new()));
            }
            if let Some((_, after, body)) = run.as_mut() {
                let gap = (*after - gx) / em * 1000.0;
                if gap.abs() > 0.05 {
                    let _ = write!(body, "{}", num(gap));
                }
                let _ = write!(body, "<{:04X}>", g.gid);
                *after = gx + w_pdf;
            }
            self.w.use_glyph(slot, g.gid, g.text.as_deref());
            pen += adv * dir;
        }
        flush(&mut self.out, &mut run);
        self.out.push_str("ET\n");
        self.qq();
    }
}

enum PropVal<'d, 'p> {
    Text(&'d str),
    Node(Node<'d, 'p>),
}

fn opacity_of(n: Node) -> f64 {
    n.attribute("Opacity")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.0f64)
        .clamp(0.0, 1.0)
}

/// One colour for a brush that has to be drawn as a colour.
fn representative(b: Node) -> Option<Rgba> {
    let mut cs: Vec<Rgba> = b
        .descendants()
        .filter(|c| c.tag_name().name() == "GradientStop")
        .filter_map(|c| c.attribute("Color").and_then(parse_color))
        .collect();
    if cs.is_empty() {
        return Some(Rgba(Color::Gray(0.5), opacity_of(b)));
    }
    let n = cs.len() as f64;
    let (mut r, mut g, mut bl, mut a) = (0.0, 0.0, 0.0, 0.0);
    for Rgba(c, al) in cs.drain(..) {
        if let Color::Rgb(x, y, z) = to_rgb(c) {
            r += x;
            g += y;
            bl += z;
        }
        a += al;
    }
    Some(Rgba(
        Color::Rgb(r / n, g / n, bl / n),
        a / n * opacity_of(b),
    ))
}

struct Glyph {
    gid: u16,
    /// Advance in em.
    advance: f64,
    /// Offsets in em (u along the advance, v upwards).
    u: f64,
    v: f64,
    /// Characters this glyph stands for (first glyph of a cluster).
    text: Option<String>,
}

/// Glyphs of a `Glyphs` element from `Indices` and `UnicodeString`.
fn layout(font: &crate::font::Font, indices: &str, text: &[char]) -> Vec<Glyph> {
    let mut out = Vec::new();
    let mut ci = 0; // next character
    let entries: Vec<&str> = if indices.is_empty() {
        Vec::new()
    } else {
        indices.split(';').collect()
    };
    let mut ei = 0;
    loop {
        let entry = entries.get(ei).copied();
        if entry.is_none() && ci >= text.len() {
            break;
        }
        ei += 1;
        let mut e = entry.unwrap_or("").trim();
        // Cluster map "(c:g)": the next c characters make the next g glyphs.
        let (mut chars, mut nglyphs) = (1usize, 1usize);
        if let Some(rest) = e.strip_prefix('(') {
            if let Some((spec, tail)) = rest.split_once(')') {
                let (c, g) = spec.split_once(':').unwrap_or((spec, "1"));
                chars = c.trim().parse().unwrap_or(1);
                nglyphs = g.trim().parse().unwrap_or(1).max(1);
                e = tail;
            }
        }
        let mut cluster_text: String = text
            .get(ci..(ci + chars).min(text.len()))
            .map(|s| s.iter().collect())
            .unwrap_or_default();
        for k in 0..nglyphs {
            let field = if k == 0 {
                e
            } else {
                entries
                    .get(ei)
                    .copied()
                    .inspect(|_| ei += 1)
                    .unwrap_or("")
                    .trim()
            };
            let parts: Vec<&str> = field.split(',').collect();
            let gid = match parts
                .first()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .and_then(|s| s.parse::<u16>().ok())
            {
                Some(g) => g,
                None => match text.get(ci).and_then(|c| font.cmap.get(c)) {
                    Some(g) => *g,
                    None => {
                        if text.get(ci).is_none() {
                            break;
                        }
                        0
                    }
                },
            };
            let num_at = |i: usize| {
                parts
                    .get(i)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .and_then(|s| s.parse::<f64>().ok())
            };
            let advance = num_at(1).map_or_else(|| font.advance(gid), |a| a / 100.0);
            let u = num_at(2).unwrap_or(0.0) / 100.0;
            let v = num_at(3).unwrap_or(0.0) / 100.0;
            let t = if k == 0 {
                Some(std::mem::take(&mut cluster_text))
            } else {
                None
            };
            out.push(Glyph {
                gid,
                advance,
                u,
                v,
                text: t,
            });
        }
        ci += chars;
        if entries.is_empty() && ci >= text.len() {
            break;
        }
        if ei >= entries.len() && ci >= text.len() {
            break;
        }
        if out.len() > 1_000_000 {
            break;
        }
    }
    out
}

/// Keyed elements of a resource dictionary.
fn collect_keys<'d, 'p>(dict: Node<'d, 'p>, into: &mut HashMap<String, Node<'d, 'p>>) {
    for c in dict.children().filter(|c| c.is_element()) {
        if let Some(k) = c
            .attributes()
            .find(|a| a.name() == "Key")
            .map(|a| a.value().to_string())
        {
            into.insert(k, c);
        }
    }
}

pub fn render(w: &mut Writer, key: &str, limits: &Limits) -> Result<(), XpsError> {
    let pkg = w.pkg;
    let text = pkg.text(key)?;
    let doc =
        roxmltree::Document::parse(text).map_err(|e| XpsError::Package(format!("/{key}: {e}")))?;
    let page = doc.root_element();
    if page.tag_name().name() != "FixedPage" {
        return Err(XpsError::Package(format!("/{key}: not a FixedPage")));
    }
    let width: f64 = page
        .attribute("Width")
        .and_then(|v| v.parse().ok())
        .filter(|v: &f64| *v > 0.0)
        .ok_or_else(|| XpsError::Package(format!("/{key}: page without width")))?;
    let height: f64 = page
        .attribute("Height")
        .and_then(|v| v.parse().ok())
        .filter(|v: &f64| *v > 0.0)
        .ok_or_else(|| XpsError::Package(format!("/{key}: page without height")))?;

    // Remote resource dictionaries are parsed first, so that their nodes
    // live as long as the page.
    let res_el = page
        .children()
        .find(|c| c.tag_name().name() == "FixedPage.Resources");
    let dicts: Vec<Node> = res_el
        .iter()
        .flat_map(|r| r.children())
        .filter(|c| c.tag_name().name() == "ResourceDictionary")
        .collect();
    let remote_texts: Vec<(String, &str)> = dicts
        .iter()
        .filter_map(|d| d.attribute("Source"))
        .filter_map(|s| {
            let k = resolve(key, s);
            pkg.text(&k).ok().map(|t| (k, t))
        })
        .collect();
    let remote_docs: Vec<roxmltree::Document> = remote_texts
        .iter()
        .filter_map(|(_, t)| roxmltree::Document::parse(t).ok())
        .collect();
    let mut resources = HashMap::new();
    for d in &remote_docs {
        collect_keys(d.root_element(), &mut resources);
    }
    for d in &dicts {
        collect_keys(*d, &mut resources);
    }

    let mut ctx = Ctx {
        w,
        key: key.to_string(),
        out: String::new(),
        res: PageRes::default(),
        resources,
        opacity: 1.0,
        alpha: vec![(1000, 1000)],
        depth: 0,
        max_depth: limits.max_depth,
    };
    // XPS units (1/96 in, y down) → PDF points (1/72 in, y up).
    let _ = writeln!(ctx.out, "0.75 0 0 -0.75 0 {} cm", num(height * 0.75));
    ctx.children(page)?;
    let Ctx { w, out, res, .. } = ctx;
    w.add_page(width * 0.75, height * 0.75, &out, &res);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(
            parse_color("#ff000000"),
            Some(Rgba(Color::Rgb(0.0, 0.0, 0.0), 1.0))
        );
        assert_eq!(
            parse_color("#00a000"),
            Some(Rgba(Color::Rgb(0.0, 160.0 / 255.0, 0.0), 1.0))
        );
        let Some(Rgba(Color::Rgb(r, _, _), a)) = parse_color("sc#0.5,1,0,0") else {
            panic!()
        };
        assert!((r - 1.0).abs() < 1e-9 && (a - 0.5).abs() < 1e-9);
    }
}
