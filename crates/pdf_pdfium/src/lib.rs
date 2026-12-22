//! Concrete `PdfEngine` implementation backed by `pdfium-render`.
//!
//! PDFium is one process-wide library and not thread-safe. The `Pdfium`
//! binding is leaked to `'static`, and every call into it — from any
//! engine — is serialised through one process-wide lock ([`PDFIUM_LOCK`]),
//! so engines can be shared across async handlers and several engines can
//! exist side by side (viewer, PDF/A rasterizer) while the native work
//! still runs one call at a time. See [`PdfiumEngine::lock`] for the lock
//! order.
//!
//! Performance strategy: parse each PDF **once** on open, keep the
//! `PdfDocument` resident (lifetime extended to `'static` by leaking the
//! underlying byte buffer), and reuse it for every later render / text /
//! link / search / attachment call. Closing a doc reclaims the bytes.
//!
//! Binding strategy: look for a bundled `pdfium.dll` / `libpdfium.so` in
//! `./vendor/pdfium`, `./`, or `../vendor/pdfium`; fall back to the system
//! library.
//!
//! Coordinate convention on the outward API: all `RectPt` values are in
//! PDF points with a **top-left origin** (y grows downward). PDFium's
//! native coord system is bottom-left; conversion happens here.

use unicode_normalization::UnicodeNormalization;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use parking_lot::{Mutex, MutexGuard, ReentrantMutex, ReentrantMutexGuard};
use pdf_core::{CoreError, CoreResult, PdfEngine, RenderRequest, RenderedPage};
use pdf_types::{
    AttachmentInfo, CharBox, DocMetadata, DocPermissions, DocumentId, FormFieldInfo, FormFieldKind,
    LinkTarget, OutlineNode, PageIndex, PageLink, PageSize, RectPt, Rotation, SearchHit,
    SearchQuery, TextRun,
};
use pdfium_render::prelude::*;

#[cfg(windows)]
mod print_win;
mod fontmatch;
mod forms;
mod notes;
mod proxy;
mod text_boost;
mod textedit;

/// Control characters PDFium emits for glyphs without a Unicode mapping
/// (e.g. U+0002), plus the non-characters U+FFFE/U+FFFF. They are invalid
/// in XML exports and useless for display/selection. Tab/CR/LF stay —
/// they carry line structure in extracted text.
fn is_garbage_char(c: char) -> bool {
    (c < '\u{20}' && c != '\t' && c != '\r' && c != '\n') || c == '\u{FFFE}' || c == '\u{FFFF}'
}

struct SyncPdfium(Pdfium);

// SAFETY: Every call into PDFium, from every engine, is made while holding
// `PDFIUM_LOCK`. Nothing touches `Pdfium` (or a handle made from it) without
// that lock, so exposing a `&Pdfium` across threads is safe in this crate's
// usage.
unsafe impl Sync for SyncPdfium {}
unsafe impl Send for SyncPdfium {}

static PDFIUM: OnceLock<SyncPdfium> = OnceLock::new();

/// The one lock for every call into PDFium, process-wide: library init,
/// document open/close, page load, rendering, text, editing, saving and
/// the drop of every PDFium handle. A per-engine lock is not enough —
/// PDFium keeps global state (font cache, page/parser modules, last error),
/// and two engines calling it at once crash the process (#34).
/// pdfium-render's own `thread_safe` feature only guards library
/// initialisation, not the calls.
///
/// Re-entrant, so that a thread already holding it can take it again (a
/// document dropped inside an engine call, icon pages loaded while a page
/// renders, `shared_pdfium` called from `LoadedDoc::load`). parking_lot
/// locks do not poison: a panic inside one call releases the lock on unwind
/// and later calls work as before.
///
/// Held per engine call (one page render, one page's text, one open), never
/// across a multi-page job, so a background engine (PDF/A rasterizer)
/// delays the viewer by at most one such call.
static PDFIUM_LOCK: ReentrantMutex<()> = ReentrantMutex::new(());

/// Hold PDFium for the calls that follow; see [`PDFIUM_LOCK`].
fn pdfium_lock() -> ReentrantMutexGuard<'static, ()> {
    PDFIUM_LOCK.lock()
}

fn shared_pdfium() -> CoreResult<&'static Pdfium> {
    if let Some(p) = PDFIUM.get() {
        return Ok(&p.0);
    }
    // One thread binds and initialises the library. Two at once would both
    // initialise it, and dropping the copy that lost would shut the library
    // down under the one in use (seen as a hang when two conversions started
    // their fallback renderer at the same moment).
    let _pdfium = pdfium_lock();
    if let Some(p) = PDFIUM.get() {
        return Ok(&p.0);
    }
    let bindings = bind_to_bundled().or_else(|_| {
        Pdfium::bind_to_system_library()
            .map_err(|e| CoreError::Engine(format!("pdfium system bind: {e}")))
    })?;
    let _ = PDFIUM.set(SyncPdfium(Pdfium::new(bindings)));
    Ok(&PDFIUM.get().expect("pdfium initialised").0)
}

fn bind_to_bundled() -> CoreResult<Box<dyn PdfiumLibraryBindings>> {
    let mut candidates: Vec<PathBuf> = vec![
        PathBuf::from("./vendor/pdfium"),
        PathBuf::from("."),
        PathBuf::from("../vendor/pdfium"),
        PathBuf::from("../../vendor/pdfium"),
        PathBuf::from("../../../vendor/pdfium"),
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            candidates.insert(0, exe_dir.to_path_buf());
            candidates.push(exe_dir.join("resources"));
            candidates.push(exe_dir.join("resources/vendor/pdfium"));
            // Linux packages (deb, rpm, AppImage) put the binary in usr/bin and
            // the Tauri resources in usr/lib/<productName>.
            #[cfg(target_os = "linux")]
            candidates.push(exe_dir.join("../lib/Docura PDF/resources"));
            candidates.push(exe_dir.join("../../../vendor/pdfium"));
            candidates.push(exe_dir.join("../../../../vendor/pdfium"));
        }
    }
    for dir in &candidates {
        let path = Pdfium::pdfium_platform_library_name_at_path(dir);
        if let Ok(b) = Pdfium::bind_to_library(&path) {
            tracing::info!("bound to PDFium at {}", path.display());
            return Ok(b);
        }
    }
    Err(CoreError::Engine(
        "PDFium not found; place pdfium.dll (Linux: libpdfium.so) in vendor/pdfium or next to the executable".into(),
    ))
}

/// A `PdfDocument` together with the leaked byte buffer it borrows.
/// Dropping it tears down the handle before reclaiming the bytes.
struct LoadedDoc {
    doc: Option<PdfDocument<'static>>,
    bytes_raw: *mut [u8],
}

impl LoadedDoc {
    fn load(bytes: Vec<u8>, password: Option<&str>) -> Result<Self, PdfiumError> {
        let _pdfium = pdfium_lock();
        let pdfium = shared_pdfium()
            .map_err(|_| PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::Unknown))?;
        let bytes_raw: *mut [u8] = Box::into_raw(bytes.into_boxed_slice());
        // SAFETY: `bytes_raw` stays alive until this LoadedDoc is dropped,
        // which first drops the document borrowing it.
        let bytes_static: &'static [u8] = unsafe { &*bytes_raw };
        match pdfium.load_pdf_from_byte_slice(bytes_static, password) {
            Ok(d) => Ok(Self { doc: Some(d), bytes_raw }),
            Err(e) => {
                // SAFETY: nothing borrows the buffer any more.
                unsafe { drop(Box::from_raw(bytes_raw)) };
                Err(e)
            }
        }
    }
}

impl Drop for LoadedDoc {
    fn drop(&mut self) {
        // Closing the document is a PDFium call. Callers normally hold the
        // lock already (re-entrant then); this covers every other path.
        let _pdfium = pdfium_lock();
        self.doc.take();
        // SAFETY: allocated by `Box::into_raw` in `load`; the document that
        // borrowed it was dropped just above.
        unsafe { drop(Box::from_raw(self.bytes_raw)) };
    }
}

/// Tiled render copies of a document with huge raster images (see
/// `proxy`): used for renders above `low_scale`, coarsest level first.
struct HiDoc {
    /// `(max_zoom, doc)`: the zoom up to which the level is screen-sharp.
    levels: Vec<(f32, LoadedDoc)>,
    low_scale: f32,
}

impl HiDoc {
    /// Coarsest level that is still sharp at `zoom` (else the finest).
    fn level_for(&self, zoom: f32) -> Option<(usize, &LoadedDoc)> {
        self.levels
            .iter()
            .enumerate()
            .find(|(_, (max, _))| zoom <= max * 1.01)
            .or_else(|| self.levels.iter().enumerate().next_back())
            .map(|(i, (_, d))| (i, d))
    }
}

/// Per-document state. Owns the leaked byte buffer and the resident
/// `PdfDocument`. Dropping this entry tears down the document handle and
/// reclaims the bytes.
///
/// For documents with huge raster images (scanned plans) `doc` is the
/// downsampled render proxy, `hi` the tiled resolution pyramid and `orig`
/// the untouched file bytes (what `document_bytes` hands out for saving,
/// signing and mutations).
struct DocEntry {
    doc: Option<PdfDocument<'static>>,
    bytes_raw: *mut [u8],
    orig: Option<Vec<u8>>,
    hi: Option<HiDoc>,
    page_count: u32,
    // Per-page sizes resolved lazily on first access. `None` = not yet
    // fetched. Opening a 500-page PDF no longer blocks on N sequential
    // page-size queries.
    sizes: Vec<Option<PageSize>>,
    // Outline built lazily on first request. `None` = not yet walked.
    outline: Option<Vec<OutlineNode>>,
    // Colours of the sticky notes PDFium reports none for; read from the
    // file when the first such note is drawn (see `notes`).
    note_colors: std::cell::OnceCell<notes::NoteColors>,
}

impl Drop for DocEntry {
    fn drop(&mut self) {
        // Tear down the PDFium handle (and the pyramid levels, which drop
        // after this) under the PDFium lock; re-entrant when the caller
        // holds it already, as `close`/`reload_bytes`/engine drop do.
        let _pdfium = pdfium_lock();
        self.hi.take();
        // Tear down the PDFium handle before releasing its backing bytes.
        self.doc.take();
        // SAFETY: `bytes_raw` came from `Box::into_raw` on open and has not
        // been freed elsewhere. The `PdfDocument` that borrowed this slice
        // has just been dropped above.
        unsafe {
            drop(Box::from_raw(self.bytes_raw));
        }
    }
}

struct Inner {
    docs: HashMap<DocumentId, DocEntry>,
    note_icons: notes::IconCache,
}

// SAFETY: All access to `Inner` is serialised through
// `PdfiumEngine::inner: Mutex<Inner>`, and every use of the `PdfDocument`s
// it holds additionally through `PDFIUM_LOCK` (see `PdfiumEngine::lock`),
// so only one thread ever touches these handles at a time. The raw
// `*mut [u8]` in `DocEntry` is not shared.
unsafe impl Send for Inner {}

pub struct PdfiumEngine {
    inner: Mutex<Inner>,
}

/// This engine's state with PDFium held: `PDFIUM_LOCK` first, then the
/// engine's own mutex (see [`PdfiumEngine::lock`]). Fields drop in
/// declaration order, so the engine mutex is released before PDFium.
struct Locked<'a> {
    inner: MutexGuard<'a, Inner>,
    _pdfium: ReentrantMutexGuard<'static, ()>,
}

impl std::ops::Deref for Locked<'_> {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.inner
    }
}

impl std::ops::DerefMut for Locked<'_> {
    fn deref_mut(&mut self) -> &mut Inner {
        &mut self.inner
    }
}

/// Input for [`DocEntry::load`], prepared without any lock.
struct Prepared {
    bytes: Vec<u8>,
    password: Option<String>,
    proxies: Option<proxy::RenderProxies>,
}

impl DocEntry {
    /// The pure-Rust part of opening: documents with huge raster images get
    /// render proxies. No PDFium and no lock — it can take seconds, and the
    /// viewer must keep rendering meanwhile.
    fn prepare(bytes: Vec<u8>, password: Option<String>) -> Prepared {
        let proxies = if password.is_none() { proxy::build(&bytes) } else { None };
        Prepared { bytes, password, proxies }
    }

    /// Load a prepared document into PDFium. Holds `PDFIUM_LOCK` throughout
    /// (also for the error paths, which drop half-loaded documents).
    fn load(prepared: Prepared) -> Result<Self, PdfiumError> {
        let _pdfium = pdfium_lock();
        let Prepared { bytes, password, proxies } = prepared;
        let password = password.as_deref();
        let (main, orig, hi) = match proxies {
            Some(p) => {
                let low = LoadedDoc::load(p.low, None);
                let levels: Result<Vec<(f32, LoadedDoc)>, PdfiumError> = p
                    .levels
                    .into_iter()
                    .map(|(z, b)| LoadedDoc::load(b, None).map(|d| (z, d)))
                    .collect();
                match (low, levels) {
                    (Ok(low), Ok(levels)) if !levels.is_empty() => (
                        low,
                        Some(bytes),
                        Some(HiDoc { levels, low_scale: p.low_scale }),
                    ),
                    (low, levels) => {
                        tracing::warn!(
                            "render proxies failed to load (low ok={}, levels ok={}); rendering the original",
                            low.is_ok(),
                            levels.is_ok()
                        );
                        (LoadedDoc::load(bytes, password)?, None, None)
                    }
                }
            }
            None => (LoadedDoc::load(bytes, password)?, None, None),
        };
        // Hand the document/buffer pair over to the entry, whose own Drop
        // frees them from now on.
        let mut main = std::mem::ManuallyDrop::new(main);
        let doc = main.doc.take();
        let page_count = doc.as_ref().map(|d| d.pages().len() as u32).unwrap_or(0);
        Ok(DocEntry {
            doc,
            bytes_raw: main.bytes_raw,
            orig,
            hi,
            page_count,
            sizes: vec![None; page_count as usize],
            outline: None,
            note_colors: std::cell::OnceCell::new(),
        })
    }

    /// The file as opened (not a render proxy).
    fn file_bytes(&self) -> &[u8] {
        match &self.orig {
            Some(orig) => orig,
            // SAFETY: `bytes_raw` is live until the entry is dropped.
            None => unsafe { &*self.bytes_raw },
        }
    }

    fn note_colors(&self) -> &notes::NoteColors {
        self.note_colors.get_or_init(|| notes::read_note_colors(self.file_bytes()))
    }

    /// Document to render at `zoom`: above the downsampled proxy's
    /// sharpness limit the coarsest pyramid level that is still sharp,
    /// else the resident document.
    fn render_doc(&self, zoom: f32) -> Option<&PdfDocument<'static>> {
        match self.hi_level(zoom) {
            Some((_, d)) => d.doc.as_ref(),
            None => self.doc.as_ref(),
        }
    }

    /// Pyramid level (index, doc) used at `zoom`, if any.
    fn hi_level(&self, zoom: f32) -> Option<(usize, &LoadedDoc)> {
        match &self.hi {
            Some(hi) if zoom > hi.low_scale * 1.01 => hi.level_for(zoom),
            _ => None,
        }
    }
}

impl PdfiumEngine {
    pub fn new() -> CoreResult<Self> {
        shared_pdfium()?;
        Ok(Self {
            inner: Mutex::new(Inner {
                docs: HashMap::new(),
                note_icons: notes::IconCache::default(),
            }),
        })
    }

    /// Engine state for a method that calls PDFium.
    ///
    /// Lock order: `PDFIUM_LOCK` first, then this engine's mutex. Nothing
    /// may wait for `PDFIUM_LOCK` while holding an engine mutex without
    /// it; methods that need no PDFium (`page_count`, `document_bytes`,
    /// `detail_scale`) take the engine mutex alone and never PDFium inside
    /// it, so they cannot deadlock with this order either. Taking
    /// `PDFIUM_LOCK` again while holding it (drops, icon loads) does not
    /// wait: it is re-entrant. An engine method must not call another
    /// method of the same engine while holding this (the engine mutex is
    /// not re-entrant; none does).
    fn lock(&self) -> Locked<'_> {
        let pdfium = pdfium_lock();
        Locked { inner: self.inner.lock(), _pdfium: pdfium }
    }

    /// Render a page like [`PdfEngine::render`], but in horizontal strips of
    /// `band_rows` rows, one engine call (and one hold of the PDFium lock)
    /// each. For background jobs such as the PDF/A rasterizer: every other
    /// engine, above all the viewer's, then waits for at most one strip
    /// instead of a whole high-resolution page (#34). The strips are the
    /// region renderer's (`render_region`, the same one the viewer uses for
    /// tiles), stitched to the size `render` would return. Pages wider
    /// than the region renderer allows are rendered whole.
    pub fn render_in_bands(&self, req: RenderRequest, band_rows: u32) -> CoreResult<RenderedPage> {
        const MAX_REGION: u32 = 8192;
        // Anti-aliased edges that cross a strip's first or last row come out
        // slightly different there (the rasteriser clips at the bitmap), so
        // every strip is drawn with a few rows of overlap that are dropped.
        const OVERLAP: u32 = 4;
        let size = self.page_size(req.document, req.page)?;
        let (dw, dh) = match req.rotation {
            Rotation::R90 | Rotation::R270 => (size.height_pt, size.width_pt),
            Rotation::R0 | Rotation::R180 => (size.width_pt, size.height_pt),
        };
        // Same rounding as `render` (pdfium-render) and `render_region`.
        let w = (dw * req.zoom.0).round();
        let h = (dh * req.zoom.0).round();
        let band = band_rows.min(MAX_REGION - 2 * OVERLAP);
        if band == 0 || !(1.0..=MAX_REGION as f32).contains(&w) || h <= band as f32 {
            return self.render(req);
        }
        let (w, h) = (w as u32, h as u32);
        let row_bytes = w as usize * 4;
        let mut rgba = Vec::with_capacity(row_bytes * h as usize);
        let mut y = 0;
        while y < h {
            let rows = band.min(h - y);
            let top = y.saturating_sub(OVERLAP);
            let bottom = (y + rows + OVERLAP).min(h);
            let strip = self.render_region(req, 0, top as i32, w, bottom - top)?;
            let skip = (y - top) as usize * row_bytes;
            rgba.extend_from_slice(&strip.rgba[skip..skip + rows as usize * row_bytes]);
            y += rows;
        }
        Ok(RenderedPage { width_px: w, height_px: h, rgba })
    }
}

impl Drop for PdfiumEngine {
    fn drop(&mut self) {
        // Close the documents and icon pages still open in this engine under
        // the PDFium lock, while other engines may be working. `&mut self`:
        // no other thread can be inside this engine any more.
        let _pdfium = pdfium_lock();
        let inner = self.inner.get_mut();
        inner.docs.clear();
        inner.note_icons = notes::IconCache::default();
    }
}

/// How to map raw PDF user-space coordinates (what PDFium reports for text,
/// links and widgets) into the *displayed* top-origin space (what PDFium
/// renders and the UI works in). Two effects are folded in:
///  - the page bounding box (CropBox ∩ MediaBox) may not start at (0,0)
///    — print marks, scans;
///  - a persistent /Rotate turns the rendered bitmap while the reported
///    coordinates stay in the unrotated page space.
#[derive(Clone, Copy, Debug)]
struct PageView {
    left: f32,
    top: f32,
    /// Unrotated view-box size.
    w: f32,
    h: f32,
    /// Page /Rotate in degrees (0/90/180/270).
    rot: i32,
}

fn page_view(page: &PdfPage) -> PageView {
    let (left, top, w, h) = page
        .boundaries()
        .bounding()
        .map(|b| {
            (
                b.bounds.left().value,
                b.bounds.top().value,
                b.bounds.right().value - b.bounds.left().value,
                b.bounds.top().value - b.bounds.bottom().value,
            )
        })
        .unwrap_or((0.0, page.height().value, page.width().value, page.height().value));
    let rot = match page.rotation() {
        Ok(PdfPageRenderRotation::Degrees90) => 90,
        Ok(PdfPageRenderRotation::Degrees180) => 180,
        Ok(PdfPageRenderRotation::Degrees270) => 270,
        _ => 0,
    };
    PageView { left, top, w, h, rot }
}

fn rect_to_top_origin(rect: PdfRect, pv: &PageView) -> RectPt {
    // Unrotated top-origin coordinates relative to the view box…
    let x0 = rect.left().value - pv.left;
    let x1 = rect.right().value - pv.left;
    let y0 = pv.top - rect.top().value;
    let y1 = pv.top - rect.bottom().value;
    // …then rotate into display orientation.
    match pv.rot {
        90 => RectPt { x0: pv.h - y1, y0: x0, x1: pv.h - y0, y1: x1 },
        180 => RectPt { x0: pv.w - x1, y0: pv.h - y1, x1: pv.w - x0, y1: pv.h - y0 },
        270 => RectPt { x0: y0, y0: pv.w - x1, x1: y1, y1: pv.w - x0 },
        _ => RectPt { x0, y0, x1, y1 },
    }
}

fn password_error<E: std::fmt::Display>(e: E, had_password: bool) -> CoreError {
    let msg = e.to_string().to_ascii_lowercase();
    if msg.contains("password") {
        if had_password {
            CoreError::PasswordIncorrect
        } else {
            CoreError::PasswordRequired
        }
    } else {
        CoreError::Engine(format!("open: {e}"))
    }
}

/// Strengthens the text in `smooth` with `hard`, the same rendering with
/// text not anti-aliased (see [`text_boost`]).
fn boost_text(bindings: &dyn PdfiumLibraryBindings, smooth: &PdfBitmap, hard: &PdfBitmap) {
    let (width, height) = (smooth.width() as usize, smooth.height() as usize);
    if hard.width() as usize != width || hard.height() as usize != height || width == 0 || height == 0 {
        return;
    }
    let (a, b) = (bindings.get_handle_from_bitmap(smooth), bindings.get_handle_from_bitmap(hard));
    // SAFETY: both bitmaps are live for this call and not touched by anyone
    // else (the engine lock is held); PDFium owns `stride * height` bytes
    // behind each buffer, and the two buffers are different allocations.
    unsafe {
        let (stride, stride_b) = (bindings.FPDFBitmap_GetStride(a), bindings.FPDFBitmap_GetStride(b));
        let (pa, pb) = (bindings.FPDFBitmap_GetBuffer(a) as *mut u8, bindings.FPDFBitmap_GetBuffer(b) as *const u8);
        if stride <= 0 || stride != stride_b || pa.is_null() || pb.is_null() {
            return;
        }
        let len = stride as usize * height;
        let smooth = std::slice::from_raw_parts_mut(pa, len);
        let hard = std::slice::from_raw_parts(pb, len);
        text_boost::boost(smooth, hard, width, height, stride as usize);
    }
}

impl PdfiumEngine {
    /// [`PdfEngine::render`]; `screen`: for the page view (stronger text,
    /// see [`text_boost`]), and with it whether text is anti-aliased per
    /// colour stripe, see [`PdfEngine::render_screen`].
    fn render_page(&self, req: RenderRequest, screen: Option<bool>) -> CoreResult<RenderedPage> {
        let lcd = screen == Some(true);
        proxy::full_speed();
        let t_lock = std::time::Instant::now();
        let mut inner = self.lock();
        let lock_t = t_lock.elapsed();
        let Inner { docs, note_icons } = &mut *inner;
        let entry = docs.get(&req.document).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.render_doc(req.zoom.0).ok_or(CoreError::DocumentNotLoaded)?;
        let t_page = std::time::Instant::now();
        let page = document
            .pages()
            .get(req.page.0 as i32)
            .map_err(|e| CoreError::Engine(format!("page: {e}")))?;
        let page_t = t_page.elapsed();
        let rot = match req.rotation {
            Rotation::R0 => PdfPageRenderRotation::None,
            Rotation::R90 => PdfPageRenderRotation::Degrees90,
            Rotation::R180 => PdfPageRenderRotation::Degrees180,
            Rotation::R270 => PdfPageRenderRotation::Degrees270,
        };
        let config = |smooth_text: bool| PdfRenderConfig::new()
            .scale_page_by_factor(req.zoom.0)
            .rotate(rot, true)
            // The note icons are drawn into the same bitmap, in this order.
            .set_reverse_byte_order(true)
            // PDFium anti-aliases per colour stripe only into a bitmap
            // without an alpha channel.
            .set_format(if lcd { PdfBitmapFormat::BGRx } else { PdfBitmapFormat::BGRA })
            .use_lcd_text_rendering(lcd)
            .set_text_smoothing(smooth_text);
        let t_render = std::time::Instant::now();
        // Sticky-note icons are painted here, upright (see `notes`).
        let bindings = document.bindings();
        let page_handle = bindings.get_handle_from_page(&page);
        let sticky =
            notes::HiddenNotes::hide(bindings, page_handle, req.page.0, || entry.note_colors());
        let bitmap = page
            .render_with_config(&config(true))
            .map_err(|e| CoreError::Engine(format!("render: {e}")))?;
        if screen.is_some() && req.zoom.0 <= text_boost::MAX_ZOOM {
            // Stronger text (see `text_boost`), before anything else is
            // drawn on top.
            let hard = page
                .render_with_config(&config(false))
                .map_err(|e| CoreError::Engine(format!("render: {e}")))?;
            boost_text(bindings, &bitmap, &hard);
        }
        sticky.draw(
            note_icons,
            bindings.get_handle_from_bitmap(&bitmap),
            page_handle,
            (0, 0),
            (bitmap.width(), bitmap.height()),
            req.rotation as i32,
            req.zoom.0,
            true,
        );
        drop(sticky);
        let render_t = t_render.elapsed();
        let width = bitmap.width() as u32;
        let height = bitmap.height() as u32;
        let t_bytes = std::time::Instant::now();
        let rgba = bitmap.as_rgba_bytes();
        tracing::info!(
            "pdfium::render page={} zoom={:.2} {}x{} lock_wait={:?} page_open={:?} render={:?} rgba_copy={:?}",
            req.page.0, req.zoom.0, width, height,
            lock_t, page_t, render_t, t_bytes.elapsed()
        );
        Ok(RenderedPage {
            width_px: width,
            height_px: height,
            rgba,
        })
    }

    /// [`PdfEngine::render_region`]; `screen` as in [`Self::render_page`].
    fn render_page_region(&self, req: RenderRequest, x: i32, y: i32, width: u32, height: u32, screen: Option<bool>) -> CoreResult<RenderedPage> {
        let lcd = screen == Some(true);
        if width == 0 || height == 0 || width > 8192 || height > 8192 {
            return Err(CoreError::Engine(format!("bad region size {width}x{height}")));
        }
        proxy::full_speed();
        let mut inner = self.lock();
        let Inner { docs, note_icons } = &mut *inner;
        let entry = docs.get(&req.document).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.render_doc(req.zoom.0).ok_or(CoreError::DocumentNotLoaded)?;
        let t = std::time::Instant::now();
        let page = document
            .pages()
            .get(req.page.0 as i32)
            .map_err(|e| CoreError::Engine(format!("page: {e}")))?;
        let (rot, swap) = match req.rotation {
            Rotation::R0 => (0, false),
            Rotation::R90 => (1, true),
            Rotation::R180 => (2, false),
            Rotation::R270 => (3, true),
        };
        let (pw, ph) = (page.width().value, page.height().value);
        let (dw, dh) = if swap { (ph, pw) } else { (pw, ph) };
        let full_w = (dw * req.zoom.0).round() as i32;
        let full_h = (dh * req.zoom.0).round() as i32;
        let bindings = document.bindings();
        // (Without an alpha channel for sub-pixel text, as in `render_page`.)
        let format = if lcd { PdfBitmapFormat::BGRx } else { PdfBitmapFormat::BGRA };
        let bitmap = PdfBitmap::empty(width as i32, height as i32, format)
            .map_err(|e| CoreError::Engine(format!("bitmap: {e}")))?;
        let bmp = bindings.get_handle_from_bitmap(&bitmap);
        // SAFETY: `bmp` is the bitmap created above, `width`×`height` in size.
        unsafe { bindings.FPDFBitmap_FillRect(bmp, 0, 0, width as i32, height as i32, 0xFFFF_FFFF) };
        // Draw the whole page shifted by (-x, -y): PDFium clips to the
        // bitmap and skips page objects (image tiles) outside it entirely.
        const FPDF_ANNOT: i32 = 0x01;
        const FPDF_LCD_TEXT: i32 = 0x02;
        let flags = if lcd { FPDF_ANNOT | FPDF_LCD_TEXT } else { FPDF_ANNOT };
        let page_handle = bindings.get_handle_from_page(&page);
        // Sticky-note icons are painted here, upright (see `notes`).
        let sticky =
            notes::HiddenNotes::hide(bindings, page_handle, req.page.0, || entry.note_colors());
        // SAFETY: `bmp` and `page_handle` are live; PDFium clips to the bitmap.
        unsafe { bindings.FPDF_RenderPageBitmap(bmp, page_handle, -x, -y, full_w, full_h, rot, flags) };
        if screen.is_some() && req.zoom.0 <= text_boost::MAX_ZOOM {
            // Stronger text (see `text_boost`), before widgets and icons.
            const FPDF_RENDER_NO_SMOOTHTEXT: i32 = 0x1000;
            let hard = PdfBitmap::empty(width as i32, height as i32, format)
                .map_err(|e| CoreError::Engine(format!("bitmap: {e}")))?;
            let hard_bmp = bindings.get_handle_from_bitmap(&hard);
            // SAFETY: as above, for the second bitmap of the same size.
            unsafe {
                bindings.FPDFBitmap_FillRect(hard_bmp, 0, 0, width as i32, height as i32, 0xFFFF_FFFF);
                bindings.FPDF_RenderPageBitmap(hard_bmp, page_handle, -x, -y, full_w, full_h, rot, flags | FPDF_RENDER_NO_SMOOTHTEXT);
            }
            boost_text(bindings, &bitmap, &hard);
        }
        // Form fields are not part of that: PDFium draws widgets only through
        // the form module (as `render` does via pdfium-render).
        if document.form().is_some() {
            forms::draw_widgets(bindings, document, bmp, page_handle, (-x, -y), (full_w, full_h), rot, flags);
        }
        sticky.draw(note_icons, bmp, page_handle, (-x, -y), (full_w, full_h), rot, req.zoom.0, false);
        drop(sticky);
        let rgba = bitmap.as_rgba_bytes();
        tracing::info!(
            "pdfium::render_region page={} zoom={:.2} at {x},{y} {width}x{height} of {full_w}x{full_h} level={:?} t={:?}",
            req.page.0,
            req.zoom.0,
            entry.hi_level(req.zoom.0).map(|(i, _)| i),
            t.elapsed()
        );
        Ok(RenderedPage { width_px: width, height_px: height, rgba })
    }
}

impl PdfEngine for PdfiumEngine {
    fn open_bytes_with_password(
        &self,
        bytes: Vec<u8>,
        password: Option<String>,
    ) -> CoreResult<DocumentId> {
        shared_pdfium()?;
        let bytes_len = bytes.len();
        let had_password = password.is_some();
        let t_load = std::time::Instant::now();
        // Proxies first, without any lock; then parse under the lock. (Before
        // #34 the parse ran outside every lock: two documents opening at once
        // failed with "FormatError" or crashed.)
        let prepared = DocEntry::prepare(bytes, password);
        let mut inner = self.lock();
        let entry = DocEntry::load(prepared).map_err(|e| password_error(e, had_password))?;
        tracing::info!(
            "pdfium::open bytes={:.1}MB load={:?} pages={} proxied={}",
            bytes_len as f64 / 1024.0 / 1024.0,
            t_load.elapsed(),
            entry.page_count,
            entry.hi.is_some()
        );
        let id = DocumentId::new();
        inner.docs.insert(id, entry);
        Ok(id)
    }

    fn close(&self, doc: DocumentId) -> CoreResult<()> {
        // Closing the document is a PDFium call: drop it with the lock held.
        let mut inner = self.lock();
        drop(inner.docs.remove(&doc));
        Ok(())
    }

    fn page_count(&self, doc: DocumentId) -> CoreResult<u32> {
        // No PDFium here: the engine mutex alone (see `lock`).
        let inner = self.inner.lock();
        let e = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        Ok(e.page_count)
    }

    fn page_size(&self, doc: DocumentId, page: PageIndex) -> CoreResult<PageSize> {
        let mut inner = self.lock();
        let e = inner.docs.get_mut(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let idx = page.0 as usize;
        if idx >= e.sizes.len() {
            return Err(CoreError::PageOutOfRange(page.0, e.page_count));
        }
        if let Some(sz) = e.sizes[idx] {
            return Ok(sz);
        }
        let document = e.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        let p = document
            .pages()
            .get(page.0 as i32)
            .map_err(|err| CoreError::Engine(format!("page: {err}")))?;
        let sz = PageSize {
            width_pt: p.width().value,
            height_pt: p.height().value,
        };
        e.sizes[idx] = Some(sz);
        Ok(sz)
    }

    fn render(&self, req: RenderRequest) -> CoreResult<RenderedPage> {
        self.render_page(req, None)
    }

    fn render_screen(&self, req: RenderRequest, lcd: bool) -> CoreResult<RenderedPage> {
        self.render_page(req, Some(lcd))
    }

    fn extract_text(&self, doc: DocumentId, page: PageIndex) -> CoreResult<String> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        let page = document
            .pages()
            .get(page.0 as i32)
            .map_err(|e| CoreError::Engine(format!("page: {e}")))?;
        let text = page
            .text()
            .map_err(|e| CoreError::Engine(format!("text: {e}")))?;
        // PDFium maps glyphs without a Unicode entry to C0 control chars
        // (e.g. U+0002) — strip them, keeping line structure.
        Ok(text.all().chars().filter(|&c| !is_garbage_char(c)).collect())
    }

    fn page_text_layout(&self, doc: DocumentId, page: PageIndex) -> CoreResult<Vec<TextRun>> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        let p = document
            .pages()
            .get(page.0 as i32)
            .map_err(|e| CoreError::Engine(format!("page: {e}")))?;
        let pv = page_view(&p);
        let text = p
            .text()
            .map_err(|e| CoreError::Engine(format!("text: {e}")))?;
        let mut runs: Vec<TextRun> = Vec::new();
        for ch in text.chars().iter() {
            let Some(c) = ch.unicode_char() else { continue };
            if c == '\0' || is_garbage_char(c) {
                continue;
            }
            let Ok(rect) = ch.loose_bounds() else { continue };
            let rect = rect_to_top_origin(rect, &pv);
            if let Some(last) = runs.last_mut() {
                let same_line = (last.rect_pt.y0 - rect.y0).abs() < 1.5
                    && (last.rect_pt.y1 - rect.y1).abs() < 1.5;
                let adjacent = rect.x0 >= last.rect_pt.x0 - 1.0
                    && rect.x0 - last.rect_pt.x1 < (rect.y1 - rect.y0) * 0.6;
                if same_line && adjacent {
                    last.text.push(c);
                    last.rect_pt.x1 = rect.x1.max(last.rect_pt.x1);
                    last.rect_pt.y0 = rect.y0.min(last.rect_pt.y0);
                    last.rect_pt.y1 = rect.y1.max(last.rect_pt.y1);
                    continue;
                }
            }
            let mut s = String::new();
            s.push(c);
            runs.push(TextRun {
                text: s,
                rect_pt: rect,
            });
        }
        Ok(runs)
    }

    fn page_hidden_text(&self, doc: DocumentId, page: PageIndex) -> CoreResult<Vec<String>> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        let p = document
            .pages()
            .get(page.0 as i32)
            .map_err(|e| CoreError::Engine(format!("page: {e}")))?;
        let text = p
            .text()
            .map_err(|e| CoreError::Engine(format!("text: {e}")))?;
        let mut snippets: Vec<String> = Vec::new();
        let mut current = String::new();
        for ch in text.chars().iter() {
            let invisible = matches!(
                ch.render_mode(),
                Ok(PdfPageTextRenderMode::Invisible)
                    | Ok(PdfPageTextRenderMode::InvisibleClipping)
            );
            let c = ch
                .unicode_char()
                .filter(|&c| c != '\0' && !is_garbage_char(c));
            if invisible {
                if let Some(c) = c {
                    current.push(c);
                }
            } else if !current.trim().is_empty() {
                snippets.push(std::mem::take(&mut current).trim().to_string());
            } else {
                current.clear();
            }
        }
        if !current.trim().is_empty() {
            snippets.push(current.trim().to_string());
        }
        Ok(snippets)
    }

    fn page_char_boxes(&self, doc: DocumentId, page: PageIndex) -> CoreResult<Vec<CharBox>> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        let p = document
            .pages()
            .get(page.0 as i32)
            .map_err(|e| CoreError::Engine(format!("page: {e}")))?;
        let pv = page_view(&p);
        let text = p
            .text()
            .map_err(|e| CoreError::Engine(format!("text: {e}")))?;
        let mut out = Vec::new();
        for ch in text.chars().iter() {
            let Some(c) = ch.unicode_char() else { continue };
            if c == '\0' || is_garbage_char(c) {
                continue;
            }
            let Ok(rect) = ch.loose_bounds() else { continue };
            out.push(CharBox {
                ch: c,
                rect_pt: rect_to_top_origin(rect, &pv),
            });
        }
        Ok(out)
    }

    fn page_text_blocks(
        &self,
        doc: DocumentId,
        page: PageIndex,
    ) -> CoreResult<Vec<pdf_types::TextBlock>> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        // For proxied documents this is the downsampled render copy; its
        // page objects are the original's, only image data differs.
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        let p = document
            .pages()
            .get(page.0 as i32)
            .map_err(|e| CoreError::Engine(format!("page: {e}")))?;
        textedit::list(&p).map_err(|e| CoreError::Engine(format!("text blocks: {e}")))
    }

    fn replace_page_text(
        &self,
        doc: DocumentId,
        page: PageIndex,
        edit: &pdf_types::TextReplace,
    ) -> CoreResult<Vec<u8>> {
        let pdfium = shared_pdfium()?;
        // The PDFium lock is held throughout: PDFium is not thread-safe, even
        // for the private copy edited here (dropped before the guard).
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let bytes: &[u8] = match &entry.orig {
            Some(orig) => orig,
            // SAFETY: `bytes_raw` is live until the entry is dropped and we
            // hold the lock preventing that.
            None => unsafe { &*entry.bytes_raw },
        };
        let mut copy = pdfium
            .load_pdf_from_byte_slice(bytes, None)
            .map_err(|e| CoreError::Engine(format!("replace text: load: {e}")))?;
        textedit::replace(&mut copy, page.0 as u16, edit).map_err(CoreError::Engine)?;
        copy.save_to_bytes()
            .map_err(|e| CoreError::Engine(format!("replace text: save: {e}")))
    }

    fn outline(&self, doc: DocumentId) -> CoreResult<Vec<OutlineNode>> {
        let mut inner = self.lock();
        let e = inner.docs.get_mut(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        if let Some(ref out) = e.outline {
            return Ok(out.clone());
        }
        let document = e.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        let mut out = Vec::new();
        for bm in document.bookmarks().iter() {
            out.push(collect_bookmark(&bm, document));
        }
        e.outline = Some(out.clone());
        Ok(out)
    }

    fn list_attachments(&self, doc: DocumentId) -> CoreResult<Vec<AttachmentInfo>> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        let attachments = document.attachments();
        let mut out = Vec::new();
        let n = attachments.len();
        for i in 0..n {
            let Ok(att) = attachments.get(i) else {
                continue;
            };
            out.push(AttachmentInfo {
                index: i as u32,
                name: att.name(),
                size: att.len() as u64,
            });
        }
        Ok(out)
    }

    fn read_attachment(&self, doc: DocumentId, index: u32) -> CoreResult<Vec<u8>> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        let attachments = document.attachments();
        let att = attachments
            .get(index as u16)
            .map_err(|e| CoreError::Engine(format!("attachment: {e}")))?;
        att.save_to_bytes()
            .map_err(|e| CoreError::Engine(format!("attachment read: {e}")))
    }

    fn document_metadata(&self, doc: DocumentId) -> CoreResult<DocMetadata> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        let md = document.metadata();
        let get = |t: PdfDocumentMetadataTagType| -> Option<String> {
            md.get(t)
                .map(|tag| tag.value().to_string())
                .filter(|s| !s.is_empty())
        };
        Ok(DocMetadata {
            title: get(PdfDocumentMetadataTagType::Title),
            author: get(PdfDocumentMetadataTagType::Author),
            subject: get(PdfDocumentMetadataTagType::Subject),
            keywords: get(PdfDocumentMetadataTagType::Keywords),
            creator: get(PdfDocumentMetadataTagType::Creator),
            producer: get(PdfDocumentMetadataTagType::Producer),
            creation_date: get(PdfDocumentMetadataTagType::CreationDate),
            modification_date: get(PdfDocumentMetadataTagType::ModificationDate),
        })
    }

    fn document_bytes(&self, doc: DocumentId) -> CoreResult<Vec<u8>> {
        // No PDFium here (a copy of the file bytes, possibly large): the
        // engine mutex alone, so other engines keep working.
        let inner = self.inner.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        if let Some(orig) = &entry.orig {
            return Ok(orig.clone());
        }
        // SAFETY: `bytes_raw` is live until the entry is dropped and we
        // hold the lock preventing that.
        let bytes = unsafe { &*entry.bytes_raw };
        Ok(bytes.to_vec())
    }

    #[cfg(windows)]
    fn print_with_dialog(&self, doc: DocumentId) -> CoreResult<bool> {
        print_win::print_document_dialog(self, doc)
    }

    fn list_form_fields(&self, doc: DocumentId) -> CoreResult<Vec<FormFieldInfo>> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        if document.form().is_none() {
            return Ok(Vec::new());
        }
        let mut out: Vec<FormFieldInfo> = Vec::new();
        for (page_idx, page) in document.pages().iter().enumerate() {
            let pv = page_view(&page);
            let annots = page.annotations();
            for annot_index in 0..annots.len() {
                let Ok(annot) = annots.get(annot_index) else { continue };
                let Some(widget) = annot.as_widget_annotation() else { continue };
                let Some(field) = widget.form_field() else { continue };
                let Ok(bounds) = widget.bounds() else { continue };
                let rect_pt = rect_to_top_origin(bounds, &pv);
                let id = field.name().unwrap_or_default();
                if id.is_empty() {
                    continue;
                }
                let readonly = field.is_read_only();
                let required = field.is_required();
                let (kind, value, options, export_value, multiline, password) =
                    map_field(field);
                out.push(FormFieldInfo {
                    id,
                    page: page_idx as u32,
                    rect_pt,
                    kind,
                    value,
                    options,
                    export_value,
                    readonly,
                    required,
                    multiline,
                    password,
                    max_len: None,
                    annot_index: annot_index as u32,
                    text_style: None,
                    page_tabs: None,
                    has_rules: false,
                    design: None,
                });
            }
        }
        Ok(out)
    }

    fn reload_bytes(&self, doc: DocumentId, bytes: Vec<u8>) -> CoreResult<()> {
        shared_pdfium()?;
        let prepared = DocEntry::prepare(bytes, None);
        let mut inner = self.lock();
        let entry =
            DocEntry::load(prepared).map_err(|e| CoreError::Engine(format!("reload: {e}")))?;
        if !inner.docs.contains_key(&doc) {
            return Err(CoreError::DocumentNotLoaded);
        }
        // Drop old entry (reclaims old bytes + PdfDocument) before inserting new.
        inner.docs.remove(&doc);
        inner.docs.insert(doc, entry);
        Ok(())
    }

    fn render_region(&self, req: RenderRequest, x: i32, y: i32, width: u32, height: u32) -> CoreResult<RenderedPage> {
        self.render_page_region(req, x, y, width, height, None)
    }

    fn render_region_screen(&self, req: RenderRequest, x: i32, y: i32, width: u32, height: u32, lcd: bool) -> CoreResult<RenderedPage> {
        self.render_page_region(req, x, y, width, height, Some(lcd))
    }

    fn detail_scale(&self, doc: DocumentId) -> Option<f32> {
        // No PDFium here: the engine mutex alone.
        let inner = self.inner.lock();
        inner.docs.get(&doc)?.hi.as_ref().map(|h| h.low_scale)
    }

    fn is_protected(&self, doc: DocumentId) -> CoreResult<bool> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        // Raw binding: pdfium-render's PdfSecurityHandlerRevision enum lacks
        // revisions 5/6 (AES-256). -1 = no security handler.
        let bindings = document.bindings();
        let handle = bindings.get_handle_from_document(document);
        // SAFETY: `handle` is the loaded document, under the engine lock.
        Ok(unsafe { bindings.FPDF_GetSecurityHandlerRevision(handle) } != -1)
    }

    fn save_copy_bytes(&self, doc: DocumentId) -> CoreResult<Vec<u8>> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;

        // pdfium-render's `save_to_bytes` hardcodes flags = 0, which keeps
        // the security handler — the saved copy would still require the
        // password. Drop down to the raw binding with FPDF_REMOVE_SECURITY
        // so the copy is plaintext.
        const FPDF_REMOVE_SECURITY: FPDF_DWORD = 3;

        #[repr(C)]
        struct BufWriter {
            fw: FPDF_FILEWRITE,
            buf: Vec<u8>,
        }
        unsafe extern "C" fn write_block(
            pthis: *mut FPDF_FILEWRITE,
            data: *const std::os::raw::c_void,
            size: std::os::raw::c_ulong,
        ) -> std::os::raw::c_int {
            // SAFETY: `pthis` points at the `fw` field of a `BufWriter`
            // (repr(C), `fw` first), so the cast recovers the full struct.
            let w = pthis as *mut BufWriter;
            let slice = std::slice::from_raw_parts(data as *const u8, size as usize);
            (*w).buf.extend_from_slice(slice);
            1
        }

        let mut writer = BufWriter {
            fw: FPDF_FILEWRITE {
                version: 1,
                WriteBlock: Some(write_block),
            },
            buf: Vec::new(),
        };
        let bindings = document.bindings();
        let handle = bindings.get_handle_from_document(document);
        // SAFETY: `handle` is the loaded document; `writer` outlives the call
        // that writes into it through `write_block`.
        let ok = unsafe {
            bindings.FPDF_SaveAsCopy(
                handle,
                &mut writer.fw as *mut FPDF_FILEWRITE,
                FPDF_REMOVE_SECURITY,
            )
        };
        if bindings.is_true(ok) {
            Ok(writer.buf)
        } else {
            Err(CoreError::Engine("save_copy: FPDF_SaveAsCopy failed".into()))
        }
    }

    fn document_permissions(&self, doc: DocumentId) -> CoreResult<DocPermissions> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        // Raw bindings instead of pdfium-render's permission helpers: those
        // all go through a revision enum that lacks 5/6 (AES-256) and
        // therefore error out, which would read as "everything denied".
        let bindings = document.bindings();
        let handle = bindings.get_handle_from_document(document);
        // SAFETY: `handle` is the loaded document, under the engine lock.
        let rev = unsafe { bindings.FPDF_GetSecurityHandlerRevision(handle) };
        let handler = match rev {
            -1 => "Unprotected".to_string(),
            2 => "Standard (rev 2)".to_string(),
            3 => "Standard (rev 3)".to_string(),
            4 => "Standard (rev 4)".to_string(),
            5 => "Standard (rev 5, AES-256)".to_string(),
            6 => "Standard (rev 6, AES-256)".to_string(),
            r => format!("Unknown (rev {r})"),
        };
        // /P bitfield, 1-based bit positions per PDF spec table 22.
        // Unprotected documents report 0xFFFF_FFFF (all allowed).
        // SAFETY: as above.
        let p = unsafe { bindings.FPDF_GetDocPermissions(handle) } as u64;
        let bit = |n: u32| p & (1u64 << (n - 1)) != 0;
        let legacy = rev <= 2; // rev 2: bits 9-12 unused, bit 3 covers all printing
        Ok(DocPermissions {
            security_handler: handler,
            // Bit 12 only refines bit 3: without bit 3 there is no printing.
            can_print_high_quality: bit(3) && (legacy || bit(12)),
            can_print_low_quality: bit(3),
            can_modify_content: bit(4),
            can_extract_text_and_graphics: bit(5),
            can_annotate: bit(6),
            // Bit 6 already allows filling; bit 9 allows it even without 6.
            can_fill_forms: bit(6) || (!legacy && bit(9)),
            can_assemble: if legacy { bit(4) } else { bit(11) },
        })
    }

    fn page_links(&self, doc: DocumentId, page: PageIndex) -> CoreResult<Vec<PageLink>> {
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;
        let p = document
            .pages()
            .get(page.0 as i32)
            .map_err(|e| CoreError::Engine(format!("page: {e}")))?;
        let pv = page_view(&p);
        let mut out: Vec<PageLink> = Vec::new();
        for link in p.links().iter() {
            let Ok(rect) = link.rect() else { continue };
            let rect_pt = rect_to_top_origin(rect, &pv);
            let target = match link.action() {
                Some(PdfAction::LocalDestination(a)) => a
                    .destination()
                    .ok()
                    .and_then(|d| d.page_index().ok())
                    .map(|idx| LinkTarget::Page(PageIndex(idx as u32))),
                Some(PdfAction::Uri(a)) => a.uri().ok().map(LinkTarget::Uri),
                _ => link
                    .destination()
                    .and_then(|d| d.page_index().ok())
                    .map(|idx| LinkTarget::Page(PageIndex(idx as u32))),
            };
            let Some(target) = target else { continue };
            out.push(PageLink { rect_pt, target });
        }
        Ok(out)
    }

    fn search(&self, doc: DocumentId, query: &SearchQuery) -> CoreResult<Vec<SearchHit>> {
        if query.term.is_empty() {
            return Ok(Vec::new());
        }
        let inner = self.lock();
        let entry = inner.docs.get(&doc).ok_or(CoreError::DocumentNotLoaded)?;
        let document = entry.doc.as_ref().ok_or(CoreError::DocumentNotLoaded)?;

        // Case folding must be identical on both sides and keep one char per
        // char (haystack offsets map back to `chars` by index), so fold per
        // char with `fold_case` — `to_lowercase` on the needle but ASCII-only
        // folding on the page text never matched e.g. "Über" against "über".
        // Composed (NFC) on both sides: "ö" typed matches "o" + U+0308 in
        // the page text (see `add_char`).
        let term: String = query.term.nfc().collect();
        let needle: String = if query.case_sensitive {
            term
        } else {
            term.chars().map(fold_case).collect()
        };

        let mut hits: Vec<SearchHit> = Vec::new();
        for (page_idx, p) in document.pages().iter().enumerate() {
            let pv = page_view(&p);
            let Ok(text) = p.text() else { continue };
            let mut chars: Vec<(char, RectPt)> = Vec::new();
            for ch in text.chars().iter() {
                let Some(c) = ch.unicode_char() else { continue };
                if c == '\0' {
                    continue;
                }
                let Ok(r) = ch.loose_bounds() else { continue };
                add_char(&mut chars, c, rect_to_top_origin(r, &pv));
            }
            let haystack: String = chars
                .iter()
                .map(|(c, _)| if query.case_sensitive { *c } else { fold_case(*c) })
                .collect();
            let needle_len_chars = needle.chars().count();
            let mut char_positions: Vec<usize> = Vec::with_capacity(haystack.len());
            for (i, _) in haystack.char_indices() {
                char_positions.push(i);
            }
            char_positions.push(haystack.len());
            let mut from = 0usize;
            while let Some(byte_idx) = haystack[from..].find(&needle) {
                let absolute = from + byte_idx;
                let char_start = char_positions.partition_point(|&b| b <= absolute) - 1;
                let char_end = (char_start + needle_len_chars).min(chars.len());
                let rects = merge_rects(&chars[char_start..char_end]);
                let snippet = snippet_around(&chars, char_start, char_end);
                hits.push(SearchHit {
                    page: PageIndex(page_idx as u32),
                    rects_pt: rects,
                    snippet,
                });
                from = absolute + needle.len();
                if hits.len() > 2000 {
                    return Ok(hits);
                }
            }
        }
        Ok(hits)
    }
}

/// Append a character of the page text. A combining mark that composes
/// with the character before it joins that character: fonts such as
/// Cambria draw "ö" as "o" and a combining diaeresis (U+0308), and the
/// text then reads "o\u{308}", which a search for "ö" would not find.
fn add_char(chars: &mut Vec<(char, RectPt)>, c: char, r: RectPt) {
    if let Some(last) = chars.last_mut() {
        if let Some(composed) = unicode_normalization::char::compose(last.0, c) {
            last.0 = composed;
            last.1 = RectPt { x0: last.1.x0.min(r.x0), y0: last.1.y0.min(r.y0), x1: last.1.x1.max(r.x1), y1: last.1.y1.max(r.y1) };
            return;
        }
    }
    chars.push((c, r));
}

/// Lowercase `c` when that yields exactly one char (true for virtually all
/// letters, including umlauts); otherwise keep it, so text length in chars
/// is preserved.
fn fold_case(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

fn collect_bookmark(bm: &PdfBookmark, document: &PdfDocument) -> OutlineNode {
    let title = bm.title().unwrap_or_default();
    let page = bm
        .destination()
        .and_then(|d| d.page_index().ok())
        .map(|idx| PageIndex(idx as u32));
    let mut children = Vec::new();
    for child in bm.iter_direct_children() {
        children.push(collect_bookmark(&child, document));
    }
    let _ = document;
    OutlineNode {
        title,
        page,
        children,
    }
}

fn merge_rects(chars: &[(char, RectPt)]) -> Vec<RectPt> {
    let mut out: Vec<RectPt> = Vec::new();
    for (_, r) in chars {
        if let Some(last) = out.last_mut() {
            let same_line = (last.y0 - r.y0).abs() < 1.5 && (last.y1 - r.y1).abs() < 1.5;
            if same_line {
                last.x0 = last.x0.min(r.x0);
                last.x1 = last.x1.max(r.x1);
                last.y0 = last.y0.min(r.y0);
                last.y1 = last.y1.max(r.y1);
                continue;
            }
        }
        out.push(*r);
    }
    out
}

fn snippet_around(chars: &[(char, RectPt)], start: usize, end: usize) -> String {
    let lo = start.saturating_sub(20);
    let hi = (end + 20).min(chars.len());
    chars[lo..hi].iter().map(|(c, _)| *c).collect()
}

#[allow(clippy::type_complexity)]
fn map_field(
    field: &PdfFormField<'_>,
) -> (
    FormFieldKind,
    Option<String>,
    Option<Vec<String>>,
    Option<String>,
    bool,
    bool,
) {
    match field.field_type() {
        PdfFormFieldType::Text => {
            let tf = field.as_text_field().expect("text field");
            (
                FormFieldKind::Text,
                tf.value(),
                None,
                None,
                tf.is_multiline(),
                tf.is_password(),
            )
        }
        PdfFormFieldType::Checkbox => {
            // pdfium-render 0.8 only honors "Yes" as the on-state name; PDFs
            // commonly use other names (e.g. "On", "Ja", "_3F"), so we read
            // the appearance state directly and treat anything other than
            // missing or "Off" as checked.
            let stream = field.appearance_stream().unwrap_or_default();
            let on = !stream.is_empty()
                && stream != "Off"
                && stream != "/Off";
            (
                FormFieldKind::Checkbox,
                Some(if on { "Yes".to_string() } else { "Off".to_string() }),
                None,
                None,
                false,
                false,
            )
        }
        PdfFormFieldType::RadioButton => {
            let rb = field.as_radio_button_field().expect("radio field");
            let stream = field.appearance_stream().unwrap_or_default();
            let on = !stream.is_empty()
                && stream != "Off"
                && stream != "/Off";
            let idx = rb.index_in_group();
            (
                FormFieldKind::Radio,
                Some(if on { "On".to_string() } else { "Off".to_string() }),
                None,
                Some(idx.to_string()),
                false,
                false,
            )
        }
        PdfFormFieldType::ComboBox => {
            let cb = field.as_combo_box_field().expect("combo field");
            let opts: Vec<String> = cb
                .options()
                .iter()
                .map(|o| o.label().cloned().unwrap_or_default())
                .collect();
            (
                FormFieldKind::ComboBox,
                cb.value(),
                Some(opts),
                None,
                false,
                false,
            )
        }
        PdfFormFieldType::ListBox => {
            let lb = field.as_list_box_field().expect("listbox field");
            let opts: Vec<String> = lb
                .options()
                .iter()
                .map(|o| o.label().cloned().unwrap_or_default())
                .collect();
            (
                FormFieldKind::ListBox,
                lb.value(),
                Some(opts),
                None,
                false,
                false,
            )
        }
        PdfFormFieldType::PushButton => (FormFieldKind::PushButton, None, None, None, false, false),
        PdfFormFieldType::Signature => (FormFieldKind::Signature, None, None, None, false, false),
        PdfFormFieldType::Unknown => (FormFieldKind::Unknown, None, None, None, false, false),
    }
}

#[cfg(test)]
mod tests {
    use super::{add_char, fold_case, pdfium_lock, PdfiumEngine, RectPt};
    use pdf_core::{PdfEngine, RenderRequest};
    use pdf_types::{PageIndex, Rotation, ZoomLevel};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;
    use unicode_normalization::UnicodeNormalization;

    /// One page with a line of text.
    fn one_page_pdf() -> Vec<u8> {
        use lopdf::{dictionary, Document, Object, Stream};
        let mut d = Document::with_version("1.5");
        let pages = d.new_object_id();
        let font = d.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let content = d.add_object(Stream::new(dictionary! {}, b"BT /F1 24 Tf 20 150 Td (lock test) Tj ET".to_vec()));
        let page = d.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages,
            "Contents" => content,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 300.into()],
        });
        d.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let cat = d.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        d.trailer.set("Root", cat);
        let mut out = Vec::new();
        d.save_to(&mut out).unwrap();
        out
    }

    /// Open, render, read and close on a fresh thread; `None` if that does
    /// not finish in time (a lock left held).
    fn use_from_another_thread(engine: Arc<PdfiumEngine>) -> Option<String> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let doc = engine.open_bytes(one_page_pdf()).unwrap();
            let r = engine
                .render(RenderRequest { document: doc, page: PageIndex(0), zoom: ZoomLevel(1.0), rotation: Rotation::R0 })
                .unwrap();
            assert_eq!((r.width_px, r.height_px), (200, 300));
            let text = engine.extract_text(doc, PageIndex(0)).unwrap();
            engine.close(doc).unwrap();
            let _ = tx.send(text);
        });
        rx.recv_timeout(Duration::from_secs(60)).ok()
    }

    #[test]
    fn a_panic_while_pdfium_is_held_does_not_block_later_calls() {
        let engine = Arc::new(PdfiumEngine::new().expect("pdfium"));
        // A panic inside an engine call: both the PDFium lock and the
        // engine mutex are held when it unwinds.
        let e = engine.clone();
        assert!(std::thread::spawn(move || {
            let _held = e.lock();
            panic!("panic inside a PDFium call (expected by this test)");
        })
        .join()
        .is_err());
        // A panic with only the PDFium lock held (e.g. in a drop path).
        assert!(std::thread::spawn(|| {
            let _held = pdfium_lock();
            panic!("panic with PDFium held (expected by this test)");
        })
        .join()
        .is_err());
        // Neither lock is poisoned or left held: the same engine, and a new
        // one, work from other threads.
        assert_eq!(use_from_another_thread(engine).as_deref().map(str::trim), Some("lock test"));
        let fresh = Arc::new(PdfiumEngine::new().expect("pdfium"));
        assert_eq!(use_from_another_thread(fresh).as_deref().map(str::trim), Some("lock test"));
    }

    #[test]
    fn the_pdfium_lock_is_reentrant_for_engine_calls_and_drops() {
        // A thread that already holds PDFium can make engines, call them
        // and drop them (with a document still open) without deadlocking
        // on itself.
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _outer = pdfium_lock();
            let engine = PdfiumEngine::new().expect("pdfium");
            let doc = engine.open_bytes(one_page_pdf()).unwrap();
            let text = engine.extract_text(doc, PageIndex(0)).unwrap();
            drop(engine);
            let _ = tx.send(text);
        });
        let text = rx.recv_timeout(Duration::from_secs(60)).expect("deadlock on the re-entrant PDFium lock");
        assert_eq!(text.trim(), "lock test");
    }

    #[test]
    fn combining_marks_join_their_letter() {
        let r = |x: f32| RectPt { x0: x, y0: 10.0, x1: x + 5.0, y1: 20.0 };
        let mut chars = Vec::new();
        for (c, x) in [('G', 0.0), ('r', 5.0), ('o', 10.0), ('\u{308}', 11.0), ('\u{df}', 15.0), ('U', 20.0), ('\u{308}', 21.0), ('x', 25.0)] {
            add_char(&mut chars, c, r(x));
        }
        let text: String = chars.iter().map(|(c, _)| *c).collect();
        assert_eq!(text, "Größx".replace("ßx", "ßÜx"));
        // The joined character covers both boxes.
        let b = chars[2].1;
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (10.0, 10.0, 16.0, 20.0));
        // A mark that does not compose stays a character of its own.
        let mut chars = Vec::new();
        add_char(&mut chars, 'q', r(0.0));
        add_char(&mut chars, '\u{308}', r(1.0));
        assert_eq!(chars.len(), 2);
        // The term is composed too.
        assert_eq!("Gro\u{308}ße".nfc().collect::<String>(), "Größe");
    }

    #[test]
    fn fold_case_handles_umlauts_and_keeps_char_count() {
        let fold = |s: &str| s.chars().map(fold_case).collect::<String>();
        assert_eq!(fold("ÜBER Straße"), "über straße");
        // Multi-char lowercase mappings are left alone (1:1 char mapping).
        assert_eq!(fold("İ").chars().count(), 1);
    }
}
