//! PDF/A export: the built-in converter (`pdf_pdfa`, no Ghostscript) and
//! the previous Ghostscript path, selectable in the settings.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use pdf_core::{PdfEngine, RenderRequest};
use pdf_pdfa::{Level, Options, PdfaError};
use pdf_types::{PageIndex, Rotation, ZoomLevel};
use serde::Serialize;

/// Which converter produces PDF/A files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfaEngine {
    Builtin,
    Ghostscript,
}

impl PdfaEngine {
    pub fn parse(s: &str) -> Option<PdfaEngine> {
        match s {
            "builtin" => Some(PdfaEngine::Builtin),
            "ghostscript" => Some(PdfaEngine::Ghostscript),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            PdfaEngine::Builtin => "builtin",
            PdfaEngine::Ghostscript => "ghostscript",
        }
    }
}

static ENGINE: Mutex<PdfaEngine> = Mutex::new(PdfaEngine::Builtin);

pub fn engine() -> PdfaEngine {
    *ENGINE.lock().unwrap()
}

pub fn set_engine(e: PdfaEngine) {
    *ENGINE.lock().unwrap() = e;
}

/// The converter to use for `chosen`: Ghostscript is a fallback that only
/// counts while it is installed. Without it the built-in converter does
/// the work, so that no export depends on Ghostscript.
pub fn effective_engine(chosen: PdfaEngine, ghostscript_available: bool) -> PdfaEngine {
    match chosen {
        PdfaEngine::Ghostscript if ghostscript_available => PdfaEngine::Ghostscript,
        _ => PdfaEngine::Builtin,
    }
}

/// "Keep images lossless" (Settings › PDF/A export). Off by default: the
/// built-in converter then stores photographs as JPEG.
static IMAGES_LOSSLESS: AtomicBool = AtomicBool::new(false);

pub fn images_lossless() -> bool {
    IMAGES_LOSSLESS.load(Ordering::Relaxed)
}

pub fn set_images_lossless(on: bool) {
    IMAGES_LOSSLESS.store(on, Ordering::Relaxed);
}

/// Every level the settings accept ("off" = plain PDF).
pub const LEVEL_IDS: [&str; 12] = ["off", "1a", "1b", "2a", "2b", "2u", "3a", "3b", "3u", "4", "4e", "4f"];

/// Error text the UI translates: `PDFA_ERR:<code>:<detail>`.
pub fn ui_error(code: &str, detail: impl std::fmt::Display) -> String {
    format!("PDFA_ERR:{code}:{detail}")
}

/// The detail is the cause only; the UI supplies the translated sentence.
pub fn map_error(e: &PdfaError) -> String {
    let (code, detail) = match e {
        PdfaError::PasswordRequired => ("password", ""),
        PdfaError::Parse(d) => ("parse", d.as_str()),
        PdfaError::Unsupported(d) => ("unsupported", d.as_str()),
        PdfaError::NeedsRasterizer(d) => ("render", d.as_str()),
        PdfaError::AttachmentRequired => ("attachment_required", ""),
        PdfaError::Write(d) => ("write", d.as_str()),
    };
    ui_error(code, detail)
}

#[derive(Serialize, Clone, Debug)]
pub struct NoteDto {
    pub code: String,
    pub detail: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct PdfaSaved {
    pub label: String,
    pub engine: String,
    pub notes: Vec<NoteDto>,
    /// Revision of the document that was converted (see `save_pdf_as`).
    pub revision: u64,
}

/// Renders pages with PDFium for the converter's fallback paths
/// (PDF/A-1 transparency, JPEG 2000, unrepairable fonts).
///
/// Its engine shares PDFium with the viewer's (one process-wide lock, #34),
/// so pages are rendered in strips of [`RASTER_BAND_ROWS`] rows: the viewer
/// then waits for at most one strip, not a whole 300-DPI page.
pub struct PdfiumRasterizer {
    engine: pdf_pdfium::PdfiumEngine,
}

impl PdfiumRasterizer {
    pub fn new() -> Option<Arc<PdfiumRasterizer>> {
        pdf_pdfium::PdfiumEngine::new().ok().map(|engine| Arc::new(PdfiumRasterizer { engine }))
    }
}

/// Rows per render call of the rasterizer: an A4 page at 300 DPI is ten
/// strips. A strip of a page full of transparency took ~40 ms in the
/// timing test (`pdf_pdfium` `multi_engine_stress`), the whole page ~350 ms.
const RASTER_BAND_ROWS: u32 = 384;

impl pdf_pdfa::Rasterizer for PdfiumRasterizer {
    fn render_page(&self, pdf: &[u8], page: u32, dpi: f32) -> Result<pdf_pdfa::RasterPage, String> {
        let doc = self.engine.open_bytes(pdf.to_vec()).map_err(|e| e.to_string())?;
        let zoom = (dpi / 72.0).clamp(ZoomLevel::MIN, ZoomLevel::MAX);
        let rendered = self.engine.render_in_bands(
            RenderRequest { document: doc, page: PageIndex(page), zoom: ZoomLevel(zoom), rotation: Rotation::R0 },
            RASTER_BAND_ROWS,
        );
        let runs = self.engine.page_text_layout(doc, PageIndex(page)).unwrap_or_default();
        let _ = self.engine.close(doc);
        let r = rendered.map_err(|e| e.to_string())?;
        // RGBA over white (PDFium bitmaps carry alpha for transparent areas).
        let rgb: Vec<u8> = r
            .rgba
            .chunks(4)
            .flat_map(|p| {
                let a = p[3] as u32;
                let blend = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
                [blend(p[0]), blend(p[1]), blend(p[2])]
            })
            .collect();
        let words = runs
            .into_iter()
            .map(|t| pdf_pdfa::RasterWord {
                text: t.text,
                x: t.rect_pt.x0 * zoom,
                y: t.rect_pt.y0 * zoom,
                w: (t.rect_pt.x1 - t.rect_pt.x0) * zoom,
                h: (t.rect_pt.y1 - t.rect_pt.y0) * zoom,
            })
            .collect();
        Ok(pdf_pdfa::RasterPage { width: r.width_px, height: r.height_px, rgb, words })
    }
}

/// Convert with the built-in engine.
pub fn convert_builtin(bytes: &[u8], level: &str, lang: Option<String>) -> Result<(Vec<u8>, PdfaSaved), String> {
    let lvl: Level = level.parse().map_err(|e: String| ui_error("level", e))?;
    let mut opts = Options::new(lvl);
    opts.lang = lang.filter(|l| !l.is_empty());
    opts.recompress_images = !images_lossless();
    if let Some(r) = PdfiumRasterizer::new() {
        opts = opts.with_rasterizer(r);
    }
    let t = std::time::Instant::now();
    let out = pdf_pdfa::convert(bytes, &opts).map_err(|e| map_error(&e))?;
    tracing::info!("pdfa builtin {} in {:?} ({} → {} bytes)", lvl.label(), t.elapsed(), bytes.len(), out.bytes.len());
    let saved = PdfaSaved {
        label: lvl.label(),
        engine: PdfaEngine::Builtin.id().into(),
        notes: out.report.notes.iter().map(|n| NoteDto { code: n.code.into(), detail: n.detail.clone() }).collect(),
        revision: 0,
    };
    Ok((out.bytes, saved))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    #[test]
    fn engine_and_levels() {
        assert_eq!(PdfaEngine::parse("builtin"), Some(PdfaEngine::Builtin));
        assert_eq!(PdfaEngine::parse("ghostscript").map(|e| e.id()), Some("ghostscript"));
        assert_eq!(PdfaEngine::parse("x"), None);
        // Ghostscript only while it is installed.
        assert_eq!(effective_engine(PdfaEngine::Ghostscript, true), PdfaEngine::Ghostscript);
        assert_eq!(effective_engine(PdfaEngine::Ghostscript, false), PdfaEngine::Builtin);
        assert_eq!(effective_engine(PdfaEngine::Builtin, true), PdfaEngine::Builtin);
        assert_eq!(effective_engine(PdfaEngine::Builtin, false), PdfaEngine::Builtin);
        for l in &LEVEL_IDS[1..] {
            assert!(l.parse::<Level>().is_ok(), "{l}");
        }
        assert_eq!(ui_error("password", "x"), "PDFA_ERR:password:x");
        assert_eq!(map_error(&PdfaError::AttachmentRequired), "PDFA_ERR:attachment_required:");
        assert_eq!(map_error(&PdfaError::PasswordRequired), "PDFA_ERR:password:");
        assert_eq!(map_error(&PdfaError::Parse("bad header".into())), "PDFA_ERR:parse:bad header");
        assert_eq!(map_error(&PdfaError::Unsupported("x".into())), "PDFA_ERR:unsupported:x");
        assert_eq!(map_error(&PdfaError::NeedsRasterizer("y".into())), "PDFA_ERR:render:y");
        assert_eq!(map_error(&PdfaError::Write("z".into())), "PDFA_ERR:write:z");
    }

    #[test]
    fn builtin_conversion_of_a_minimal_pdf() {
        let mut doc = lopdf::Document::with_version("1.4");
        let pages = doc.new_object_id();
        let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let content = doc.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), b"BT /F1 12 Tf 72 700 Td (Hallo) Tj ET".to_vec()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
            "Contents" => content, "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        });
        doc.objects.insert(pages, lopdf::Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", cat);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        let (out, saved) = convert_builtin(&bytes, "2u", Some("de-DE".into())).unwrap();
        assert!(out.starts_with(b"%PDF-1.7"));
        assert_eq!(saved.label, "PDF/A-2u");
        assert!(saved.notes.iter().any(|n| n.code == "fonts_embedded"));
        assert!(convert_builtin(&bytes, "9x", None).unwrap_err().starts_with("PDFA_ERR:level:"));
        assert!(convert_builtin(b"not a pdf", "2b", None).unwrap_err().starts_with("PDFA_ERR:parse:"));
        // (Same test function: PDFium is not safe to drive from parallel tests.)
        images_lossless_setting_switches_recompression_off();
    }

    /// A page with one photograph (RGB, Flate).
    fn photo_pdf() -> Vec<u8> {
        let (w, h) = (200usize, 150usize);
        let mut rgb = Vec::with_capacity(w * h * 3);
        let mut seed = 1u32;
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let v = 128.0 + 60.0 * (x as f32 / 17.0 + c as f32).sin() + 50.0 * (y as f32 / 11.0 + c as f32).cos() + (seed >> 30) as f32;
                    rgb.push(v.clamp(0.0, 255.0) as u8);
                }
            }
        }
        let mut doc = lopdf::Document::with_version("1.4");
        let pages = doc.new_object_id();
        let mut image = lopdf::Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => w as i64, "Height" => h as i64, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8 },
            rgb,
        );
        image.compress().unwrap();
        let image = doc.add_object(image);
        let content = doc.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), b"q 200 0 0 150 20 20 cm /Im1 Do Q".to_vec()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 240.into(), 190.into()],
            "Contents" => content, "Resources" => dictionary! { "XObject" => dictionary! { "Im1" => image } },
        });
        doc.objects.insert(pages, lopdf::Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", cat);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    fn images_lossless_setting_switches_recompression_off() {
        let bytes = photo_pdf();
        assert!(!images_lossless(), "recompression is the default");
        let (small, saved) = convert_builtin(&bytes, "2b", None).unwrap();
        assert!(saved.notes.iter().any(|n| n.code == "images_recompressed"), "{:?}", saved.notes);
        set_images_lossless(true);
        let lossless = convert_builtin(&bytes, "2b", None);
        set_images_lossless(false);
        let (large, saved) = lossless.unwrap();
        assert!(saved.notes.iter().all(|n| n.code != "images_recompressed"));
        assert!(small.len() * 2 < large.len(), "{} of {}", small.len(), large.len());
    }
}
