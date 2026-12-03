//! Test support: PDFium rendering, Ghostscript as reference converter, and
//! the page comparison.

#![allow(dead_code)]

pub mod synth;

use std::path::{Path, PathBuf};
use std::process::Command;

use pdf_core::{PdfEngine, RenderRequest};
use pdf_types::{PageIndex, Rotation, ZoomLevel};

pub fn engine() -> pdf_pdfium::PdfiumEngine {
    pdf_pdfium::PdfiumEngine::new().expect("pdfium")
}

pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

pub struct PdfInfo {
    /// Page sizes in points.
    pub sizes: Vec<(f32, f32)>,
    /// Text of each page as PDFium extracts it.
    pub text: Vec<String>,
    pub pages: Vec<Gray>,
}

/// Render every page so that its longer side has about `long_px` pixels.
pub fn inspect(e: &pdf_pdfium::PdfiumEngine, pdf: &[u8], long_px: f32) -> PdfInfo {
    let doc = e.open_bytes(pdf.to_vec()).expect("PDF opens");
    let n = e.page_count(doc).expect("page count");
    let mut info = PdfInfo { sizes: Vec::new(), text: Vec::new(), pages: Vec::new() };
    for p in 0..n {
        let s = e.page_size(doc, PageIndex(p)).expect("page size");
        let (w, h) = (s.width_pt, s.height_pt);
        info.sizes.push((w, h));
        let zoom = (long_px / w.max(h)).min(ZoomLevel::MAX);
        let r = e.render(RenderRequest { document: doc, page: PageIndex(p), zoom: ZoomLevel(zoom), rotation: Rotation::R0 }).expect("render");
        let px = r.rgba.chunks(4).map(|c| ((c[0] as u32 * 30 + c[1] as u32 * 59 + c[2] as u32 * 11) / 100) as u8).collect();
        info.pages.push(Gray { w: r.width_px as usize, h: r.height_px as usize, px });
        let runs = e.page_text_layout(doc, PageIndex(p)).unwrap_or_default();
        info.text.push(runs.into_iter().map(|t| t.text).collect::<Vec<_>>().join(" "));
    }
    let _ = e.close(doc);
    info
}

/// A text without white space, for comparisons that ignore how an extractor
/// places spaces and line breaks; composed (NFC) as Docura's search
/// compares it, so that "o" + U+0308 (Cambria draws "ö" so) is "ö".
pub fn squash(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    s.chars().filter(|c| !c.is_whitespace()).nfc().collect()
}

/// Glyph codes the text uses, per font, and which of them the font's
/// `ToUnicode` maps. Fonts without `ToUnicode` (no original found) are
/// not counted: that case is reported by the converter's warnings.
pub struct TextCoverage {
    /// Distinct (font, code) pairs used in fonts that have `ToUnicode`.
    pub used: usize,
    /// Those without an entry: "font: code".
    pub unmapped: Vec<String>,
}

fn to_unicode_codes(data: &[u8]) -> std::collections::HashSet<u32> {
    let s = String::from_utf8_lossy(data);
    let hex = |t: &str| u32::from_str_radix(t.trim_matches(|c| c == '<' || c == '>'), 16).ok();
    let mut codes = std::collections::HashSet::new();
    let mut mode = "";
    for line in s.lines() {
        let line = line.trim();
        if line.ends_with("beginbfchar") || line.ends_with("beginbfrange") {
            mode = if line.ends_with("beginbfchar") { "char" } else { "range" };
            continue;
        }
        if line.starts_with("end") {
            mode = "";
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        match (mode, parts.as_slice()) {
            ("char", [code, ..]) => codes.extend(hex(code)),
            ("range", [a, b, ..]) => {
                if let (Some(a), Some(b)) = (hex(a), hex(b)) {
                    codes.extend(a..=b.min(a + 0xFFFF));
                }
            }
            _ => {}
        }
    }
    codes
}

/// Which used glyphs of fonts with `ToUnicode` have no text.
pub fn text_coverage(pdf: &[u8]) -> TextCoverage {
    use lopdf::{Document, Object};
    let doc = Document::load_mem(pdf).expect("PDF parses");
    let mut used: std::collections::BTreeSet<(String, u32)> = Default::default();
    let mut mapped: std::collections::HashMap<String, Option<std::collections::HashSet<u32>>> = Default::default();
    for (_, page) in doc.get_pages() {
        let fonts = doc.get_page_fonts(page).unwrap_or_default();
        let content = doc.get_and_decode_page_content(page).expect("content");
        let mut font: Option<(String, bool)> = None;
        for op in content.operations {
            match op.operator.as_str() {
                "Tf" => {
                    let key = op.operands.first().and_then(|o| o.as_name().ok()).map(|n| n.to_vec()).unwrap_or_default();
                    font = fonts.get(&key).map(|f| {
                        let base = f.get(b"BaseFont").and_then(|b| b.as_name()).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
                        let wide = f.get(b"Subtype").and_then(|s| s.as_name()).ok() == Some(&b"Type0"[..]);
                        mapped.entry(base.clone()).or_insert_with(|| {
                            f.get(b"ToUnicode").ok().and_then(|r| r.as_reference().ok()).and_then(|id| doc.get_object(id).ok()).and_then(|o| o.as_stream().ok()).and_then(|s| s.decompressed_content().ok()).map(|d| to_unicode_codes(&d))
                        });
                        (base, wide)
                    });
                }
                "Tj" | "TJ" | "'" | "\"" => {
                    let Some((base, wide)) = &font else { continue };
                    let mut strings = Vec::new();
                    for o in &op.operands {
                        match o {
                            Object::String(s, _) => strings.push(s.clone()),
                            Object::Array(a) => strings.extend(a.iter().filter_map(|x| x.as_str().ok().map(|s| s.to_vec()))),
                            _ => {}
                        }
                    }
                    for s in strings {
                        let codes: Vec<u32> = if *wide { s.chunks(2).map(|c| (c[0] as u32) << 8 | *c.get(1).unwrap_or(&0) as u32).collect() } else { s.iter().map(|b| *b as u32).collect() };
                        // Glyph 0 (.notdef) stands for nothing.
                        for c in codes.into_iter().filter(|c| !(*wide && *c == 0)) {
                            used.insert((base.clone(), c));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut cov = TextCoverage { used: 0, unmapped: Vec::new() };
    for (base, code) in used {
        let Some(Some(codes)) = mapped.get(&base) else { continue };
        cov.used += 1;
        if !codes.contains(&code) {
            cov.unmapped.push(format!("{base}: {code:04X}"));
        }
    }
    cov
}

pub struct Diff {
    /// Mean absolute difference of the smoothed pages, 0–255.
    pub mean: f64,
    /// Share of cells that differ clearly.
    pub bad: f64,
}

/// Compare two renderings of the same page. Both are averaged over cells of
/// `cell` pixels first: converters place glyph edges and line joins a
/// fraction of a pixel apart, which is no difference to the reader.
pub fn diff(a: &Gray, b: &Gray, cell: usize) -> Diff {
    let (w, h) = (a.w.min(b.w), a.h.min(b.h));
    let (cw, ch) = (w / cell, h / cell);
    if cw == 0 || ch == 0 {
        return Diff { mean: 255.0, bad: 1.0 };
    }
    let avg = |g: &Gray, cx: usize, cy: usize| -> f64 {
        let mut s = 0u32;
        for y in 0..cell {
            let row = (cy * cell + y) * g.w + cx * cell;
            s += g.px[row..row + cell].iter().map(|v| *v as u32).sum::<u32>();
        }
        s as f64 / (cell * cell) as f64
    };
    let (mut total, mut bad) = (0.0, 0usize);
    for cy in 0..ch {
        for cx in 0..cw {
            let d = (avg(a, cx, cy) - avg(b, cx, cy)).abs();
            total += d;
            if d > 40.0 {
                bad += 1;
            }
        }
    }
    Diff { mean: total / (cw * ch) as f64, bad: bad as f64 / (cw * ch) as f64 }
}

pub fn save_png(g: &Gray, path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Some(img) = image::GrayImage::from_raw(g.w as u32, g.h as u32, g.px.clone()) {
        let _ = img.save(path);
    }
}

/// Ghostscript, when installed: `DOCURA_GS`, the usual Windows location, or
/// `gs` on the path.
pub fn ghostscript() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DOCURA_GS").map(PathBuf::from) {
        return p.exists().then_some(p);
    }
    if cfg!(windows) {
        let base = std::env::var_os("ProgramFiles").map(PathBuf::from)?.join("gs");
        let mut found: Vec<PathBuf> = std::fs::read_dir(base).ok()?.flatten().map(|e| e.path().join("bin").join("gswin64c.exe")).filter(|p| p.exists()).collect();
        found.sort();
        return found.pop();
    }
    Command::new("gs").arg("--version").output().ok().filter(|o| o.status.success()).map(|_| PathBuf::from("gs"))
}

pub fn out_dir(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("target").join("pdf_ps-tests").join(name);
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Convert with Ghostscript, as the app does.
pub fn gs_convert(gs: &Path, ps: &[u8], name: &str) -> Result<Vec<u8>, String> {
    let dir = out_dir("gs");
    let (input, output) = (dir.join(format!("{name}.ps")), dir.join(format!("{name}.pdf")));
    std::fs::write(&input, ps).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&output);
    let o = Command::new(gs).args(["-dBATCH", "-dNOPAUSE", "-dQUIET", "-sDEVICE=pdfwrite"]).arg(format!("-sOutputFile={}", output.display())).arg(&input).output().map_err(|e| e.to_string())?;
    let pdf = std::fs::read(&output).map_err(|_| format!("Ghostscript wrote nothing: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))?;
    let _ = std::fs::remove_file(&input);
    Ok(pdf)
}

pub struct Verdict {
    pub name: String,
    pub pages: usize,
    pub worst_mean: f64,
    pub worst_bad: f64,
    pub problems: Vec<String>,
}

/// Convert `ps` with both converters and compare page count, page sizes and
/// the rendered pages.
pub fn compare(e: &pdf_pdfium::PdfiumEngine, gs: &Path, name: &str, ps: &[u8], opts: &pdf_ps::Options, max_mean: f64, max_bad: f64) -> (Verdict, Option<(PdfInfo, PdfInfo)>) {
    let mut v = Verdict { name: name.to_string(), pages: 0, worst_mean: 0.0, worst_bad: 0.0, problems: Vec::new() };
    let ours = match pdf_ps::convert(ps, opts) {
        Ok(o) => o,
        Err(e) => {
            v.problems.push(format!("pdf_ps failed: {e}"));
            return (v, None);
        }
    };
    std::fs::write(out_dir("ours").join(format!("{name}.pdf")), &ours.pdf).ok();
    let reference = match gs_convert(gs, ps, name) {
        Ok(r) => r,
        Err(e) => {
            v.problems.push(format!("Ghostscript failed: {e}"));
            return (v, None);
        }
    };
    let (a, b) = (inspect(e, &ours.pdf, 1400.0), inspect(e, &reference, 1400.0));
    v.pages = a.sizes.len();
    if a.sizes.len() != b.sizes.len() {
        v.problems.push(format!("{} pages, Ghostscript {}", a.sizes.len(), b.sizes.len()));
        return (v, Some((a, b)));
    }
    for (n, (sa, sb)) in a.sizes.iter().zip(&b.sizes).enumerate() {
        if (sa.0 - sb.0).abs() > 0.5 || (sa.1 - sb.1).abs() > 0.5 {
            v.problems.push(format!("page {}: size {:?}, Ghostscript {:?}", n + 1, sa, sb));
        }
    }
    for (n, (pa, pb)) in a.pages.iter().zip(&b.pages).enumerate() {
        let d = diff(pa, pb, 4);
        v.worst_mean = v.worst_mean.max(d.mean);
        v.worst_bad = v.worst_bad.max(d.bad);
        if d.mean > max_mean || d.bad > max_bad {
            v.problems.push(format!("page {}: differs from Ghostscript (mean {:.2}, clearly different cells {:.3} %)", n + 1, d.mean, d.bad * 100.0));
            let dir = out_dir("diff");
            save_png(pa, &dir.join(format!("{name}-p{}-ours.png", n + 1)));
            save_png(pb, &dir.join(format!("{name}-p{}-gs.png", n + 1)));
        }
    }
    (v, Some((a, b)))
}
