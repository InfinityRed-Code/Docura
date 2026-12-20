//! PDF/A-1 has no transparency and no JPEG 2000. Pages that use either are
//! rendered through the [`Rasterizer`](crate::Rasterizer) and replaced by
//! an image plus an invisible text layer, so they look the same and stay
//! searchable. Other parts never take this path.

use std::collections::BTreeSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::content;
use crate::util::{self, deref, dict_mut};
use crate::{fonts, Ctx, PdfaError, Result};

pub fn is_standard_blend(n: &[u8]) -> bool {
    matches!(
        n,
        b"Normal" | b"Compatible" | b"Multiply" | b"Screen" | b"Overlay" | b"Darken" | b"Lighten" | b"ColorDodge"
            | b"ColorBurn" | b"HardLight" | b"SoftLight" | b"Difference" | b"Exclusion" | b"Hue" | b"Saturation"
            | b"Color" | b"Luminosity"
    )
}

/// Why a page cannot stay as it is in PDF/A-1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Transparency,
    Jpx,
    /// DeviceN colour space with more colorants than PDF/A-1 allows.
    Colorants,
}

struct Scan<'a> {
    doc: &'a Document,
    seen: BTreeSet<ObjectId>,
    reason: Option<Reason>,
}

impl Scan<'_> {
    fn gs_transparent(&self, gs: &Dictionary) -> bool {
        let d = self.doc;
        if let Some(sm) = util::get(d, gs, b"SMask") {
            if !matches!(sm, Object::Name(n) if n == b"None") {
                return true;
            }
        }
        for k in [b"CA".as_slice(), b"ca"] {
            if let Some(v) = util::get_num(d, gs, k) {
                if v < 1.0 {
                    return true;
                }
            }
        }
        match util::get(d, gs, b"BM") {
            Some(Object::Name(n)) => !(n == b"Normal" || n == b"Compatible"),
            Some(Object::Array(a)) => a.iter().any(|x| !matches!(deref(d, x), Object::Name(n) if n == b"Normal" || n == b"Compatible")),
            _ => false,
        }
    }

    fn image_bad(&self, s: &Dictionary) -> Option<Reason> {
        if s.has(b"SMask") || util::get_num(self.doc, s, b"SMaskInData").unwrap_or(0.0) > 0.0 {
            return Some(Reason::Transparency);
        }
        let jpx = match util::get(self.doc, s, b"Filter") {
            Some(Object::Name(n)) => n == b"JPXDecode",
            Some(Object::Array(a)) => a.iter().any(|x| matches!(deref(self.doc, x), Object::Name(n) if n == b"JPXDecode")),
            _ => false,
        };
        if jpx {
            return Some(Reason::Jpx);
        }
        None
    }

    /// Scan a content stream with its resources for used transparency.
    fn content(&mut self, data: &[u8], res: Option<&Dictionary>) {
        if self.reason.is_some() {
            return;
        }
        let d = self.doc;
        let mut used_gs: Vec<Vec<u8>> = Vec::new();
        let mut used_xo: Vec<Vec<u8>> = Vec::new();
        let mut used_pat: Vec<Vec<u8>> = Vec::new();
        let mut used_font: Vec<Vec<u8>> = Vec::new();
        content::visit(data, |op| {
            let first_name = || op.args.first().and_then(|a| a.as_name()).map(|n| n.to_vec());
            match op.name {
                b"gs" => used_gs.extend(first_name()),
                b"Do" => used_xo.extend(first_name()),
                b"Tf" => used_font.extend(first_name()),
                b"scn" | b"SCN" => {
                    if let Some(n) = op.args.last().and_then(|a| a.as_name()) {
                        used_pat.push(n.to_vec());
                    }
                }
                _ => {}
            }
            true
        });
        let Some(res) = res else { return };
        let sub = |key: &[u8]| util::get_dict(d, res, key);
        if let Some(gsd) = sub(b"ExtGState") {
            for n in &used_gs {
                if let Some(g) = util::get_dict(d, gsd, n) {
                    if self.gs_transparent(g) {
                        self.reason = Some(Reason::Transparency);
                        return;
                    }
                    // Soft masks are forms too, but any SMask already counts.
                }
            }
        }
        if let Some(xo) = sub(b"XObject") {
            for n in &used_xo {
                let Ok(r) = xo.get(n) else { continue };
                if let Object::Reference(id) = r {
                    if !self.seen.insert(*id) {
                        continue;
                    }
                }
                if let Object::Stream(s) = deref(d, r) {
                    match util::get_name(d, &s.dict, b"Subtype") {
                        Some(b"Image") => {
                            if let Some(why) = self.image_bad(&s.dict) {
                                self.reason = Some(why);
                                return;
                            }
                        }
                        Some(b"Form") => {
                            // A transparency group alone changes nothing
                            // without transparent content (checked below).
                            if let Some(data) = util::stream_data(s) {
                                let r = util::get_dict(d, &s.dict, b"Resources");
                                self.content(&data, r.or(Some(res)));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(pd) = sub(b"Pattern") {
            for n in &used_pat {
                let Some(p) = pd.get(n).ok() else { continue };
                if let Object::Stream(s) = deref(d, p) {
                    if let Some(data) = util::stream_data(s) {
                        let r = util::get_dict(d, &s.dict, b"Resources");
                        self.content(&data, r);
                    }
                } else if let Some(pdict) = util::dict_of(d, p) {
                    if let Some(g) = util::get_dict(d, pdict, b"ExtGState") {
                        if self.gs_transparent(g) {
                            self.reason = Some(Reason::Transparency);
                            return;
                        }
                    }
                }
            }
        }
        if let Some(fd) = sub(b"Font") {
            for n in &used_font {
                let Some(f) = util::get_dict(d, fd, n) else { continue };
                if util::get_name(d, f, b"Subtype") != Some(b"Type3".as_slice()) {
                    continue;
                }
                let r = util::get_dict(d, f, b"Resources");
                if let Some(cp) = util::get_dict(d, f, b"CharProcs") {
                    for (_, v) in cp.iter() {
                        if let Object::Stream(s) = deref(d, v) {
                            if let Some(data) = util::stream_data(s) {
                                self.content(&data, r);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Why `page` has to be rendered for PDF/A-1, if it does.
pub fn page_reason(doc: &Document, page: ObjectId) -> Option<Reason> {
    let mut scan = Scan { doc, seen: BTreeSet::new(), reason: None };
    let res = util::inherited(doc, page, b"Resources").and_then(|o| util::dict_of(doc, &o).cloned());
    let data = util::page_content(doc, page);
    scan.content(&data, res.as_ref());
    if scan.reason.is_some() {
        return scan.reason;
    }
    // Annotations: constant opacity or transparent appearances.
    for a in util::page_annots(doc, page) {
        let Some(ad) = util::dict_of(doc, &a) else { continue };
        if util::get_num(doc, ad, b"CA").map(|v| v < 1.0).unwrap_or(false) || util::get_num(doc, ad, b"ca").map(|v| v < 1.0).unwrap_or(false) {
            return Some(Reason::Transparency);
        }
        if let Some(Object::Name(bm)) = util::get(doc, ad, b"BM") {
            if !(bm == b"Normal" || bm == b"Compatible") {
                return Some(Reason::Transparency);
            }
        }
        let Some(n) = util::get_dict(doc, ad, b"AP").and_then(|ap| ap.get(b"N").ok()) else { continue };
        let streams: Vec<&Object> = match deref(doc, n) {
            Object::Stream(_) => vec![n],
            Object::Dictionary(sd) => sd.iter().map(|(_, v)| v).collect(),
            _ => Vec::new(),
        };
        for s in streams {
            if let Object::Stream(st) = deref(doc, s) {
                if let Some(data) = util::stream_data(st) {
                    let r = util::get_dict(doc, &st.dict, b"Resources");
                    scan.content(&data, r);
                    if scan.reason.is_some() {
                        return scan.reason;
                    }
                }
            }
        }
    }
    None
}

/// What the constant alpha of the graphics state lets through.
#[derive(Clone, Copy)]
struct Paint {
    fill: bool,
    stroke: bool,
    /// Text rendering mode as the content stream set it.
    mode: i64,
    type3: bool,
}

/// Text rendering mode that paints what `mode` paints through `p`.
fn visible_mode(mode: i64, p: Paint) -> i64 {
    let (base, clip) = (mode & 3, mode & 4);
    let fill = matches!(base, 0 | 2) && p.fill;
    let stroke = matches!(base, 1 | 2) && p.stroke;
    clip | match (fill, stroke) {
        (true, true) => 2,
        (true, false) => 0,
        (false, true) => 1,
        (false, false) => 3,
    }
}

/// The content stream of a page whose only transparency is a constant
/// alpha of exactly 0, rewritten so that it paints the same without it:
/// what alpha 0 hides is not painted at all. `None` when the content has
/// no such alpha or uses it in a way that is not rewritten (images, forms
/// and shadings under alpha 0, real transparency).
///
/// Office writes invisible outlines this way (`/CA 0`, then `S` or `B`),
/// on every page with a chart or a shape.
fn without_hidden_paint(doc: &Document, data: &[u8], res: &Dictionary) -> Option<Vec<u8>> {
    let states = util::get_dict(doc, res, b"ExtGState");
    let xobjects = util::get_dict(doc, res, b"XObject");
    let font_dict = util::get_dict(doc, res, b"Font");
    let mut out = Vec::with_capacity(data.len());
    let mut p = Paint {
        fill: true,
        stroke: true,
        mode: 0,
        type3: false,
    };
    let mut stack: Vec<Paint> = Vec::new();
    let (mut last, mut hidden, mut ok) = (0usize, false, true);
    content::visit(data, |op| {
        out.extend_from_slice(&data[last..op.start]);
        last = op.end;
        let name = || op.args.first().and_then(|a| a.as_name());
        let mut replace: Option<&[u8]> = None;
        match op.name {
            b"q" => stack.push(p),
            b"Q" => p = stack.pop().unwrap_or(p),
            b"gs" => {
                let Some(g) = name().and_then(|n| util::get_dict(doc, states?, n)) else {
                    ok = false;
                    return false;
                };
                let blend_normal = match util::get(doc, g, b"BM") {
                    None => true,
                    Some(Object::Name(n)) => n == b"Normal" || n == b"Compatible",
                    Some(_) => false,
                };
                let mask = matches!(util::get(doc, g, b"SMask"), Some(m) if !matches!(m, Object::Name(n) if n == b"None"));
                if mask || !blend_normal {
                    ok = false;
                    return false;
                }
                for (key, stroke) in [(b"CA".as_slice(), true), (b"ca", false)] {
                    let Some(v) = util::get_num(doc, g, key) else {
                        continue;
                    };
                    if v > 0.0 && v < 1.0 {
                        ok = false;
                        return false;
                    }
                    hidden |= v <= 0.0;
                    if stroke {
                        p.stroke = v > 0.0;
                    } else {
                        p.fill = v > 0.0;
                    }
                }
            }
            b"Tr" => p.mode = op.args.first().and_then(|a| a.as_f64()).unwrap_or(0.0) as i64,
            b"Tf" => {
                let font = name().and_then(|n| util::get_dict(doc, font_dict?, n));
                p.type3 = font.and_then(|f| util::get_name(doc, f, b"Subtype"))
                    == Some(b"Type3".as_slice());
            }
            b"S" | b"s" if !p.stroke => replace = Some(b"n"),
            b"f" | b"F" | b"f*" if !p.fill => replace = Some(b"n"),
            b"B" | b"B*" | b"b" | b"b*" if !(p.fill && p.stroke) => {
                let even_odd = op.name.ends_with(b"*");
                let close = op.name[0] == b'b';
                replace = Some(match (p.fill, p.stroke, even_odd, close) {
                    (true, false, false, _) => b"f",
                    (true, false, true, _) => b"f*",
                    (false, true, _, false) => b"S",
                    (false, true, _, true) => b"s",
                    _ => b"n",
                });
            }
            b"Tj" | b"TJ" | b"'" | b"\"" if !(p.fill && p.stroke) => {
                if p.type3 {
                    ok = false;
                    return false;
                }
                let shown = visible_mode(p.mode, p);
                if shown != p.mode {
                    out.extend_from_slice(format!("{shown} Tr ").as_bytes());
                    out.extend_from_slice(&data[op.start..op.end]);
                    out.extend_from_slice(format!(" {} Tr", p.mode).as_bytes());
                    return true;
                }
            }
            b"Do" => {
                let x = name()
                    .and_then(|n| xobjects?.get(n).ok())
                    .map(|o| deref(doc, o));
                let Some(Object::Stream(s)) = x else {
                    ok = false;
                    return false;
                };
                let form = util::get_name(doc, &s.dict, b"Subtype") == Some(b"Form".as_slice());
                // A form paints with the alpha it inherits, and without
                // resources of its own with the graphics states changed here.
                if !p.fill || (form && (!p.stroke || !s.dict.has(b"Resources"))) {
                    ok = false;
                    return false;
                }
            }
            b"sh" | b"BI" if !p.fill => {
                ok = false;
                return false;
            }
            _ => {}
        }
        out.extend_from_slice(replace.unwrap_or(&data[op.start..op.end]));
        true
    });
    out.extend_from_slice(&data[last..]);
    (ok && hidden).then_some(out)
}

/// Rewrite `page` so that a constant alpha of 0 is no longer needed, see
/// [`without_hidden_paint`]. The page gets its own resources: graphics
/// states shared with other pages and forms stay as they are.
fn drop_hidden_paint(doc: &mut Document, page: ObjectId) -> bool {
    let knockout = doc
        .objects
        .get(&page)
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| util::get_dict(doc, d, b"Group"))
        .map(|g| matches!(util::get(doc, g, b"K"), Some(Object::Boolean(true))))
        .unwrap_or(false);
    if knockout {
        return false;
    }
    let Some(mut res) =
        util::inherited(doc, page, b"Resources").and_then(|o| util::dict_of(doc, &o).cloned())
    else {
        return false;
    };
    let data = util::page_content(doc, page);
    let Some(rewritten) = without_hidden_paint(doc, &data, &res) else {
        return false;
    };
    let mut states = Dictionary::new();
    if let Some(gsd) = util::get_dict(doc, &res, b"ExtGState") {
        for (name, value) in gsd.iter() {
            let Some(g) = util::dict_of(doc, value) else {
                states.set(name.clone(), value.clone());
                continue;
            };
            let mut g = g.clone();
            for key in [b"CA".as_slice(), b"ca"] {
                if util::get_num(doc, &g, key)
                    .map(|v| v <= 0.0 || v >= 1.0)
                    .unwrap_or(false)
                {
                    g.remove(key);
                }
            }
            states.set(name.clone(), Object::Dictionary(g));
        }
    }
    res.set("ExtGState", Object::Dictionary(states));
    let cid = doc.add_object(Object::Stream(util::flate_stream(
        Dictionary::new(),
        &rewritten,
    )));
    if let Some(d) = dict_mut(doc, page) {
        d.set("Contents", Object::Reference(cid));
        d.set("Resources", Object::Dictionary(res));
    }
    true
}

pub fn run(ctx: &mut Ctx) -> Result<()> {
    if ctx.level.part() != 1 {
        return Ok(());
    }
    let pages = util::pages(&ctx.doc);
    let mut flattened = Vec::new();
    for (idx, page) in pages.iter().enumerate() {
        if page_reason(&ctx.doc, *page) == Some(Reason::Transparency) {
            drop_hidden_paint(&mut ctx.doc, *page);
        }
        let reason = page_reason(&ctx.doc, *page).or_else(|| {
            crate::spot::page_has_wide_devicen(&ctx.doc, *page, ctx.level.max_devicen_components())
                .then_some(Reason::Colorants)
        });
        if let Some(reason) = reason {
            let Some(r) = ctx.opts.rasterizer.clone() else {
                let what = match reason {
                    Reason::Transparency => "transparency",
                    Reason::Jpx => "JPEG 2000 image",
                    Reason::Colorants => "DeviceN colour space with more than 8 colorants",
                };
                return Err(PdfaError::NeedsRasterizer(format!("{what} on page {}", idx + 1)));
            };
            let raster = r
                .render_page(ctx.source, idx as u32, ctx.opts.flatten_dpi)
                .map_err(|e| PdfaError::Unsupported(format!("rendering page {} failed: {e}", idx + 1)))?;
            replace_page(ctx, *page, &raster)?;
            flattened.push(idx + 1);
        }
    }
    // Groups and constant opacity that no longer matter.
    let ids: Vec<ObjectId> = ctx.doc.objects.keys().copied().collect();
    for id in ids {
        let doc = &mut ctx.doc;
        let (has_group, is_annot) = match doc.objects.get(&id) {
            Some(Object::Dictionary(d)) => (d.has(b"Group"), d.has(b"Rect") && d.has(b"Subtype")),
            Some(Object::Stream(s)) => (s.dict.has(b"Group"), false),
            _ => (false, false),
        };
        if let Some(d) = dict_mut(doc, id) {
            if has_group {
                let transparency = match d.get(b"Group") {
                    Ok(Object::Dictionary(g)) => g.get(b"S").ok().and_then(|s| s.as_name().ok()) == Some(b"Transparency".as_slice()),
                    Ok(Object::Reference(_)) => true,
                    _ => false,
                };
                if transparency {
                    d.remove(b"Group");
                }
            }
            if is_annot {
                d.remove(b"CA");
                d.remove(b"ca");
                d.remove(b"BM");
            }
        }
    }
    if !flattened.is_empty() {
        let list: Vec<String> = flattened.iter().map(|p| p.to_string()).collect();
        ctx.report.note("pages_rendered", list.join(", "));
    }
    Ok(())
}

/// Page box corners → image placement matrix for the displayed bitmap.
pub fn placement(bx: [f64; 4], rotate: i64) -> [f64; 6] {
    let [x0, y0, x1, y1] = bx;
    let (w, h) = (x1 - x0, y1 - y0);
    match rotate {
        90 => [0.0, h, -w, 0.0, x1, y0],
        180 => [-w, 0.0, 0.0, -h, x1, y1],
        270 => [0.0, -h, w, 0.0, x0, y1],
        _ => [w, 0.0, 0.0, h, x0, y0],
    }
}

pub(crate) fn replace_page(ctx: &mut Ctx, page: ObjectId, raster: &crate::RasterPage) -> Result<()> {
    let doc = &mut ctx.doc;
    let bx = util::page_box(doc, page, b"CropBox");
    let rot = util::page_rotation(doc, page);
    let m = placement(bx, rot);

    let img = encode_image(raster, ctx.opts.recompress_images)?;
    let img_id = doc.add_object(Object::Stream(img));

    let mut c = Vec::new();
    let nums = |c: &mut Vec<u8>, v: &[f64]| {
        for x in v {
            content::write_real(c, *x);
            c.push(b' ');
        }
    };
    c.extend_from_slice(b"q ");
    nums(&mut c, &m);
    c.extend_from_slice(b"cm /Im0 Do Q\n");

    let mut res = Dictionary::new();
    let mut xo = Dictionary::new();
    xo.set("Im0", Object::Reference(img_id));
    res.set("XObject", Object::Dictionary(xo));

    // Invisible text layer.
    if !raster.words.is_empty() {
        let (font, layer) = fonts::text_layer(doc, raster, &m, ctx.level)?;
        let mut fd = Dictionary::new();
        fd.set("FT0", font);
        res.set("Font", Object::Dictionary(fd));
        c.extend_from_slice(&layer);
    }

    let cid = doc.add_object(Object::Stream(util::flate_stream(Dictionary::new(), &c)));
    // Keep only link annotations; everything else is in the bitmap.
    let kept: Vec<Object> = util::page_annots(doc, page)
        .into_iter()
        .filter(|a| util::dict_of(doc, a).and_then(|d| util::get_name(doc, d, b"Subtype")) == Some(b"Link".as_slice()))
        .collect();
    util::set_page_annots(doc, page, kept);
    if let Some(d) = dict_mut(doc, page) {
        d.set("Contents", Object::Reference(cid));
        d.set("Resources", Object::Dictionary(res));
        d.remove(b"Group");
        d.remove(b"Thumb");
    }
    Ok(())
}

/// Rendered page → image XObject (DeviceRGB). A rendered page falls under
/// the same setting as every other image: with `lossy` a JPEG that passes
/// the bounds for drawn images, without it (and when none passes) every
/// pixel as rendered.
fn encode_image(r: &crate::RasterPage, lossy: bool) -> Result<lopdf::Stream> {
    let (w, h) = (r.width as usize, r.height as usize);
    if w == 0 || h == 0 || r.rgb.len() < w * h * 3 {
        return Err(PdfaError::Unsupported("empty page rendering".into()));
    }
    crate::images::page_image(w, h, r.rgb[..w * h * 3].to_vec(), lossy)
        .ok_or_else(|| PdfaError::Unsupported("encoding the rendered page failed".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    #[test]
    fn placement_matrices() {
        let b = [0.0, 0.0, 100.0, 200.0];
        assert_eq!(placement(b, 0), [100.0, 0.0, 0.0, 200.0, 0.0, 0.0]);
        assert_eq!(placement(b, 90), [0.0, 200.0, -100.0, 0.0, 100.0, 0.0]);
        assert_eq!(placement(b, 180), [-100.0, 0.0, 0.0, -200.0, 100.0, 200.0]);
        assert_eq!(placement(b, 270), [0.0, -200.0, 100.0, 0.0, 0.0, 200.0]);
        assert!(is_standard_blend(b"Multiply") && !is_standard_blend(b"Foo"));
    }

    #[test]
    fn transparency_and_jpx_in_array_form() {
        let doc = Document::with_version("1.4");
        let scan = Scan { doc: &doc, seen: BTreeSet::new(), reason: None };
        let name = |s: &str| Object::Name(s.as_bytes().to_vec());
        assert!(scan.gs_transparent(&dictionary! { "BM" => vec![name("Multiply"), name("Normal")] }));
        assert!(!scan.gs_transparent(&dictionary! { "BM" => vec![name("Normal"), name("Compatible")] }));
        assert!(!scan.gs_transparent(&dictionary! { "BM" => "Compatible", "CA" => 1, "SMask" => "None" }));
        assert!(scan.gs_transparent(&dictionary! { "ca" => 0.5 }));
        assert!(scan.gs_transparent(&dictionary! { "SMask" => dictionary! { "S" => "Alpha" } }));
        assert!(!scan.gs_transparent(&dictionary! { "BM" => 3 }));
        assert_eq!(scan.image_bad(&dictionary! { "Filter" => vec![name("ASCIIHexDecode"), name("JPXDecode")] }), Some(Reason::Jpx));
        assert_eq!(scan.image_bad(&dictionary! { "Filter" => vec![name("FlateDecode")] }), None);
        assert_eq!(scan.image_bad(&dictionary! { "Filter" => "JPXDecode" }), Some(Reason::Jpx));
        assert_eq!(scan.image_bad(&dictionary! { "SMaskInData" => 1 }), Some(Reason::Transparency));
        assert_eq!(scan.image_bad(&dictionary! { "Filter" => 1 }), None);
    }

    #[test]
    fn translucent_annotations_need_rendering() {
        let page_with = |annot: lopdf::Dictionary| -> (Document, ObjectId) {
            let mut doc = Document::with_version("1.4");
            let page = doc.add_object(dictionary! { "Type" => "Page", "Annots" => vec![Object::Dictionary(annot)] });
            (doc, page)
        };
        for (annot, expect) in [
            (dictionary! { "Subtype" => "Square", "CA" => 0.5 }, Some(Reason::Transparency)),
            (dictionary! { "Subtype" => "Square", "ca" => 0.25 }, Some(Reason::Transparency)),
            (dictionary! { "Subtype" => "Square", "CA" => 1, "ca" => 1 }, None),
            (dictionary! { "Subtype" => "Square", "BM" => "Multiply" }, Some(Reason::Transparency)),
            (dictionary! { "Subtype" => "Square", "BM" => "Normal" }, None),
        ] {
            let (doc, page) = page_with(annot.clone());
            assert_eq!(page_reason(&doc, page), expect, "{annot:?}");
        }
    }

    #[test]
    fn page_image_encoding() {
        // A page like a photograph: a JPEG passes the bounds for drawn
        // images and is far smaller than the pixels packed without loss.
        let (w, h) = (256u32, 192u32);
        let mut rgb = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let wave = |a: f64, b: f64| {
                    (128.0 + 100.0 * (x as f64 / a).sin() * (y as f64 / b).cos()) as u8
                };
                rgb.extend_from_slice(&[wave(9.0, 7.0), wave(13.0, 11.0), wave(5.0, 17.0)]);
            }
        }
        let page = crate::RasterPage {
            width: w,
            height: h,
            rgb: rgb.clone(),
            words: Vec::new(),
        };
        let lossy = encode_image(&page, true).unwrap();
        assert_eq!(
            lossy.dict.get(b"Filter").unwrap().as_name().unwrap(),
            b"DCTDecode"
        );
        assert!(lossy.content.starts_with(&[0xFF, 0xD8]));
        // "Keep images lossless" holds for rendered pages too.
        let lossless = encode_image(&page, false).unwrap();
        assert_eq!(
            lossless.dict.get(b"Filter").unwrap().as_name().unwrap(),
            b"FlateDecode"
        );
        assert_eq!(util::stream_data(&lossless).unwrap(), rgb);
        // Noise has no JPEG within the bounds: every pixel stays.
        let mut seed = 7u32;
        let noise: Vec<u8> = (0..w * h * 3)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (seed >> 16) as u8
            })
            .collect();
        let noisy = encode_image(
            &crate::RasterPage {
                width: w,
                height: h,
                rgb: noise.clone(),
                words: Vec::new(),
            },
            true,
        )
        .unwrap();
        assert_eq!(util::stream_data(&noisy).unwrap(), noise);
        // Text on white packs better without loss than any JPEG.
        let mut text = vec![255u8; (w * h * 3) as usize];
        for i in (0..text.len()).step_by(97) {
            text[i] = 0;
        }
        let flat = encode_image(
            &crate::RasterPage {
                width: w,
                height: h,
                rgb: text,
                words: Vec::new(),
            },
            true,
        )
        .unwrap();
        assert_eq!(
            flat.dict.get(b"Filter").unwrap().as_name().unwrap(),
            b"FlateDecode"
        );
        // Too little pixel data, and a size JPEG cannot hold.
        let short = crate::RasterPage {
            width: 2,
            height: 2,
            rgb: vec![0; 5],
            words: Vec::new(),
        };
        assert!(
            matches!(encode_image(&short, true), Err(PdfaError::Unsupported(m)) if m.contains("empty"))
        );
        let wide = crate::RasterPage {
            width: 70_000,
            height: 1,
            rgb: vec![0; 210_000],
            words: Vec::new(),
        };
        assert_eq!(
            encode_image(&wide, true)
                .unwrap()
                .dict
                .get(b"Filter")
                .unwrap()
                .as_name()
                .unwrap(),
            b"FlateDecode"
        );
    }

    fn states() -> Dictionary {
        dictionary! {
            "ExtGState" => dictionary! {
                "Hide" => dictionary! { "CA" => 0 },
                "HideFill" => dictionary! { "ca" => 0 },
                "Show" => dictionary! { "CA" => 1, "ca" => 1, "BM" => "Normal" },
                "Half" => dictionary! { "ca" => 0.5 },
                "Blend" => dictionary! { "BM" => "Multiply" },
                "Mask" => dictionary! { "SMask" => dictionary! { "S" => "Alpha" } },
                "Plain" => dictionary! { "LW" => 2 },
            },
            "Font" => dictionary! { "F1" => dictionary! { "Subtype" => "Type1" }, "T3" => dictionary! { "Subtype" => "Type3" } },
            "XObject" => dictionary! {
                "Im" => Object::Stream(lopdf::Stream::new(dictionary! { "Subtype" => "Image" }, Vec::new())),
                "Fm" => Object::Stream(lopdf::Stream::new(dictionary! { "Subtype" => "Form", "Resources" => dictionary! {} }, Vec::new())),
                "Bare" => Object::Stream(lopdf::Stream::new(dictionary! { "Subtype" => "Form" }, Vec::new())),
            },
        }
    }

    fn rewritten(content: &str) -> Option<String> {
        let doc = Document::with_version("1.7");
        without_hidden_paint(&doc, content.as_bytes(), &states())
            .map(|b| String::from_utf8(b).unwrap())
    }

    #[test]
    fn paint_hidden_by_alpha_zero_is_left_out() {
        // Office: an invisible outline around a filled shape.
        assert_eq!(
            rewritten("/Hide gs 0 0 10 10 re B").unwrap(),
            "/Hide gs 0 0 10 10 re f"
        );
        assert_eq!(
            rewritten("/Hide gs 0 0 m 5 5 l S 1 1 m 2 2 l s 0 0 1 1 re b* 0 0 1 1 re B*").unwrap(),
            "/Hide gs 0 0 m 5 5 l n 1 1 m 2 2 l n 0 0 1 1 re f* 0 0 1 1 re f*"
        );
        assert_eq!(
            rewritten(
                "/HideFill gs 0 0 1 1 re f 0 0 1 1 re F 0 0 1 1 re f* 0 0 1 1 re B 0 0 1 1 re b"
            )
            .unwrap(),
            "/HideFill gs 0 0 1 1 re n 0 0 1 1 re n 0 0 1 1 re n 0 0 1 1 re S 0 0 1 1 re s"
        );
        assert_eq!(
            rewritten("/Hide gs /HideFill gs 0 0 1 1 re W n 0 0 1 1 re B").unwrap(),
            "/Hide gs /HideFill gs 0 0 1 1 re W n 0 0 1 1 re n"
        );
        // The alpha is part of the graphics state.
        assert_eq!(
            rewritten("q /Hide gs 0 0 m 1 1 l S Q 0 0 m 1 1 l S /Hide gs /Show gs 0 0 m 1 1 l S")
                .unwrap(),
            "q /Hide gs 0 0 m 1 1 l n Q 0 0 m 1 1 l S /Hide gs /Show gs 0 0 m 1 1 l S"
        );
        // Text: the rendering mode takes over what the alpha did.
        assert_eq!(
            rewritten("/Hide gs BT /F1 9 Tf 2 Tr (a) Tj [(b)] TJ ET").unwrap(),
            "/Hide gs BT /F1 9 Tf 2 Tr 0 Tr (a) Tj 2 Tr 0 Tr [(b)] TJ 2 Tr ET"
        );
        assert_eq!(
            rewritten("/HideFill gs BT /F1 9 Tf (a) ' 1 2 (b) \" ET").unwrap(),
            "/HideFill gs BT /F1 9 Tf 3 Tr (a) ' 0 Tr 3 Tr 1 2 (b) \" 0 Tr ET"
        );
        assert_eq!(
            rewritten("/Hide gs BT /F1 9 Tf (a) Tj ET").unwrap(),
            "/Hide gs BT /F1 9 Tf (a) Tj ET"
        );
        for (mode, p, expect) in [
            (2, (true, false), 0),
            (2, (false, true), 1),
            (6, (false, false), 7),
            (1, (true, false), 3),
            (0, (true, true), 0),
            (5, (true, true), 5),
        ] {
            assert_eq!(
                visible_mode(
                    mode,
                    Paint {
                        fill: p.0,
                        stroke: p.1,
                        mode,
                        type3: false
                    }
                ),
                expect,
                "{mode} {p:?}"
            );
        }
        // Images and forms that are visible stay.
        assert_eq!(rewritten("/Hide gs /Im Do").unwrap(), "/Hide gs /Im Do");
        assert_eq!(
            rewritten("/Hide gs /Show gs /Fm Do /Hide gs 0 0 m S").unwrap(),
            "/Hide gs /Show gs /Fm Do /Hide gs 0 0 m n"
        );
        // Nothing hidden: nothing to do.
        assert_eq!(rewritten("/Show gs /Plain gs 0 0 m 1 1 l S"), None);
        // Not rewritten: real transparency, hidden images, forms and
        // shadings, Type 3 text, unknown resources.
        for content in [
            "/Hide gs /Half gs 0 0 m S",
            "/Hide gs /Blend gs 0 0 m S",
            "/Hide gs /Mask gs 0 0 m S",
            "/Hide gs /Missing gs 0 0 m S",
            "/HideFill gs /Im Do",
            "/Hide gs /Fm Do",
            "/Hide gs /Show gs /Bare Do",
            "/Hide gs /Nothing Do",
            "/HideFill gs /Sh sh",
            "/HideFill gs BI /W 1 /H 1 /BPC 8 /CS /G ID x EI",
            "/Hide gs BT /T3 9 Tf 2 Tr (a) Tj ET",
        ] {
            assert_eq!(rewritten(content), None, "{content}");
        }
    }

    #[test]
    fn pages_with_hidden_paint_only_are_not_rendered() {
        let mut doc = Document::with_version("1.7");
        let shared = doc.add_object(dictionary! { "CA" => 0, "LW" => 3 });
        let content = doc.add_object(Object::Stream(lopdf::Stream::new(
            dictionary! {},
            b"/G gs 0 0 10 10 re B".to_vec(),
        )));
        let res = doc.add_object(dictionary! { "ExtGState" => dictionary! { "G" => shared, "H" => dictionary! { "ca" => 0.5 }, "N" => 3 } });
        let page = doc.add_object(
            dictionary! { "Type" => "Page", "Contents" => content, "Resources" => res },
        );
        let knockout = doc.add_object(dictionary! { "Type" => "Page", "Contents" => content, "Resources" => res, "Group" => dictionary! { "S" => "Transparency", "K" => true } });
        let bare = doc.add_object(dictionary! { "Type" => "Page", "Contents" => content });
        assert_eq!(page_reason(&doc, page), Some(Reason::Transparency));
        assert!(!drop_hidden_paint(&mut doc, knockout));
        assert!(!drop_hidden_paint(&mut doc, bare));
        assert!(drop_hidden_paint(&mut doc, page));
        assert_eq!(page_reason(&doc, page), None);
        assert_eq!(
            util::page_content(&doc, page).trim_ascii(),
            b"/G gs 0 0 10 10 re f"
        );
        // The page has its own graphics states now; the shared ones stay.
        assert!(doc
            .objects
            .get(&shared)
            .unwrap()
            .as_dict()
            .unwrap()
            .has(b"CA"));
        let own = doc
            .objects
            .get(&page)
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"Resources")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"ExtGState")
            .unwrap()
            .as_dict()
            .unwrap();
        let g = own.get(b"G").unwrap().as_dict().unwrap();
        assert!(!g.has(b"CA") && g.has(b"LW"));
        assert!(own.get(b"H").unwrap().as_dict().unwrap().has(b"ca") && own.has(b"N"));
        // Nothing left to do the second time.
        assert!(!drop_hidden_paint(&mut doc, page));
    }
}
