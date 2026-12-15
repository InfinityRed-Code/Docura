//! Geometry: matrices, the abbreviated path syntax of XPS (`M 1,2 L 3,4 z`,
//! with `F0`/`F1` for the fill rule) and `PathGeometry` elements, all turned
//! into moves, lines and cubic Béziers.

use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [f64; 6]);

impl Matrix {
    pub const ID: Matrix = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    pub fn is_identity(&self) -> bool {
        *self == Matrix::ID
    }

    /// `"m11,m12,m21,m22,dx,dy"`.
    pub fn parse(s: &str) -> Option<Matrix> {
        let v: Vec<f64> = numbers(s);
        (v.len() == 6).then(|| Matrix([v[0], v[1], v[2], v[3], v[4], v[5]]))
    }
}

pub fn numbers(s: &str) -> Vec<f64> {
    s.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .filter_map(|t| t.parse().ok())
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move(f64, f64),
    Line(f64, f64),
    Cubic(f64, f64, f64, f64, f64, f64),
    Close,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    pub segs: Vec<Seg>,
    /// Nonzero winding (`F1`) rather than even-odd (`F0`, the default).
    pub nonzero: bool,
}

impl Path {
    pub fn transform(&mut self, m: &Matrix) {
        if m.is_identity() {
            return;
        }
        for s in &mut self.segs {
            match s {
                Seg::Move(x, y) | Seg::Line(x, y) => (*x, *y) = m.apply(*x, *y),
                Seg::Cubic(a, b, c, d, e, f) => {
                    (*a, *b) = m.apply(*a, *b);
                    (*c, *d) = m.apply(*c, *d);
                    (*e, *f) = m.apply(*e, *f);
                }
                Seg::Close => {}
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        !self
            .segs
            .iter()
            .any(|s| matches!(s, Seg::Line(..) | Seg::Cubic(..)))
    }

    /// Bounding box of the points (control points included): x0, y0, x1, y1.
    pub fn bbox(&self) -> Option<[f64; 4]> {
        let mut b: Option<[f64; 4]> = None;
        let mut add = |x: f64, y: f64| {
            b = Some(match b {
                None => [x, y, x, y],
                Some([a, c, d, e]) => [a.min(x), c.min(y), d.max(x), e.max(y)],
            });
        };
        for s in &self.segs {
            match *s {
                Seg::Move(x, y) | Seg::Line(x, y) => add(x, y),
                Seg::Cubic(a, b2, c, d, e, f) => {
                    add(a, b2);
                    add(c, d);
                    add(e, f);
                }
                Seg::Close => {}
            }
        }
        b
    }

    /// PDF path construction operators.
    pub fn write_pdf(&self, out: &mut String) {
        for s in &self.segs {
            match *s {
                Seg::Move(x, y) => {
                    let _ = writeln!(out, "{} {} m", num(x), num(y));
                }
                Seg::Line(x, y) => {
                    let _ = writeln!(out, "{} {} l", num(x), num(y));
                }
                Seg::Cubic(a, b, c, d, e, f) => {
                    let _ = writeln!(
                        out,
                        "{} {} {} {} {} {} c",
                        num(a),
                        num(b),
                        num(c),
                        num(d),
                        num(e),
                        num(f)
                    );
                }
                Seg::Close => out.push_str("h\n"),
            }
        }
    }
}

/// A number for a content stream: at most 3 decimals, no trailing zeros.
pub fn num(v: f64) -> String {
    if !v.is_finite() {
        return "0".into();
    }
    let r = (v * 1000.0).round() / 1000.0;
    if r.fract() == 0.0 && r.abs() < 1e15 {
        return format!("{}", r as i64);
    }
    let mut s = format!("{r:.3}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

/// Builds a path while tracking the current point and the start of the
/// figure, for the relative commands and for smooth curves.
struct Builder {
    p: Path,
    cur: (f64, f64),
    start: (f64, f64),
    /// Last cubic / quadratic control point, for `S` / `T`.
    last_cubic: Option<(f64, f64)>,
    last_quad: Option<(f64, f64)>,
}

impl Builder {
    fn new() -> Self {
        Builder {
            p: Path::default(),
            cur: (0.0, 0.0),
            start: (0.0, 0.0),
            last_cubic: None,
            last_quad: None,
        }
    }
    fn move_to(&mut self, x: f64, y: f64) {
        self.p.segs.push(Seg::Move(x, y));
        self.cur = (x, y);
        self.start = (x, y);
        self.last_cubic = None;
        self.last_quad = None;
    }
    fn line_to(&mut self, x: f64, y: f64) {
        self.p.segs.push(Seg::Line(x, y));
        self.cur = (x, y);
        self.last_cubic = None;
        self.last_quad = None;
    }
    fn cubic(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, x: f64, y: f64) {
        self.p.segs.push(Seg::Cubic(x1, y1, x2, y2, x, y));
        self.cur = (x, y);
        self.last_cubic = Some((x2, y2));
        self.last_quad = None;
    }
    fn quad(&mut self, qx: f64, qy: f64, x: f64, y: f64) {
        let (x0, y0) = self.cur;
        self.p.segs.push(Seg::Cubic(
            x0 + 2.0 / 3.0 * (qx - x0),
            y0 + 2.0 / 3.0 * (qy - y0),
            x + 2.0 / 3.0 * (qx - x),
            y + 2.0 / 3.0 * (qy - y),
            x,
            y,
        ));
        self.cur = (x, y);
        self.last_quad = Some((qx, qy));
        self.last_cubic = None;
    }
    fn close(&mut self) {
        self.p.segs.push(Seg::Close);
        self.cur = self.start;
        self.last_cubic = None;
        self.last_quad = None;
    }
    /// SVG-style elliptical arc to (x, y).
    #[allow(clippy::too_many_arguments)]
    fn arc(&mut self, rx: f64, ry: f64, rot_deg: f64, large: bool, sweep: bool, x: f64, y: f64) {
        let (x0, y0) = self.cur;
        if (x0 - x).abs() < 1e-9 && (y0 - y).abs() < 1e-9 {
            return;
        }
        let (mut rx, mut ry) = (rx.abs(), ry.abs());
        if rx < 1e-9 || ry < 1e-9 {
            self.line_to(x, y);
            return;
        }
        let phi = rot_deg.to_radians();
        let (sin, cos) = phi.sin_cos();
        let dx = (x0 - x) / 2.0;
        let dy = (y0 - y) / 2.0;
        let x1p = cos * dx + sin * dy;
        let y1p = -sin * dx + cos * dy;
        let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
        if lambda > 1.0 {
            let s = lambda.sqrt();
            rx *= s;
            ry *= s;
        }
        let num_ = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
        let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
        let mut coef = if den.abs() < 1e-12 {
            0.0
        } else {
            (num_ / den).max(0.0).sqrt()
        };
        if large == sweep {
            coef = -coef;
        }
        let cxp = coef * rx * y1p / ry;
        let cyp = -coef * ry * x1p / rx;
        let cx = cos * cxp - sin * cyp + (x0 + x) / 2.0;
        let cy = sin * cxp + cos * cyp + (y0 + y) / 2.0;
        let ang = |ux: f64, uy: f64, vx: f64, vy: f64| {
            let d = (ux * vx + uy * vy) / ((ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt());
            let a = d.clamp(-1.0, 1.0).acos();
            if ux * vy - uy * vx < 0.0 {
                -a
            } else {
                a
            }
        };
        let theta1 = ang(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
        let mut dtheta = ang(
            (x1p - cxp) / rx,
            (y1p - cyp) / ry,
            (-x1p - cxp) / rx,
            (-y1p - cyp) / ry,
        );
        if !sweep && dtheta > 0.0 {
            dtheta -= std::f64::consts::TAU;
        } else if sweep && dtheta < 0.0 {
            dtheta += std::f64::consts::TAU;
        }
        let n = (dtheta.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
        let step = dtheta / n as f64;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let pt = |t: f64| {
            let (s, c) = t.sin_cos();
            (
                cx + rx * c * cos - ry * s * sin,
                cy + rx * c * sin + ry * s * cos,
            )
        };
        let der = |t: f64| {
            let (s, c) = t.sin_cos();
            (-rx * s * cos - ry * c * sin, -rx * s * sin + ry * c * cos)
        };
        let mut t = theta1;
        for i in 0..n {
            let t2 = t + step;
            let (p0x, p0y) = pt(t);
            let (d0x, d0y) = der(t);
            let (p3x, p3y) = if i + 1 == n { (x, y) } else { pt(t2) };
            let (d3x, d3y) = der(t2);
            self.cubic(
                p0x + k * d0x,
                p0y + k * d0y,
                p3x - k * d3x,
                p3y - k * d3y,
                p3x,
                p3y,
            );
            t = t2;
        }
    }
}

/// Tokens of the abbreviated syntax: command letters and numbers.
enum Tok {
    Cmd(char),
    Num(f64),
}

fn tokens(s: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c.is_ascii_whitespace() || c == ',' {
            i += 1;
        } else if c.is_ascii_alphabetic() && !(c == 'e' || c == 'E') {
            out.push(Tok::Cmd(c));
            i += 1;
        } else {
            let start = i;
            if b[i] == b'+' || b[i] == b'-' {
                i += 1;
            }
            let mut dot = false;
            while i < b.len() {
                let d = b[i];
                if d.is_ascii_digit() {
                    i += 1;
                } else if d == b'.' && !dot {
                    dot = true;
                    i += 1;
                } else if (d == b'e' || d == b'E') && i + 1 < b.len() {
                    i += 1;
                    if b[i] == b'+' || b[i] == b'-' {
                        i += 1;
                    }
                } else {
                    break;
                }
            }
            if i == start {
                i += 1;
                continue;
            }
            if let Ok(v) = s[start..i].parse() {
                out.push(Tok::Num(v));
            }
        }
    }
    out
}

/// Parse the abbreviated geometry syntax.
pub fn parse_data(s: &str) -> Path {
    let toks = tokens(s);
    let mut b = Builder::new();
    let mut i = 0;
    let mut cmd = ' ';
    let take = |i: &mut usize, n: usize| -> Option<Vec<f64>> {
        let mut v = Vec::with_capacity(n);
        for k in 0..n {
            match toks.get(*i + k) {
                Some(Tok::Num(x)) => v.push(*x),
                _ => return None,
            }
        }
        *i += n;
        Some(v)
    };
    while i < toks.len() {
        if let Tok::Cmd(c) = toks[i] {
            cmd = c;
            i += 1;
            match c {
                'F' => {
                    if let Some(Tok::Num(v)) = toks.get(i) {
                        b.p.nonzero = *v != 0.0;
                        i += 1;
                    }
                    continue;
                }
                'z' | 'Z' => {
                    b.close();
                    continue;
                }
                _ => {}
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { b.cur } else { (0.0, 0.0) };
        match cmd.to_ascii_uppercase() {
            'M' => {
                let Some(v) = take(&mut i, 2) else { break };
                b.move_to(ox + v[0], oy + v[1]);
                // Further pairs after a move are lines.
                cmd = if rel { 'l' } else { 'L' };
            }
            'L' => {
                let Some(v) = take(&mut i, 2) else { break };
                b.line_to(ox + v[0], oy + v[1]);
            }
            'H' => {
                let Some(v) = take(&mut i, 1) else { break };
                let y = b.cur.1;
                b.line_to(ox + v[0], y);
            }
            'V' => {
                let Some(v) = take(&mut i, 1) else { break };
                let x = b.cur.0;
                b.line_to(x, oy + v[0]);
            }
            'C' => {
                let Some(v) = take(&mut i, 6) else { break };
                b.cubic(
                    ox + v[0],
                    oy + v[1],
                    ox + v[2],
                    oy + v[3],
                    ox + v[4],
                    oy + v[5],
                );
            }
            'S' => {
                let Some(v) = take(&mut i, 4) else { break };
                let (cx, cy) = b.cur;
                let (x1, y1) = match b.last_cubic {
                    Some((px, py)) => (2.0 * cx - px, 2.0 * cy - py),
                    None => (cx, cy),
                };
                b.cubic(x1, y1, ox + v[0], oy + v[1], ox + v[2], oy + v[3]);
            }
            'Q' => {
                let Some(v) = take(&mut i, 4) else { break };
                b.quad(ox + v[0], oy + v[1], ox + v[2], oy + v[3]);
            }
            'T' => {
                let Some(v) = take(&mut i, 2) else { break };
                let (cx, cy) = b.cur;
                let (qx, qy) = match b.last_quad {
                    Some((px, py)) => (2.0 * cx - px, 2.0 * cy - py),
                    None => (cx, cy),
                };
                b.quad(qx, qy, ox + v[0], oy + v[1]);
            }
            'A' => {
                let Some(v) = take(&mut i, 7) else { break };
                b.arc(
                    v[0],
                    v[1],
                    v[2],
                    v[3] != 0.0,
                    v[4] != 0.0,
                    ox + v[5],
                    oy + v[6],
                );
            }
            _ => {
                // Unknown command or stray number: skip it.
                i += 1;
            }
        }
    }
    b.p
}

fn pairs(s: &str) -> Vec<(f64, f64)> {
    numbers(s)
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| (c[0], c[1]))
        .collect()
}

/// A `PathGeometry` element (with `PathFigure` children or a `Figures`
/// attribute in abbreviated syntax).
pub fn parse_geometry(n: roxmltree::Node) -> Path {
    let mut p = match n.attribute("Figures") {
        Some(f) => parse_data(f),
        None => Path::default(),
    };
    if let Some(r) = n.attribute("FillRule") {
        p.nonzero = r == "NonZero";
    }
    for fig in n.children().filter(|c| c.tag_name().name() == "PathFigure") {
        let mut b = Builder::new();
        let start = fig
            .attribute("StartPoint")
            .map(pairs)
            .and_then(|v| v.first().copied())
            .unwrap_or((0.0, 0.0));
        b.move_to(start.0, start.1);
        for seg in fig.children().filter(|c| c.is_element()) {
            match seg.tag_name().name() {
                "PolyLineSegment" => {
                    for (x, y) in seg.attribute("Points").map(pairs).unwrap_or_default() {
                        b.line_to(x, y);
                    }
                }
                "PolyBezierSegment" => {
                    for c in seg
                        .attribute("Points")
                        .map(pairs)
                        .unwrap_or_default()
                        .as_chunks::<3>()
                        .0
                    {
                        b.cubic(c[0].0, c[0].1, c[1].0, c[1].1, c[2].0, c[2].1);
                    }
                }
                "PolyQuadraticBezierSegment" => {
                    for c in seg
                        .attribute("Points")
                        .map(pairs)
                        .unwrap_or_default()
                        .as_chunks::<2>()
                        .0
                    {
                        b.quad(c[0].0, c[0].1, c[1].0, c[1].1);
                    }
                }
                "ArcSegment" => {
                    let pt = seg
                        .attribute("Point")
                        .map(pairs)
                        .and_then(|v| v.first().copied())
                        .unwrap_or((0.0, 0.0));
                    let sz = seg
                        .attribute("Size")
                        .map(pairs)
                        .and_then(|v| v.first().copied())
                        .unwrap_or((0.0, 0.0));
                    let rot = seg
                        .attribute("RotationAngle")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0.0);
                    let large = seg.attribute("IsLargeArc") == Some("true");
                    let sweep = seg.attribute("SweepDirection") == Some("Clockwise");
                    b.arc(sz.0, sz.1, rot, large, sweep, pt.0, pt.1);
                }
                _ => {}
            }
        }
        if fig.attribute("IsClosed") == Some("true") {
            b.close();
        }
        p.segs.extend(b.p.segs);
    }
    if let Some(m) = n.attribute("Transform").and_then(Matrix::parse) {
        p.transform(&m);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abbreviated_syntax() {
        let p = parse_data("F1 M 57.6,249.6 L 576,288 300,300 z");
        assert!(p.nonzero);
        assert_eq!(
            p.segs,
            vec![
                Seg::Move(57.6, 249.6),
                Seg::Line(576.0, 288.0),
                Seg::Line(300.0, 300.0),
                Seg::Close
            ]
        );
        let p = parse_data("M0,0 h10 v10 H0 z m 5,5 l1-1");
        assert!(!p.nonzero);
        assert_eq!(p.segs[1], Seg::Line(10.0, 0.0));
        assert_eq!(p.segs[2], Seg::Line(10.0, 10.0));
        assert_eq!(p.segs[5], Seg::Move(5.0, 5.0));
        assert_eq!(p.segs[6], Seg::Line(6.0, 4.0));
        let p = parse_data("M 0,0 C 0,31.84 -42.88,57.6 -96,57.6 -148.96,57.6 -192,31.84 -192,0");
        assert_eq!(p.segs.len(), 3);
    }

    #[test]
    fn arc_ends_on_its_point() {
        let p = parse_data("M 0,0 A 10,10 0 0 1 20,0");
        let Some(Seg::Cubic(.., x, y)) = p.segs.last().copied() else {
            panic!()
        };
        assert!((x - 20.0).abs() < 1e-9 && y.abs() < 1e-9);
        // A half circle through (10, ±10): the middle control points bulge.
        let b = p.bbox().unwrap();
        assert!(b[3] > 9.0 || b[1] < -9.0);
    }

    #[test]
    fn numbers_for_content() {
        assert_eq!(num(1.0), "1");
        assert_eq!(num(0.12345), "0.123");
        assert_eq!(num(-0.0001), "0");
        assert_eq!(num(250.5), "250.5");
    }
}
