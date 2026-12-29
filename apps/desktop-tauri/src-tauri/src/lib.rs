use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use parking_lot::Mutex;

mod ocr;
mod print;
mod threed;
mod pdfa;
mod update;
mod jobnames;
mod vprinter;

use pdf_cache::{CacheKey, CachedImage, RenderCache};
use pdf_core::{CoreError, PdfEngine, RenderRequest};
use pdf_pdfium::PdfiumEngine;
use pdf_types::{
    AnnotationInfo, AttachmentInfo, DocMetadata, DocPermissions, DocumentId, FormFieldInfo,
    OutlineNode, PageIndex, PageLink, PageSize, RecentFile, RectPt, Rotation, SearchHit,
    SearchQuery, TextRun, ZoomLevel,
};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

const UNDO_CAP: usize = 50;

/// Undo/redo history of one open document, plus the revision of the bytes
/// the engine holds right now.
#[derive(Default)]
struct DocUndo {
    /// Earlier states, oldest first, each with the revision it had.
    undo: VecDeque<(Vec<u8>, u64)>,
    redo: VecDeque<(Vec<u8>, u64)>,
    /// Revision of the current bytes. 0 = as opened. Every recorded
    /// mutation gives the document a fresh revision; undo/redo bring back
    /// the revision the restored bytes had. The UI keeps the revision it
    /// last wrote to disk and compares: equal = saved, so undoing back to
    /// the saved state shows "saved" again.
    revision: u64,
    /// `UndoStacks::seq` of this document's last change (0 = none yet).
    seq: u64,
}

/// What the UI learns about a document's revision (`doc-revision` event,
/// `undo_status`). `seq` orders reports: an event and a command reply can
/// arrive in either order, and the UI keeps the one with the higher `seq`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
struct RevisionInfo {
    document: DocumentId,
    revision: u64,
    seq: u64,
}

type RevisionListener = Box<dyn Fn(RevisionInfo) + Send + Sync>;

#[derive(Default)]
struct UndoStacks {
    map: HashMap<DocumentId, DocUndo>,
    /// Source of fresh revisions. Never reused, so one revision always
    /// names exactly one state of the bytes.
    last_revision: u64,
    /// Bumped on every change of any document.
    seq: u64,
    /// Told about every change (the app emits `doc-revision` to the UI).
    listener: Option<RevisionListener>,
}

impl UndoStacks {
    fn entry(&mut self, id: DocumentId) -> &mut DocUndo {
        self.map.entry(id).or_default()
    }
    /// Every mutation of the engine bytes ends here: `pre` are the bytes
    /// before it. The document gets a fresh revision.
    fn record(&mut self, id: DocumentId, pre: Vec<u8>) {
        self.last_revision += 1;
        let fresh = self.last_revision;
        let e = self.entry(id);
        let before = std::mem::replace(&mut e.revision, fresh);
        e.undo.push_back((pre, before));
        while e.undo.len() > UNDO_CAP {
            e.undo.pop_front();
        }
        e.redo.clear();
        self.changed(id);
    }
    fn pop_undo(&mut self, id: DocumentId, current: Vec<u8>) -> Option<Vec<u8>> {
        let e = self.entry(id);
        let (prev, prev_rev) = e.undo.pop_back()?;
        let cur_rev = std::mem::replace(&mut e.revision, prev_rev);
        e.redo.push_back((current, cur_rev));
        while e.redo.len() > UNDO_CAP {
            e.redo.pop_front();
        }
        self.changed(id);
        Some(prev)
    }
    fn pop_redo(&mut self, id: DocumentId, current: Vec<u8>) -> Option<Vec<u8>> {
        let e = self.entry(id);
        let (next, next_rev) = e.redo.pop_back()?;
        let cur_rev = std::mem::replace(&mut e.revision, next_rev);
        e.undo.push_back((current, cur_rev));
        while e.undo.len() > UNDO_CAP {
            e.undo.pop_front();
        }
        self.changed(id);
        Some(next)
    }
    /// The engine could not load the bytes `pop_undo` / `pop_redo` handed
    /// out, so it still holds the bytes it had before. Take back the entry
    /// the pop pushed (those bytes) and its revision. The popped state
    /// itself is gone from the history.
    fn rollback_pop(&mut self, id: DocumentId, was_redo: bool) {
        let e = self.entry(id);
        let pushed = if was_redo { e.undo.pop_back() } else { e.redo.pop_back() };
        if let Some((_, rev)) = pushed {
            e.revision = rev;
            self.changed(id);
        }
    }
    fn changed(&mut self, id: DocumentId) {
        self.seq += 1;
        let seq = self.seq;
        let Some(e) = self.map.get_mut(&id) else { return };
        e.seq = seq;
        let info = RevisionInfo { document: id, revision: e.revision, seq };
        if let Some(listener) = &self.listener {
            listener(info);
        }
    }
    fn revision(&self, id: DocumentId) -> RevisionInfo {
        let (revision, seq) = self.map.get(&id).map(|e| (e.revision, e.seq)).unwrap_or((0, 0));
        RevisionInfo { document: id, revision, seq }
    }
    fn clear_doc(&mut self, id: DocumentId) {
        self.map.remove(&id);
    }
    fn lengths(&self, id: DocumentId) -> (usize, usize) {
        self.map
            .get(&id)
            .map(|e| (e.undo.len(), e.redo.len()))
            .unwrap_or((0, 0))
    }
}

/// Protection settings of an open document. The resident engine copy is
/// always plaintext (decrypted on open); these settings are re-applied by
/// `save_pdf_as` when the file is written to disk.
#[derive(Clone)]
struct DocCrypto {
    /// User password (empty = open without prompt, restrictions only).
    user_password: String,
    /// Owner password; falls back to the user password when empty.
    owner_password: String,
    permissions: pdf_mutate::PermissionOptions,
}

/// Mark a child process as windowless (CREATE_NO_WINDOW). Without this,
/// every console helper we spawn (Ghostscript, soffice, powershell)
/// flashes a terminal window — very visible when the app starts via the
/// PDF file association.
#[cfg(windows)]
pub(crate) fn no_window(cmd: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(0x0800_0000);
    cmd
}

#[cfg(not(windows))]
pub(crate) fn no_window(cmd: &mut std::process::Command) -> &mut std::process::Command {
    cmd
}

struct AppState {
    engine: Arc<dyn PdfEngine>,
    cache: Mutex<RenderCache>,
    settings_path: Mutex<Option<PathBuf>>,
    undo: Mutex<UndoStacks>,
    doc_crypto: Mutex<HashMap<DocumentId, DocCrypto>>,
}

#[derive(Serialize)]
struct OpenedDocument {
    id: DocumentId,
    page_count: u32,
    page_sizes: Vec<PageSize>,
    outline: Vec<OutlineNode>,
    /// True when the document was password-protected / permission-restricted.
    /// The protection is re-applied on save.
    protected: bool,
    /// Set for documents with huge scanned images (rendered from a
    /// downsampled proxy): the zoom above which the UI must request sharp
    /// detail via `render_region` instead of whole pages.
    detail_scale: Option<f32>,
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value")]
enum OpenError {
    PasswordRequired,
    PasswordIncorrect,
    Other(String),
}

impl From<CoreError> for OpenError {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::PasswordRequired => OpenError::PasswordRequired,
            CoreError::PasswordIncorrect => OpenError::PasswordIncorrect,
            other => OpenError::Other(other.to_string()),
        }
    }
}

#[tauri::command]
async fn close_pdf(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<(), String> {
    let engine = state.engine.clone();
    state.cache.lock().remove_document(document);
    state.undo.lock().clear_doc(document);
    state.doc_crypto.lock().remove(&document);
    tokio::task::spawn_blocking(move || engine.close(document).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn open_pdf_path(
    state: tauri::State<'_, AppState>,
    path: String,
    password: Option<String>,
) -> Result<OpenedDocument, OpenError> {
    let t_read = std::time::Instant::now();
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| OpenError::Other(format!("read {path}: {e}")))?;
    tracing::info!("open_pdf_path: read {:.1}MB in {:?}", bytes.len() as f64 / 1024.0 / 1024.0, t_read.elapsed());
    open_pdf_inner(state, bytes, password).await
}

#[tauri::command]
async fn open_pdf(
    state: tauri::State<'_, AppState>,
    bytes: Vec<u8>,
    password: Option<String>,
) -> Result<OpenedDocument, OpenError> {
    open_pdf_inner(state, bytes, password).await
}

async fn open_pdf_inner(
    state: tauri::State<'_, AppState>,
    bytes: Vec<u8>,
    password: Option<String>,
) -> Result<OpenedDocument, OpenError> {
    let engine = state.engine.clone();
    let size_mb = bytes.len() as f64 / 1024.0 / 1024.0;
    let result = tokio::task::spawn_blocking(move || -> Result<(OpenedDocument, Option<DocCrypto>), OpenError> {
        let t0 = std::time::Instant::now();
        let id = engine.open_bytes_with_password(bytes, password.clone())?;
        // Protected document: flatten to a plaintext working copy so the
        // lopdf mutation pipeline and save work on readable bytes. The
        // protection settings are re-applied on save.
        let mut crypto: Option<DocCrypto> = None;
        if engine.is_protected(id).unwrap_or(false) {
            let perms = engine
                .document_permissions(id)
                .map(|p| pdf_mutate::PermissionOptions {
                    print: p.can_print_high_quality || p.can_print_low_quality,
                    modify: p.can_modify_content,
                    copy: p.can_extract_text_and_graphics,
                    annotate: p.can_annotate,
                })
                .unwrap_or_default();
            match engine
                .save_copy_bytes(id)
                .and_then(|flat| engine.reload_bytes(id, flat))
            {
                Ok(()) => {
                    crypto = Some(DocCrypto {
                        user_password: password.unwrap_or_default(),
                        owner_password: String::new(),
                        permissions: perms,
                    });
                    tracing::info!("open_pdf: flattened protected document, perms={perms:?}");
                }
                Err(e) => {
                    // Keep the password-opened original; saving keeps the
                    // original encrypted bytes, mutations are unavailable.
                    tracing::warn!("open_pdf: could not flatten protected document: {e}");
                }
            }
        }
        let t_parse = t0.elapsed();
        // From here on a failure must close the engine document: the id is
        // never returned to the UI, so nothing else would ever free it.
        let fail = |e: CoreError| {
            let _ = engine.close(id);
            OpenError::Other(e.to_string())
        };
        let t_pc0 = std::time::Instant::now();
        let page_count = engine.page_count(id).map_err(fail)?;
        let t_page_count = t_pc0.elapsed();
        let t_sz0 = std::time::Instant::now();
        let mut page_sizes = Vec::with_capacity(page_count as usize);
        for i in 0..page_count {
            let sz = engine.page_size(id, PageIndex(i)).map_err(fail)?;
            page_sizes.push(sz);
        }
        let t_sizes = t_sz0.elapsed();
        let t_out0 = std::time::Instant::now();
        let outline = engine.outline(id).unwrap_or_default();
        let t_outline = t_out0.elapsed();
        tracing::info!(
            "open_pdf: size={:.1}MB pages={} parse={:?} page_count_call={:?} sizes_loop={:?} outline={:?} total={:?}",
            size_mb,
            page_count,
            t_parse,
            t_page_count,
            t_sizes,
            t_outline,
            t0.elapsed()
        );
        // `crypto` is set when the document was flattened; if flattening
        // failed the resident copy still reports as protected itself.
        let protected = crypto.is_some() || engine.is_protected(id).unwrap_or(false);
        let detail_scale = engine.detail_scale(id);
        Ok((
            OpenedDocument {
                id,
                page_count,
                page_sizes,
                outline,
                protected,
                detail_scale,
            },
            crypto,
        ))
    })
    .await
    .map_err(|e| OpenError::Other(e.to_string()))?;
    let (doc, crypto) = result?;
    if let Some(c) = crypto {
        state.doc_crypto.lock().insert(doc.id, c);
    }
    Ok(doc)
}

#[derive(Serialize)]
struct RenderedPayload {
    width: u32,
    height: u32,
    data_url: String,
}

/// What a page bitmap is rendered for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RenderFor {
    /// The page view: one bitmap pixel per screen pixel, never scaled or
    /// saved. `lcd`: text anti-aliased per colour stripe of the screen.
    Screen { lcd: bool },
    /// A thumbnail: small, stored as JPEG on disk.
    Thumbnail,
}

impl RenderFor {
    /// Value for [`CacheKey::variant`].
    fn variant(self) -> u8 {
        match self {
            RenderFor::Thumbnail => 0,
            RenderFor::Screen { lcd: false } => 1,
            RenderFor::Screen { lcd: true } => 2,
        }
    }
}

fn make_cache_key(doc: DocumentId, page: u32, zoom: f32, rotation_q: u8, target: RenderFor) -> CacheKey {
    CacheKey {
        document: doc,
        page: PageIndex(page),
        zoom_milli: (zoom * 1000.0).round() as u32,
        rotation_q: rotation_q % 4,
        variant: target.variant(),
    }
}

/// Does Windows smooth fonts with ClearType? Then text in the page view
/// is anti-aliased the same way (per colour stripe); with plain smoothing
/// or none, and on other systems, in grey.
fn lcd_text_enabled() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn SystemParametersInfoW(action: u32, param: u32, value: *mut core::ffi::c_void, flags: u32) -> i32;
        }
        const SPI_GETFONTSMOOTHING: u32 = 0x004A;
        const SPI_GETFONTSMOOTHINGTYPE: u32 = 0x200A;
        const FE_FONTSMOOTHINGCLEARTYPE: u32 = 2;
        let (mut on, mut kind) = (0i32, 0u32);
        // SAFETY: both calls write one 32-bit value to the pointer given.
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETFONTSMOOTHING, 0, (&mut on as *mut i32).cast(), 0) != 0
                && SystemParametersInfoW(SPI_GETFONTSMOOTHINGTYPE, 0, (&mut kind as *mut u32).cast(), 0) != 0
        };
        ok && on != 0 && kind == FE_FONTSMOOTHINGCLEARTYPE
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[tauri::command]
async fn render_page(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
    zoom: f32,
    rotation: Option<u8>,
    lcd: Option<bool>,
) -> Result<RenderedPayload, String> {
    let lcd = lcd.unwrap_or(false) && lcd_text_enabled();
    render_internal(state, document, page, zoom, rotation, RenderFor::Screen { lcd }).await
}

/// Render only a `width × height` pixel window (at `x`, `y`) of a page as
/// it appears at `zoom`. The UI uses it for the visible part of a page once
/// a whole-page bitmap would be too large or too slow (deep zoom, huge
/// scanned plans). Not cached: the UI keeps the current window itself.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn render_region(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
    zoom: f32,
    rotation: Option<u8>,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    lcd: Option<bool>,
) -> Result<RenderedPayload, String> {
    // (The view zoom goes up to 800 %, 10.67 pixels per point, times the
    // scaling of the screen, up to 400 %.)
    if !(zoom.is_finite() && zoom > 0.0 && zoom <= 48.0) {
        return Err(format!("bad zoom {zoom}"));
    }
    let rotation = Rotation::from_quarter_turns(rotation.unwrap_or(0) % 4);
    let engine = state.engine.clone();
    let t0 = std::time::Instant::now();
    let lcd = lcd.unwrap_or(false) && lcd_text_enabled();
    let rendered = tokio::task::spawn_blocking(move || {
        engine
            .render_region_screen(
                RenderRequest { document, page: PageIndex(page), zoom: ZoomLevel(zoom), rotation },
                x,
                y,
                width,
                height,
                lcd,
            )
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let (w, h) = (rendered.width_px, rendered.height_px);
    let rgba = rendered.rgba;
    let data_url = tokio::task::spawn_blocking(move || encode_data_url(w, h, &rgba, RenderFor::Screen { lcd }))
        .await
        .map_err(|e| e.to_string())??;
    tracing::info!("render_region page={page} zoom={zoom} {w}x{h} total={:?}", t0.elapsed());
    Ok(RenderedPayload { width: w, height: h, data_url })
}

async fn render_internal(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
    zoom: f32,
    rotation: Option<u8>,
    target: RenderFor,
) -> Result<RenderedPayload, String> {
    let rot_q = rotation.unwrap_or(0) % 4;
    let rotation = Rotation::from_quarter_turns(rot_q);
    let key = make_cache_key(document, page, zoom, rot_q, target);
    let t_total = std::time::Instant::now();
    if let Some(cached) = state.cache.lock().get(&key).cloned() {
        tracing::info!(
            "render_page HIT page={} zoom={} {}x{} total={:?}",
            page, zoom, cached.width, cached.height, t_total.elapsed()
        );
        return Ok(RenderedPayload {
            width: cached.width,
            height: cached.height,
            data_url: cached.data_url,
        });
    }
    let engine = state.engine.clone();
    let rendered = tokio::task::spawn_blocking(move || {
        let t0 = std::time::Instant::now();
        let req = RenderRequest { document, page: PageIndex(page), zoom: ZoomLevel(zoom), rotation };
        let r = match target {
            RenderFor::Screen { lcd } => engine.render_screen(req, lcd),
            RenderFor::Thumbnail => engine.render(req),
        }
        .map_err(|e| e.to_string());
        tracing::info!("pdfium_render page={} zoom={} t={:?}", page, zoom, t0.elapsed());
        r
    })
    .await
    .map_err(|e| e.to_string())??;
    let w = rendered.width_px;
    let h = rendered.height_px;
    let rgba = rendered.rgba;
    let t_enc0 = std::time::Instant::now();
    let data_url = tokio::task::spawn_blocking(move || encode_data_url(w, h, &rgba, target))
        .await
        .map_err(|e| e.to_string())??;
    let enc_t = t_enc0.elapsed();
    let t_cache0 = std::time::Instant::now();
    state.cache.lock().insert(
        key,
        CachedImage {
            width: w,
            height: h,
            data_url: data_url.clone(),
        },
    );
    let t_cache = t_cache0.elapsed();
    tracing::info!(
        "render_page MISS page={} zoom={} for={:?} {}x{} encode={:?} cache_insert={:?} total={:?}",
        page, zoom, target, w, h, enc_t, t_cache, t_total.elapsed()
    );
    Ok(RenderedPayload { width: w, height: h, data_url })
}

/// Is the bitmap mostly flat colour (text, line art, forms) rather than a
/// photograph or scan? Every fourth row is looked at: the share of pixels
/// equal to their left neighbour.
fn mostly_flat(width: u32, height: u32, rgba: &[u8]) -> bool {
    let row = width as usize * 4;
    if width < 2 || height == 0 || rgba.len() < row * height as usize {
        return false;
    }
    let (mut same, mut total) = (0usize, 0usize);
    for line in rgba.chunks_exact(row).step_by(4) {
        for x in (4..row).step_by(4) {
            same += (line[x..x + 3] == line[x - 4..x - 1]) as usize;
        }
        total += width as usize - 1;
    }
    same * 2 >= total
}

/// PNG with the fastest compression: for a page of text about as quick as
/// a JPEG and, unlike it, exact.
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let t = std::time::Instant::now();
    // (PDFium's bitmap is opaque: a quarter less to compress without alpha.)
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    for p in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&p[..3]);
    }
    let mut out = Vec::with_capacity(rgb.len() / 8);
    image::ImageEncoder::write_image(PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive), &rgb, width, height, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    tracing::info!("encode_png {}x{} png={:?} out={}KB", width, height, t.elapsed(), out.len() / 1024);
    Ok(out)
}

/// The bitmap as the data URL the UI shows.
///
/// For the page view, text and drawings go out as PNG: JPEG softens exactly
/// the edges small text consists of and smears the colour fringes of
/// sub-pixel anti-aliasing. Photographs and scans, where a PNG would be many
/// times larger, stay JPEG, at a higher quality and with the colour at full
/// resolution. Thumbnails are small JPEGs.
fn encode_data_url(width: u32, height: u32, rgba: &[u8], target: RenderFor) -> Result<String, String> {
    let (mime, bytes) = match target {
        RenderFor::Screen { .. } if mostly_flat(width, height, rgba) => ("image/png", encode_png(width, height, rgba)?),
        RenderFor::Screen { .. } => ("image/jpeg", encode_jpeg(width, height, rgba, 88, true)?),
        RenderFor::Thumbnail => ("image/jpeg", encode_jpeg(width, height, rgba, 60, false)?),
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(format!("data:{mime};base64,{b64}"))
}

/// Persistent thumbnail cache directory (`<app_cache>/thumbnails`).
fn thumb_cache_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_cache_dir()
        .map(|d| d.join("thumbnails"))
        .map_err(|e| e.to_string())
}

/// Fast non-cryptographic identity hash of document bytes, used only as a
/// cache key (collision = at worst a stale thumbnail, never a safety issue).
fn content_hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// Decode the JPEG bytes out of a `data:image/jpeg;base64,...` URL.
fn data_url_jpeg(data_url: &str) -> Option<Vec<u8>> {
    let b64 = data_url.strip_prefix("data:image/jpeg;base64,")?;
    base64::engine::general_purpose::STANDARD.decode(b64).ok()
}

/// On-disk thumbnail cache budget. Pruned LRU-by-mtime on startup.
const THUMB_CACHE_MAX_BYTES: u64 = 200 * 1024 * 1024;

/// Best-effort prune of the thumbnail cache to `max_bytes`, deleting the
/// least-recently-modified files first, then any emptied per-document dirs.
fn prune_thumb_cache(dir: &Path, max_bytes: u64) {
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total: u64 = 0;
    let Ok(docs) = std::fs::read_dir(dir) else { return };
    for doc in docs.flatten() {
        let Ok(pages) = std::fs::read_dir(doc.path()) else { continue };
        for f in pages.flatten() {
            if let Ok(meta) = f.metadata() {
                let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
                total += meta.len();
                files.push((f.path(), meta.len(), mtime));
            }
        }
    }
    if total <= max_bytes {
        return;
    }
    files.sort_by_key(|(_, _, m)| *m); // oldest first
    for (path, len, _) in files {
        if total <= max_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
    // Drop now-empty document directories.
    if let Ok(docs) = std::fs::read_dir(dir) {
        for doc in docs.flatten() {
            let p = doc.path();
            if p.is_dir() && std::fs::read_dir(&p).map(|mut d| d.next().is_none()).unwrap_or(false) {
                let _ = std::fs::remove_dir(&p);
            }
        }
    }
}

#[tauri::command]
async fn render_thumbnail(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
    max_width: u32,
    page_width_pt: f32,
    rotation: Option<u8>,
) -> Result<RenderedPayload, String> {
    let rot_q = rotation.unwrap_or(0) % 4;

    // Document identity for the on-disk key. Memoised in the render cache and
    // invalidated alongside it on every mutation (remove_document). Read into a
    // local so the lock guard is not held across the await below.
    let existing_id = state.cache.lock().thumb_id(document);
    let id = match existing_id {
        Some(h) => Some(h),
        None => {
            let engine = state.engine.clone();
            // Hash on the blocking pool too: hashing a large document on an
            // async worker stalls every other in-flight command.
            match tokio::task::spawn_blocking(move || {
                engine.document_bytes(document).map(|bytes| content_hash(&bytes))
            })
            .await
            .map_err(|e| e.to_string())?
            {
                Ok(h) => {
                    state.cache.lock().set_thumb_id(document, h);
                    Some(h)
                }
                // No persistent identity (e.g. transient doc) → skip disk cache.
                Err(_) => None,
            }
        }
    };

    let disk_file = id.and_then(|h| {
        thumb_cache_dir(&app)
            .ok()
            .map(|d| d.join(format!("{h:016x}")).join(format!("p{page}_w{max_width}_r{rot_q}.jpg")))
    });

    // Disk hit: skip PDFium entirely.
    if let Some(file) = disk_file.clone() {
        let hit = tokio::task::spawn_blocking(move || std::fs::read(&file).ok())
            .await
            .map_err(|e| e.to_string())?;
        if let Some(jpg) = hit {
            let b64 = base64::engine::general_purpose::STANDARD.encode(&jpg);
            return Ok(RenderedPayload {
                width: 0,
                height: 0,
                data_url: format!("data:image/jpeg;base64,{b64}"),
            });
        }
    }

    let pt = page_width_pt.max(1.0);
    let zoom = (max_width as f32 / pt).clamp(0.05, 1.0);
    let payload = render_internal(state, document, page, zoom, rotation, RenderFor::Thumbnail).await?;

    // Persist to disk (best-effort; never fail the render on a cache write).
    if let Some(file) = disk_file {
        if let Some(jpg) = data_url_jpeg(&payload.data_url) {
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&file, &jpg);
            })
            .await;
        }
    }

    Ok(payload)
}

#[tauri::command]
async fn page_text_layout_cmd(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
) -> Result<Vec<TextRun>, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        engine
            .page_text_layout(document, PageIndex(page))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn page_links_cmd(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
) -> Result<Vec<PageLink>, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        engine
            .page_links(document, PageIndex(page))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_attachments_cmd(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<Vec<AttachmentInfo>, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        engine.list_attachments(document).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_attachment_cmd(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    index: u32,
    path: String,
) -> Result<(), String> {
    let engine = state.engine.clone();
    let data = tokio::task::spawn_blocking(move || {
        engine.read_attachment(document, index).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    tokio::task::spawn_blocking(move || std::fs::write(&path, &data).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

/// Writes the open document to `path`. Returns the revision written (see
/// `DocUndo::revision`): the UI marks exactly that state as saved.
#[tauri::command]
async fn save_pdf_as(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    path: String,
) -> Result<u64, String> {
    // Read the revision before the bytes. A mutation reloads the bytes
    // first and records its revision after, so a racing edit can only make
    // this revision older than the bytes (the UI then shows "unsaved"),
    // never newer.
    let revision = state.undo.lock().revision(document).revision;
    let engine = state.engine.clone();
    let crypto = state.doc_crypto.lock().get(&document).cloned();
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        match crypto {
            // Re-apply password protection unless the resident bytes are
            // still the original encrypted file (flatten failed on open).
            Some(c) if !pdf_mutate::probably_encrypted(&bytes) => {
                let enc = pdf_mutate::encrypt_pdf(
                    &bytes,
                    &c.user_password,
                    &c.owner_password,
                    c.permissions,
                )
                .map_err(|e| format!("encrypt: {e}"))?;
                tracing::info!("save_pdf_as: re-encrypted ({} -> {} bytes)", bytes.len(), enc.len());
                Ok(enc)
            }
            _ => Ok(bytes),
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    let len = bytes.len();
    let dest = PathBuf::from(&path);
    tokio::task::spawn_blocking(move || write_file_atomic(&dest, &bytes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("write {path}: {e}"))?;
    tracing::info!("save_pdf_as: wrote {len} bytes to {path}");
    Ok(revision)
}

/// Write `bytes` to `dest` without ever leaving a half-written file behind:
/// the data goes to a sibling temp file first and is then renamed over the
/// target. "Save" overwrites the user's original, so a crash or full disk
/// mid-write must not destroy it. Falls back to a direct write when the
/// folder doesn't allow creating the temp file.
fn write_file_atomic(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document.pdf".into());
    let tmp = dest.with_file_name(format!(".{name}.docura-tmp"));
    let mut f = match std::fs::File::create(&tmp) {
        Ok(f) => f,
        Err(_) => return std::fs::write(dest, bytes),
    };
    let written = f.write_all(bytes).and_then(|_| f.sync_all());
    drop(f);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    // std::fs::rename replaces an existing target on Windows too.
    if let Err(e) = std::fs::rename(&tmp, dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

// ---------- Export (v0.9: images / text / HTML) ----------

#[derive(Deserialize)]
struct ExportImagesArgs {
    /// "png" | "jpg"
    format: String,
    dpi: u32,
    /// 0-based page indices.
    pages: Vec<u32>,
    dir: String,
    /// Filename stem; pages are written as `<base>_pNNN.<ext>`.
    base: String,
}

/// Render the given pages at `dpi` and write one image file per page.
/// Returns the number of files written.
#[tauri::command]
async fn export_pages_as_images(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    args: ExportImagesArgs,
) -> Result<u32, String> {
    if args.pages.is_empty() {
        return Err("export_pages_as_images: no pages".into());
    }
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<u32, String> {
        let t = std::time::Instant::now();
        let zoom = (args.dpi.clamp(36, 1200)) as f32 / 72.0;
        let ext = if args.format == "png" { "png" } else { "jpg" };
        let dir = std::path::Path::new(&args.dir);
        let mut written = 0u32;
        for &p in &args.pages {
            let r = engine
                .render(RenderRequest {
                    document,
                    page: PageIndex(p),
                    zoom: ZoomLevel(zoom),
                    rotation: Rotation::R0,
                })
                .map_err(|e| e.to_string())?;
            let path = dir.join(format!("{}_p{:03}.{}", args.base, p + 1, ext));
            if ext == "jpg" {
                let jpeg = encode_jpeg(r.width_px, r.height_px, &r.rgba, 90, false)?;
                std::fs::write(&path, jpeg).map_err(|e| format!("write {}: {e}", path.display()))?;
            } else {
                image::save_buffer(
                    &path,
                    &r.rgba,
                    r.width_px,
                    r.height_px,
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(|e| format!("write {}: {e}", path.display()))?;
            }
            written += 1;
        }
        tracing::info!(
            "export_pages_as_images: {} pages as {} @{}dpi in {:?}",
            written, ext, args.dpi, t.elapsed()
        );
        Ok(written)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Extract the text of every page and write it as UTF-8 plain text
/// (pages separated by a blank line). Returns the page count.
#[tauri::command]
async fn export_text_file(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    path: String,
) -> Result<u32, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<u32, String> {
        let n = engine.page_count(document).map_err(|e| e.to_string())?;
        let mut out = String::new();
        for p in 0..n {
            let text = engine
                .extract_text(document, PageIndex(p))
                .map_err(|e| e.to_string())?;
            out.push_str(text.trim_end());
            out.push_str("\n\n");
        }
        std::fs::write(&path, out).map_err(|e| format!("write {path}: {e}"))?;
        Ok(n)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Write a simple flowed-HTML version of the document (one paragraph per
/// text line, pages separated by <hr>). Meant for copy-paste, not layout
/// fidelity. Returns the page count.
#[tauri::command]
async fn export_html_file(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    path: String,
    title: String,
) -> Result<u32, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<u32, String> {
        let n = engine.page_count(document).map_err(|e| e.to_string())?;
        let mut html = String::with_capacity(64 * 1024);
        html.push_str("<!doctype html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n");
        html.push_str(&format!("<title>{}</title>\n", html_escape(&title)));
        html.push_str(
            "<style>body{font-family:system-ui,sans-serif;max-width:50rem;margin:2rem auto;\
             padding:0 1rem;line-height:1.5}p{margin:0 0 0.4em}hr{margin:2em 0;border:none;\
             border-top:1px solid #ccc}</style>\n</head>\n<body>\n",
        );
        for p in 0..n {
            if p > 0 {
                html.push_str("<hr>\n");
            }
            html.push_str(&format!("<section data-page=\"{}\">\n", p + 1));
            let text = engine
                .extract_text(document, PageIndex(p))
                .map_err(|e| e.to_string())?;
            for line in text.lines() {
                let line = line.trim_end();
                if line.is_empty() {
                    continue;
                }
                html.push_str(&format!("<p>{}</p>\n", html_escape(line)));
            }
            html.push_str("</section>\n");
        }
        html.push_str("</body>\n</html>\n");
        std::fs::write(&path, html).map_err(|e| format!("write {path}: {e}"))?;
        Ok(n)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Collect the positioned text runs of every page (input for the
/// flow-reconstruction exporters).
fn collect_page_runs(
    engine: &std::sync::Arc<dyn PdfEngine>,
    document: DocumentId,
) -> Result<Vec<Vec<TextRun>>, String> {
    let n = engine.page_count(document).map_err(|e| e.to_string())?;
    let mut pages = Vec::with_capacity(n as usize);
    for p in 0..n {
        pages.push(
            engine
                .page_text_layout(document, PageIndex(p))
                .map_err(|e| e.to_string())?,
        );
    }
    Ok(pages)
}

/// Export as Word document (.docx), text flow reconstructed from the page
/// layout. Returns the page count.
#[tauri::command]
async fn export_docx_file(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    path: String,
) -> Result<u32, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<u32, String> {
        let t = std::time::Instant::now();
        let pages = collect_page_runs(&engine, document)?;
        let bytes = pdf_export::build_docx(&pages).map_err(|e| e.to_string())?;
        std::fs::write(&path, bytes).map_err(|e| format!("write {path}: {e}"))?;
        tracing::info!("export_docx: {} pages in {:?}", pages.len(), t.elapsed());
        Ok(pages.len() as u32)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Export as Excel workbook (.xlsx), one worksheet per page with a simple
/// column-clustering table heuristic. Returns the page count.
#[tauri::command]
async fn export_xlsx_file(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    path: String,
) -> Result<u32, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<u32, String> {
        let t = std::time::Instant::now();
        let pages = collect_page_runs(&engine, document)?;
        let bytes = pdf_export::build_xlsx(&pages).map_err(|e| e.to_string())?;
        std::fs::write(&path, bytes).map_err(|e| format!("write {path}: {e}"))?;
        tracing::info!("export_xlsx: {} pages in {:?}", pages.len(), t.elapsed());
        Ok(pages.len() as u32)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Build a PDF from image files (one page per image) and open it like a
/// merge result: written to a temp file, loaded into the engine.
#[tauri::command]
async fn images_to_pdf_and_open(
    state: tauri::State<'_, AppState>,
    paths: Vec<String>,
) -> Result<MergeOpenedDocument, String> {
    if paths.is_empty() {
        return Err("images_to_pdf_and_open: no images".into());
    }
    let mut sources: Vec<Vec<u8>> = Vec::with_capacity(paths.len());
    for p in &paths {
        sources.push(
            tokio::fs::read(p)
                .await
                .map_err(|e| format!("read {p}: {e}"))?,
        );
    }
    let pdf_bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let t = std::time::Instant::now();
        let out = pdf_mutate::images_to_pdf(&sources).map_err(|e| e.to_string())?;
        tracing::info!(
            "images_to_pdf: {} images -> {:.1}KB in {:?}",
            sources.len(),
            out.len() as f64 / 1024.0,
            t.elapsed()
        );
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())??;

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!("rustpdf-images-{ts}.pdf"));
    tokio::fs::write(&tmp, &pdf_bytes)
        .await
        .map_err(|e| format!("write temp {}: {e}", tmp.display()))?;
    let tmp_str = tmp.to_string_lossy().to_string();

    let opened = open_pdf_inner(state, pdf_bytes, None)
        .await
        .map_err(|e| match e {
            OpenError::Other(s) => s,
            OpenError::PasswordRequired => "PasswordRequired".into(),
            OpenError::PasswordIncorrect => "PasswordIncorrect".into(),
        })?;
    Ok(MergeOpenedDocument {
        id: opened.id,
        page_count: opened.page_count,
        page_sizes: opened.page_sizes,
        outline: opened.outline,
        protected: opened.protected,
        detail_scale: opened.detail_scale,
        temp_path: tmp_str,
    })
}

// ---------- Office → PDF (LibreOffice headless) ----------

fn find_libreoffice() -> Option<String> {
    for env in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(base) = std::env::var(env) {
            let p = std::path::PathBuf::from(base).join("LibreOffice\\program\\soffice.exe");
            if p.exists() {
                return Some(p.to_string_lossy().to_string());
            }
        }
    }
    // PATH fallback (covers portable installs and non-Windows).
    let ok = no_window(std::process::Command::new("soffice").arg("--version"))
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if ok {
        return Some("soffice".into());
    }
    None
}

/// Convert an Office file (docx/xlsx/pptx/odt/…) to PDF via LibreOffice
/// headless and open the result like a merge output. Fails with the
/// `LIBREOFFICE_MISSING` marker when no LibreOffice install is found.
#[tauri::command]
async fn office_to_pdf_and_open(
    state: tauri::State<'_, AppState>,
    path: String,
) -> Result<MergeOpenedDocument, String> {
    let soffice = tokio::task::spawn_blocking(find_libreoffice)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("LIBREOFFICE_MISSING")?;

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let outdir = std::env::temp_dir().join(format!("rustpdf-office-{ts}"));
    tokio::fs::create_dir_all(&outdir)
        .await
        .map_err(|e| format!("temp dir: {e}"))?;

    let src = path.clone();
    let out = outdir.clone();
    let produced = tokio::task::spawn_blocking(move || -> Result<std::path::PathBuf, String> {
        let t = std::time::Instant::now();
        let output = no_window(
            std::process::Command::new(&soffice)
                .args(["--headless", "--norestore", "--convert-to", "pdf", "--outdir"])
                .arg(&out)
                .arg(&src),
        )
        .output()
        .map_err(|e| format!("soffice: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "soffice exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        // LibreOffice writes <stem>.pdf into outdir; pick whatever PDF landed.
        let pdf = std::fs::read_dir(&out)
            .map_err(|e| e.to_string())?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pdf")))
            .ok_or_else(|| {
                format!(
                    "no PDF produced: {}",
                    String::from_utf8_lossy(&output.stdout).trim()
                )
            })?;
        tracing::info!("office_to_pdf: {} in {:?}", pdf.display(), t.elapsed());
        Ok(pdf)
    })
    .await
    .map_err(|e| e.to_string())??;

    let pdf_bytes = tokio::fs::read(&produced)
        .await
        .map_err(|e| format!("read {}: {e}", produced.display()))?;
    let tmp_str = produced.to_string_lossy().to_string();

    let opened = open_pdf_inner(state, pdf_bytes, None)
        .await
        .map_err(|e| match e {
            OpenError::Other(s) => s,
            OpenError::PasswordRequired => "PasswordRequired".into(),
            OpenError::PasswordIncorrect => "PasswordIncorrect".into(),
        })?;
    Ok(MergeOpenedDocument {
        id: opened.id,
        page_count: opened.page_count,
        page_sizes: opened.page_sizes,
        outline: opened.outline,
        protected: opened.protected,
        detail_scale: opened.detail_scale,
        temp_path: tmp_str,
    })
}

#[derive(Deserialize)]
struct RedactRegion {
    page: u32,
    rect: RectPt,
}

/// Permanently redact regions: affected pages are rasterised at ~200 DPI
/// with the regions blacked out in pixel data, then the page content is
/// replaced by that bitmap. Original text/vector/image data and the page's
/// annotations are removed from the file.
#[tauri::command]
async fn redact_regions(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    regions: Vec<RedactRegion>,
) -> Result<DocSnapshot, String> {
    if regions.is_empty() {
        return Err("redact_regions: no regions".into());
    }
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        // ~200 DPI: enough for crisp print/zoom, keeps file sizes sane.
        const REDACT_ZOOM: f32 = 200.0 / 72.0;
        let mut by_page: HashMap<u32, Vec<RectPt>> = HashMap::new();
        for r in regions {
            by_page.entry(r.page).or_default().push(r.rect);
        }
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        for (page, rects) in by_page {
            let sz = engine
                .page_size(document, PageIndex(page))
                .map_err(|e| e.to_string())?;
            let mut rendered = engine
                .render(RenderRequest {
                    document,
                    page: PageIndex(page),
                    zoom: ZoomLevel(REDACT_ZOOM),
                    rotation: Rotation::R0,
                })
                .map_err(|e| e.to_string())?;
            let (w, h) = (rendered.width_px, rendered.height_px);
            let sx = w as f32 / sz.width_pt;
            let sy = h as f32 / sz.height_pt;
            for r in rects {
                let x0 = ((r.x0.min(r.x1) * sx).floor() as i64).clamp(0, w as i64) as u32;
                let x1 = ((r.x0.max(r.x1) * sx).ceil() as i64).clamp(0, w as i64) as u32;
                let y0 = ((r.y0.min(r.y1) * sy).floor() as i64).clamp(0, h as i64) as u32;
                let y1 = ((r.y0.max(r.y1) * sy).ceil() as i64).clamp(0, h as i64) as u32;
                for y in y0..y1 {
                    let row = (y * w + x0) as usize * 4;
                    let end = (y * w + x1) as usize * 4;
                    for px in rendered.rgba[row..end].as_chunks_mut::<4>().0 {
                        px[0] = 0;
                        px[1] = 0;
                        px[2] = 0;
                        px[3] = 255;
                    }
                }
            }
            let jpeg = encode_jpeg(w, h, &rendered.rgba, 90, false)?;
            mdoc.replace_page_with_jpeg(page, jpeg, w, h, sz.width_pt, sz.height_pt)
                .map_err(|e| e.to_string())?;
        }
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("redact_regions: {:?}", t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

/// Strip /Info, XMP metadata and /PieceInfo from the document.
#[tauri::command]
async fn sanitize_metadata_cmd(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<u32, String> {
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes, removed) =
        tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>, u32), String> {
            let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
            let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
            let removed = mdoc.sanitize_metadata().map_err(|e| e.to_string())?;
            let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
            Ok((bytes, out, removed))
        })
        .await
        .map_err(|e| e.to_string())??;
    if removed == 0 {
        // Nothing stripped: don't push a no-op undo step (which would also
        // wipe the redo stack).
        return Ok(0);
    }

    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    Ok(removed)
}

/// Group the chars of one regex match into per-line rects (chars whose
/// vertical extents overlap merge into one box), padded by 1 pt so the
/// redaction fully covers glyph edges.
fn match_line_rects(chars: &[pdf_types::CharBox]) -> Vec<RectPt> {
    let mut out: Vec<RectPt> = Vec::new();
    for cb in chars {
        let r = cb.rect_pt;
        if r.x1 <= r.x0 || r.y1 <= r.y0 {
            continue;
        }
        if let Some(last) = out.last_mut() {
            let overlaps = r.y0 < last.y1 && last.y0 < r.y1;
            if overlaps {
                last.x0 = last.x0.min(r.x0);
                last.x1 = last.x1.max(r.x1);
                last.y0 = last.y0.min(r.y0);
                last.y1 = last.y1.max(r.y1);
                continue;
            }
        }
        out.push(r);
    }
    for r in &mut out {
        r.x0 = (r.x0 - 1.0).max(0.0);
        r.y0 = (r.y0 - 1.0).max(0.0);
        r.x1 += 1.0;
        r.y1 += 1.0;
    }
    out
}

#[derive(Serialize)]
struct PatternRegion {
    page: u32,
    rect: RectPt,
}

/// Find regex matches in the page text and return their regions (one rect
/// per matched line). The UI adds them as pending redaction marks — the
/// user reviews and applies them through the normal redaction flow.
#[tauri::command]
async fn find_pattern_regions(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    pattern: String,
) -> Result<Vec<PatternRegion>, String> {
    let re = regex::Regex::new(&pattern).map_err(|e| format!("regex: {e}"))?;
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<Vec<PatternRegion>, String> {
        let n = engine.page_count(document).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for p in 0..n {
            let chars = engine
                .page_char_boxes(document, PageIndex(p))
                .map_err(|e| e.to_string())?;
            let mut text = String::with_capacity(chars.len());
            let mut offsets = Vec::with_capacity(chars.len());
            for cb in &chars {
                offsets.push(text.len());
                text.push(cb.ch);
            }
            for m in re.find_iter(&text) {
                let start = offsets.partition_point(|&o| o < m.start());
                let end = offsets.partition_point(|&o| o < m.end());
                for rect in match_line_rects(&chars[start..end]) {
                    out.push(PatternRegion { page: p, rect });
                }
            }
        }
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct HiddenAnnotInfo {
    page: u32,
    subtype: String,
}

#[derive(Serialize)]
struct HiddenTextInfo {
    page: u32,
    text: String,
}

#[derive(Serialize)]
struct HiddenContentReport {
    layers: Vec<pdf_types::LayerInfo>,
    annotations: Vec<HiddenAnnotInfo>,
    invisible_text: Vec<HiddenTextInfo>,
}

/// Scan the document for content a reader doesn't (obviously) see:
/// optional-content layers (with their visibility), comments/annotations,
/// and text drawn with the invisible rendering mode.
#[tauri::command]
async fn find_hidden_content(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<HiddenContentReport, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<HiddenContentReport, String> {
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let layers = mdoc.list_layers();
        // Links, popups and form widgets aren't "hidden" content — skip them.
        let annotations = mdoc
            .list_annotations()
            .into_iter()
            .filter(|a| !matches!(a.subtype.as_str(), "Link" | "Popup" | "Widget"))
            .map(|a| HiddenAnnotInfo {
                page: a.page,
                subtype: a.subtype,
            })
            .collect();
        let n = engine.page_count(document).map_err(|e| e.to_string())?;
        let mut invisible_text = Vec::new();
        for p in 0..n {
            for text in engine
                .page_hidden_text(document, PageIndex(p))
                .map_err(|e| e.to_string())?
            {
                invisible_text.push(HiddenTextInfo { page: p, text });
            }
        }
        Ok(HiddenContentReport {
            layers,
            annotations,
            invisible_text,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct PdfSecurityInfo {
    protected: bool,
    has_user_password: bool,
    permissions: pdf_mutate::PermissionOptions,
}

#[tauri::command]
fn get_pdf_security(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> PdfSecurityInfo {
    match state.doc_crypto.lock().get(&document) {
        Some(c) => PdfSecurityInfo {
            protected: true,
            has_user_password: !c.user_password.is_empty(),
            permissions: c.permissions,
        },
        None => PdfSecurityInfo {
            protected: false,
            has_user_password: false,
            permissions: pdf_mutate::PermissionOptions::default(),
        },
    }
}

#[tauri::command]
async fn set_pdf_protection(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    user_password: String,
    owner_password: String,
    permissions: pdf_mutate::PermissionOptions,
) -> Result<(), String> {
    if user_password.is_empty() && owner_password.is_empty() {
        return Err("a user or owner password is required".into());
    }
    // If flattening failed on open, the resident bytes are still encrypted;
    // `save_pdf_as` would silently keep the original protection and drop
    // these settings. Refuse instead of pretending it worked.
    let engine = state.engine.clone();
    let still_encrypted =
        tokio::task::spawn_blocking(move || engine.is_protected(document).unwrap_or(false))
            .await
            .map_err(|e| e.to_string())?;
    if still_encrypted {
        return Err(
            "the document could not be converted to an editable copy; its existing protection cannot be changed"
                .into(),
        );
    }
    state.doc_crypto.lock().insert(
        document,
        DocCrypto { user_password, owner_password, permissions },
    );
    Ok(())
}

#[tauri::command]
fn remove_pdf_protection(state: tauri::State<'_, AppState>, document: DocumentId) {
    state.doc_crypto.lock().remove(&document);
}

#[derive(Serialize)]
struct DocSnapshot {
    page_count: u32,
    page_sizes: Vec<PageSize>,
    outline: Vec<OutlineNode>,
    detail_scale: Option<f32>,
}

async fn snapshot_doc(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<DocSnapshot, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<DocSnapshot, String> {
        let page_count = engine.page_count(document).map_err(|e| e.to_string())?;
        let mut page_sizes = Vec::with_capacity(page_count as usize);
        for i in 0..page_count {
            let sz = engine
                .page_size(document, PageIndex(i))
                .map_err(|e| e.to_string())?;
            page_sizes.push(sz);
        }
        let outline = engine.outline(document).unwrap_or_default();
        let detail_scale = engine.detail_scale(document);
        Ok(DocSnapshot {
            page_count,
            page_sizes,
            outline,
            detail_scale,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn delete_page(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
) -> Result<DocSnapshot, String> {
    delete_pages_inner(state, document, vec![page]).await
}

#[tauri::command]
async fn delete_pages(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    pages: Vec<u32>,
) -> Result<DocSnapshot, String> {
    delete_pages_inner(state, document, pages).await
}

async fn delete_pages_inner(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    pages: Vec<u32>,
) -> Result<DocSnapshot, String> {
    let engine = state.engine.clone();
    let pages_for_task = pages.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let _new_count = mdoc.delete_pages(&pages_for_task).map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("delete_pages {:?}: {:?}", pages_for_task, t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    // Invalidate render cache for this doc before reload so stale keys don't
    // resolve to removed pages.
    state.cache.lock().remove_document(document);

    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);

    snapshot_doc(state, document).await
}

#[tauri::command]
async fn extract_pages(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    pages: Vec<u32>,
    path: String,
) -> Result<(), String> {
    if pages.is_empty() {
        return Err("extract_pages: no pages given".to_string());
    }
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let out = mdoc.extract_to_bytes(&pages).map_err(|e| e.to_string())?;
        std::fs::write(&path, &out).map_err(|e| e.to_string())?;
        tracing::info!(
            "extract_pages {:?} → {} ({:.1}KB) in {:?}",
            pages,
            path,
            out.len() as f64 / 1024.0,
            t.elapsed()
        );
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(())
}

#[tauri::command]
async fn save_region(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
    rect: RectPt,
    path: String,
) -> Result<(), String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let out = mdoc
            .extract_region_to_bytes(page, rect)
            .map_err(|e| e.to_string())?;
        std::fs::write(&path, &out).map_err(|e| format!("write {path}: {e}"))?;
        tracing::info!(
            "save_region page={} rect={:?} → {} ({:.1}KB) in {:?}",
            page,
            rect,
            path,
            out.len() as f64 / 1024.0,
            t.elapsed()
        );
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn reorder_pages(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    order: Vec<u32>,
) -> Result<DocSnapshot, String> {
    if order.is_empty() {
        return Err("reorder_pages: empty order".to_string());
    }
    let engine = state.engine.clone();
    let order_for_task = order.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        mdoc.reorder_pages(&order_for_task).map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("reorder_pages n={}: {:?}", order_for_task.len(), t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);

    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);

    snapshot_doc(state, document).await
}

#[tauri::command]
async fn rotate_pages(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    pages: Vec<u32>,
    degrees: i32,
) -> Result<DocSnapshot, String> {
    if pages.is_empty() {
        return Err("rotate_pages: no pages given".to_string());
    }
    let engine = state.engine.clone();
    let pages_for_task = pages.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        mdoc.rotate_pages(&pages_for_task, degrees)
            .map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!(
            "rotate_pages {:?} deg={}: {:?}",
            pages_for_task,
            degrees,
            t.elapsed()
        );
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);

    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);

    snapshot_doc(state, document).await
}

#[tauri::command]
async fn insert_pdf_files(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    paths: Vec<String>,
    at_index: u32,
    src_pages: Option<Vec<u32>>,
) -> Result<DocSnapshot, String> {
    if paths.is_empty() {
        return Err("insert_pdf_files: no paths".to_string());
    }
    let mut sources: Vec<Vec<u8>> = Vec::with_capacity(paths.len());
    for p in &paths {
        let bytes = tokio::fs::read(p)
            .await
            .map_err(|e| format!("read {p}: {e}"))?;
        // lopdf cannot parse encrypted inputs — the merge would silently
        // produce a broken document.
        if pdf_mutate::is_encrypted_pdf(&bytes) {
            return Err(format!("ENCRYPTED_INPUT:{p}"));
        }
        sources.push(bytes);
    }
    let engine = state.engine.clone();
    let paths_len = paths.len();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let mut at = at_index;
        for (i, src) in sources.iter().enumerate() {
            let filter = if i == 0 { src_pages.as_deref() } else { None };
            let before = mdoc.page_count();
            let after = mdoc.insert_pdf(src, filter, at).map_err(|e| e.to_string())?;
            at += after.saturating_sub(before);
        }
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!(
            "insert_pdf_files n_files={} at={} total_bytes={} in {:?}",
            paths_len,
            at_index,
            out.len(),
            t.elapsed()
        );
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);

    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        engine
            .reload_bytes(document, new_bytes)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);

    snapshot_doc(state, document).await
}

#[derive(Serialize)]
struct SplitResult {
    files: Vec<String>,
}

fn parse_ranges(spec: &str, page_count: u32) -> Result<Vec<Vec<u32>>, String> {
    let mut groups: Vec<Vec<u32>> = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let group = if let Some((a, b)) = part.split_once('-') {
            let a: u32 = a.trim().parse().map_err(|_| format!("bad range: {part}"))?;
            let b: u32 = b.trim().parse().map_err(|_| format!("bad range: {part}"))?;
            if a == 0 || b == 0 || a > b {
                return Err(format!("bad range: {part}"));
            }
            if b > page_count {
                return Err(format!("range {part} exceeds page count {page_count}"));
            }
            ((a - 1)..b).collect()
        } else {
            let v: u32 = part.parse().map_err(|_| format!("bad page: {part}"))?;
            if v == 0 || v > page_count {
                return Err(format!("page {part} out of range"));
            }
            vec![v - 1]
        };
        groups.push(group);
    }
    if groups.is_empty() {
        return Err("no ranges specified".into());
    }
    Ok(groups)
}

#[tauri::command]
async fn split_pdf(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    ranges: String,
    out_dir: String,
    base_name: String,
) -> Result<SplitResult, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<SplitResult, String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let page_count = mdoc.page_count();
        let groups = parse_ranges(&ranges, page_count)?;
        let dir = PathBuf::from(&out_dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {out_dir}: {e}"))?;
        let mut written: Vec<String> = Vec::with_capacity(groups.len());
        for (i, group) in groups.iter().enumerate() {
            let out_bytes = mdoc.extract_to_bytes(group).map_err(|e| e.to_string())?;
            let suffix = if group.len() == 1 {
                format!("page_{}", group[0] + 1)
            } else {
                format!("pages_{}-{}", group[0] + 1, group[group.len() - 1] + 1)
            };
            let name = format!("{base_name}_part{:02}_{suffix}.pdf", i + 1);
            let p = dir.join(&name);
            std::fs::write(&p, &out_bytes)
                .map_err(|e| format!("write {}: {e}", p.display()))?;
            written.push(p.to_string_lossy().to_string());
        }
        tracing::info!(
            "split_pdf: {} parts in {:?}",
            written.len(),
            t.elapsed()
        );
        Ok(SplitResult { files: written })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct MergeOpenedDocument {
    id: DocumentId,
    page_count: u32,
    page_sizes: Vec<PageSize>,
    outline: Vec<OutlineNode>,
    protected: bool,
    detail_scale: Option<f32>,
    temp_path: String,
}

#[tauri::command]
async fn merge_files_and_open(
    state: tauri::State<'_, AppState>,
    paths: Vec<String>,
) -> Result<MergeOpenedDocument, String> {
    if paths.len() < 2 {
        return Err("merge_files_and_open: need at least 2 files".to_string());
    }
    let mut sources: Vec<Vec<u8>> = Vec::with_capacity(paths.len());
    for p in &paths {
        let bytes = tokio::fs::read(p)
            .await
            .map_err(|e| format!("read {p}: {e}"))?;
        if pdf_mutate::is_encrypted_pdf(&bytes) {
            return Err(format!("ENCRYPTED_INPUT:{p}"));
        }
        sources.push(bytes);
    }
    let merged_bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let t = std::time::Instant::now();
        let mut iter = sources.into_iter();
        let base = iter.next().ok_or("empty sources")?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&base).map_err(|e| e.to_string())?;
        for src in iter {
            let at = mdoc.page_count();
            mdoc.insert_pdf(&src, None, at)
                .map_err(|e| e.to_string())?;
        }
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!(
            "merge_files_and_open: {} files -> {:.1}KB in {:?}",
            0, // len moved; printed via paths.len() below
            out.len() as f64 / 1024.0,
            t.elapsed()
        );
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())??;

    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!("rustpdf-merged-{ts}.pdf"));
    tokio::fs::write(&tmp, &merged_bytes)
        .await
        .map_err(|e| format!("write temp {}: {e}", tmp.display()))?;
    let tmp_str = tmp.to_string_lossy().to_string();

    let opened = open_pdf_inner(state, merged_bytes, None)
        .await
        .map_err(|e| match e {
            OpenError::Other(s) => s,
            OpenError::PasswordRequired => "PasswordRequired".into(),
            OpenError::PasswordIncorrect => "PasswordIncorrect".into(),
        })?;
    Ok(MergeOpenedDocument {
        id: opened.id,
        page_count: opened.page_count,
        page_sizes: opened.page_sizes,
        outline: opened.outline,
        protected: false,
        detail_scale: opened.detail_scale,
        temp_path: tmp_str,
    })
}

#[derive(Deserialize)]
struct WatermarkArgs {
    text: String,
    #[serde(default = "default_wm_font")]
    font_size: f32,
    #[serde(default = "default_wm_rot")]
    rotation_deg: f32,
    #[serde(default = "default_wm_opacity")]
    opacity: f32,
    #[serde(default = "default_wm_gray")]
    gray: f32,
}
fn default_wm_font() -> f32 { 72.0 }
fn default_wm_rot() -> f32 { 45.0 }
fn default_wm_opacity() -> f32 { 0.25 }
fn default_wm_gray() -> f32 { 0.5 }

#[tauri::command]
async fn add_watermark(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    args: WatermarkArgs,
) -> Result<DocSnapshot, String> {
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let opts = pdf_mutate::WatermarkOptions {
            font_size: args.font_size,
            rotation_deg: args.rotation_deg,
            opacity: args.opacity,
            gray: args.gray,
        };
        mdoc.add_text_watermark(&args.text, &opts)
            .map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("add_watermark: {:?}", t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

#[derive(Deserialize)]
struct HeaderFooterArgs {
    #[serde(default)] header_left: String,
    #[serde(default)] header_center: String,
    #[serde(default)] header_right: String,
    #[serde(default)] footer_left: String,
    #[serde(default)] footer_center: String,
    #[serde(default)] footer_right: String,
    #[serde(default = "default_hf_font")]
    font_size: f32,
    #[serde(default = "default_hf_margin")]
    margin_pt: f32,
    #[serde(default = "default_hf_first")]
    first_page_number: u32,
    #[serde(default = "default_hf_gray")]
    gray: f32,
}
fn default_hf_font() -> f32 { 10.0 }
fn default_hf_margin() -> f32 { 24.0 }
fn default_hf_first() -> u32 { 1 }
fn default_hf_gray() -> f32 { 0.0 }

#[tauri::command]
async fn add_header_footer(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    args: HeaderFooterArgs,
) -> Result<DocSnapshot, String> {
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let opts = pdf_mutate::HeaderFooterOptions {
            header_left: args.header_left,
            header_center: args.header_center,
            header_right: args.header_right,
            footer_left: args.footer_left,
            footer_center: args.footer_center,
            footer_right: args.footer_right,
            font_size: args.font_size,
            margin_pt: args.margin_pt,
            first_page_number: args.first_page_number,
            gray: args.gray,
        };
        mdoc.add_header_footer(&opts).map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("add_header_footer: {:?}", t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

#[derive(Deserialize)]
struct ImageWatermarkArgs {
    image_path: String,
    #[serde(default = "default_iw_scale")]
    scale_frac: f32,
    #[serde(default)]
    rotation_deg: f32,
    #[serde(default = "default_iw_opacity")]
    opacity: f32,
    #[serde(default = "default_iw_anchor")]
    anchor: String,
    #[serde(default = "default_iw_margin")]
    margin_pt: f32,
}
fn default_iw_scale() -> f32 { 0.4 }
fn default_iw_opacity() -> f32 { 0.5 }
fn default_iw_anchor() -> String { "center".into() }
fn default_iw_margin() -> f32 { 36.0 }

fn parse_image_anchor(s: &str) -> pdf_mutate::ImageAnchor {
    match s.to_ascii_lowercase().as_str() {
        "topleft" | "top_left" | "tl" => pdf_mutate::ImageAnchor::TopLeft,
        "topright" | "top_right" | "tr" => pdf_mutate::ImageAnchor::TopRight,
        "bottomleft" | "bottom_left" | "bl" => pdf_mutate::ImageAnchor::BottomLeft,
        "bottomright" | "bottom_right" | "br" => pdf_mutate::ImageAnchor::BottomRight,
        _ => pdf_mutate::ImageAnchor::Center,
    }
}

#[tauri::command]
async fn add_image_watermark(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    args: ImageWatermarkArgs,
) -> Result<DocSnapshot, String> {
    let img_bytes = tokio::fs::read(&args.image_path)
        .await
        .map_err(|e| format!("read {}: {e}", args.image_path))?;
    let engine = state.engine.clone();
    let anchor = parse_image_anchor(&args.anchor);
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let opts = pdf_mutate::ImageWatermarkOptions {
            scale_frac: args.scale_frac,
            rotation_deg: args.rotation_deg,
            opacity: args.opacity,
            anchor,
            margin_pt: args.margin_pt,
        };
        mdoc.add_image_watermark(&img_bytes, &opts)
            .map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("add_image_watermark: {:?}", t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

#[derive(Deserialize)]
struct AnnotationArgs {
    page: u32,
    rects: Vec<RectPt>,
    /// `"highlight"` | `"underline"` | `"strikeout"`. Default highlight.
    #[serde(default = "default_markup_kind")]
    kind: String,
    /// RGB 0..1; default yellow.
    #[serde(default = "default_markup_color")]
    color: [f32; 3],
    #[serde(default = "default_markup_opacity")]
    opacity: f32,
    #[serde(default)]
    contents: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default = "default_print_flag")]
    print: bool,
}
fn default_markup_kind() -> String { "highlight".into() }
fn default_markup_color() -> [f32; 3] { [1.0, 0.95, 0.0] }
fn default_markup_opacity() -> f32 { 0.4 }
fn default_print_flag() -> bool { true }

fn parse_markup_kind(s: &str) -> pdf_mutate::MarkupKind {
    match s.to_ascii_lowercase().as_str() {
        "underline" => pdf_mutate::MarkupKind::Underline,
        "strikeout" | "strike" | "strikethrough" => pdf_mutate::MarkupKind::StrikeOut,
        "squiggly" | "wavy" => pdf_mutate::MarkupKind::Squiggly,
        _ => pdf_mutate::MarkupKind::Highlight,
    }
}

#[tauri::command]
async fn add_annotation(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    args: AnnotationArgs,
) -> Result<DocSnapshot, String> {
    if args.rects.is_empty() {
        return Err("add_annotation: no rects".into());
    }
    let engine = state.engine.clone();
    let kind = parse_markup_kind(&args.kind);
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let annot = pdf_mutate::MarkupAnnotation {
            kind,
            rects: args.rects,
            color: args.color,
            opacity: args.opacity,
            contents: args.contents,
            author: args.author,
            print: args.print,
        };
        mdoc.add_markup_annotation(args.page, &annot)
            .map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("add_annotation page={} kind={:?}: {:?}", args.page, kind, t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

/// Delete a single annotation (by the id reported by `list_annotations`) from
/// a page. Returns the refreshed snapshot. No-op if the id is not found.
#[tauri::command]
async fn delete_annotation(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
    id: String,
) -> Result<DocSnapshot, String> {
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes, removed) =
        tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>, bool), String> {
            let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
            let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
            let removed = mdoc.delete_annotation(page, &id).map_err(|e| e.to_string())?;
            if !removed {
                // Nothing to write; signal caller to skip reload.
                return Ok((bytes.clone(), bytes, false));
            }
            let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
            Ok((bytes, out, true))
        })
        .await
        .map_err(|e| e.to_string())??;

    if !removed {
        return snapshot_doc(state, document).await;
    }
    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

#[derive(Deserialize)]
struct ShapeArgs {
    page: u32,
    /// `"rect"` | `"circle"` | `"line"` | `"arrow"` | `"arrow2"` (both ends)
    /// | `"polygon"` | `"cloud"` | `"polyline"`.
    kind: String,
    /// (x0, y0, x1, y1) in PDF points, top-origin. Unused for the
    /// vertex-based kinds.
    #[serde(default)]
    rect: RectPt,
    /// Corner points (x, y) in PDF points, top-origin, for `"polygon"`,
    /// `"cloud"` and `"polyline"`.
    #[serde(default)]
    vertices: Vec<[f32; 2]>,
    /// Name of the shape for comment lists (/Subj), e.g. "Stern".
    #[serde(default)]
    subject: Option<String>,
    /// RGB stroke color 0..1.
    #[serde(default = "default_shape_stroke")]
    stroke: [f32; 3],
    /// Optional fill color (rect/circle only).
    #[serde(default)]
    fill: Option<[f32; 3]>,
    #[serde(default = "default_shape_border_width")]
    border_width: f32,
    #[serde(default = "default_shape_opacity")]
    opacity: f32,
    #[serde(default)]
    contents: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default = "default_print_flag")]
    print: bool,
}
fn default_shape_stroke() -> [f32; 3] { [0.85, 0.1, 0.1] }
fn default_shape_border_width() -> f32 { 1.5 }
fn default_shape_opacity() -> f32 { 1.0 }

#[tauri::command]
async fn add_shape(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    args: ShapeArgs,
) -> Result<DocSnapshot, String> {
    let kind = match args.kind.to_ascii_lowercase().as_str() {
        "rect" | "rectangle" | "square" => pdf_mutate::ShapeKind::Square,
        "circle" | "ellipse" | "oval" => pdf_mutate::ShapeKind::Circle,
        "line" => pdf_mutate::ShapeKind::Line {
            arrow_start: pdf_mutate::LineEnding::None,
            arrow_end: pdf_mutate::LineEnding::None,
        },
        "arrow" => pdf_mutate::ShapeKind::Line {
            arrow_start: pdf_mutate::LineEnding::None,
            arrow_end: pdf_mutate::LineEnding::OpenArrow,
        },
        "arrow2" => pdf_mutate::ShapeKind::Line {
            arrow_start: pdf_mutate::LineEnding::OpenArrow,
            arrow_end: pdf_mutate::LineEnding::OpenArrow,
        },
        "polygon" => pdf_mutate::ShapeKind::Polygon { cloudy: false },
        "cloud" => pdf_mutate::ShapeKind::Polygon { cloudy: true },
        "polyline" => pdf_mutate::ShapeKind::PolyLine {
            start: pdf_mutate::LineEnding::None,
            end: pdf_mutate::LineEnding::None,
        },
        other => return Err(format!("unknown shape kind: {other}")),
    };
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let annot = pdf_mutate::ShapeAnnotation {
            kind,
            rect: args.rect,
            vertices: args.vertices.iter().map(|v| (v[0], v[1])).collect(),
            subject: args.subject,
            stroke_color: args.stroke,
            fill_color: args.fill,
            border_width: args.border_width,
            opacity: args.opacity,
            contents: args.contents,
            author: args.author,
            print: args.print,
        };
        mdoc.add_shape_annotation(args.page, &annot)
            .map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("add_shape page={} kind={:?}: {:?}", args.page, kind, t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

#[derive(Deserialize)]
struct FreeTextArgs {
    page: u32,
    rect: RectPt,
    text: String,
    #[serde(default = "default_freetext_color")]
    color: [f32; 3],
    #[serde(default = "default_freetext_bg")]
    bg_color: [f32; 4],
    #[serde(default = "default_freetext_size")]
    font_size: f32,
    #[serde(default = "default_freetext_font")]
    font_family: String,
    #[serde(default)]
    bold: bool,
    #[serde(default)]
    italic: bool,
    #[serde(default)]
    rotation_quadrant: u8,
    #[serde(default = "default_shape_opacity")]
    opacity: f32,
    #[serde(default)]
    author: Option<String>,
    #[serde(default = "default_print_flag")]
    print: bool,
}
fn default_freetext_color() -> [f32; 3] { [0.0, 0.0, 0.0] }
fn default_freetext_size() -> f32 { 14.0 }
fn default_freetext_bg() -> [f32; 4] { [1.0, 1.0, 1.0, 1.0] }
fn default_freetext_font() -> String { "Helv".to_string() }

impl FreeTextArgs {
    fn into_annotation(self) -> (u32, pdf_mutate::FreeTextAnnotation) {
        (
            self.page,
            pdf_mutate::FreeTextAnnotation {
                rect: self.rect,
                text: self.text,
                color: self.color,
                bg_color: self.bg_color,
                font_size: self.font_size,
                font_family: self.font_family,
                bold: self.bold,
                italic: self.italic,
                rotation_quadrant: self.rotation_quadrant,
                opacity: self.opacity,
                author: self.author,
                print: self.print,
            },
        )
    }
}

/// Reload `document` from `new_bytes` and record `pre_bytes` as one undo
/// step — the tail of every mutating command.
async fn commit_mutation(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    pre_bytes: Vec<u8>,
    new_bytes: Vec<u8>,
) -> Result<DocSnapshot, String> {
    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

#[tauri::command]
async fn add_freetext(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    args: FreeTextArgs,
) -> Result<DocSnapshot, String> {
    if args.text.trim().is_empty() {
        return Err("freetext: empty text".into());
    }
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let (page, annot) = args.into_annotation();
        mdoc.add_freetext_annotation(page, &annot)
            .map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("add_freetext page={page}: {:?}", t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;
    commit_mutation(state, document, pre_bytes, new_bytes).await
}

/// Replace the text box `id` (as reported by `list_annotations`) with the
/// one described by `args` in a single undo step. Empty text deletes the box.
#[tauri::command]
async fn update_freetext(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    id: String,
    args: FreeTextArgs,
) -> Result<DocSnapshot, String> {
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let keep = !args.text.trim().is_empty();
        let (page, annot) = args.into_annotation();
        if !mdoc.delete_annotation(page, &id).map_err(|e| e.to_string())? {
            return Err("update_freetext: text box not found".into());
        }
        if keep {
            mdoc.add_freetext_annotation(page, &annot)
                .map_err(|e| e.to_string())?;
        }
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;
    commit_mutation(state, document, pre_bytes, new_bytes).await
}

/// The fonts bundled with the app (`pdf_fonts`), for the font pickers.
#[tauri::command]
fn list_fonts() -> &'static [pdf_fonts::Family] {
    pdf_fonts::families()
}

/// TrueType bytes of a bundled font face, so the text editor previews with
/// exactly the font that gets embedded.
#[tauri::command]
fn font_data(family: String, bold: bool, italic: bool) -> Result<tauri::ipc::Response, String> {
    let fam = pdf_fonts::family(&family).ok_or_else(|| format!("unknown font: {family}"))?;
    Ok(tauri::ipc::Response::new(fam.face(bold, italic).to_vec()))
}

/// Editable lines of text in the page content.
#[tauri::command]
async fn page_text_blocks_cmd(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
) -> Result<Vec<pdf_types::TextBlock>, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        engine
            .page_text_blocks(document, PageIndex(page))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Replace one line of page text (see `page_text_blocks_cmd`) with new text.
#[tauri::command]
async fn replace_page_text(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
    edit: pdf_types::TextReplace,
) -> Result<DocSnapshot, String> {
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let out = engine
            .replace_page_text(document, PageIndex(page), &edit)
            .map_err(|e| e.to_string())?;
        tracing::info!("replace_page_text page={page}: {:?}", t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;
    commit_mutation(state, document, pre_bytes, new_bytes).await
}

#[derive(Deserialize)]
struct InkArgs {
    page: u32,
    /// Each stroke is a flat list of x,y pairs in PDF points (top-origin).
    strokes: Vec<Vec<f32>>,
    #[serde(default = "default_ink_color")]
    color: [f32; 3],
    #[serde(default = "default_ink_width")]
    width: f32,
    #[serde(default = "default_shape_opacity")]
    opacity: f32,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    contents: Option<String>,
    #[serde(default = "default_print_flag")]
    print: bool,
}
fn default_ink_color() -> [f32; 3] { [0.95, 0.1, 0.1] }
fn default_ink_width() -> f32 { 1.6 }

#[tauri::command]
async fn add_ink(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    args: InkArgs,
) -> Result<DocSnapshot, String> {
    let strokes: Vec<Vec<(f32, f32)>> = args
        .strokes
        .into_iter()
        .map(|flat| {
            let mut s: Vec<(f32, f32)> = Vec::with_capacity(flat.len() / 2);
            for chunk in flat.chunks(2) {
                if chunk.len() == 2 {
                    s.push((chunk[0], chunk[1]));
                }
            }
            s
        })
        .filter(|s| s.len() >= 2)
        .collect();
    if strokes.is_empty() {
        return Err("ink: no usable strokes".into());
    }
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let annot = pdf_mutate::InkAnnotation {
            strokes,
            color: args.color,
            width: args.width,
            opacity: args.opacity,
            contents: args.contents,
            author: args.author,
            print: args.print,
        };
        mdoc.add_ink_annotation(args.page, &annot)
            .map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("add_ink page={}: {:?}", args.page, t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

#[derive(Deserialize)]
struct StampArgs {
    page: u32,
    rect: RectPt,
    image_path: String,
    /// Viewer rotation (quarter turns CW) the image is placed upright for.
    #[serde(default)]
    rotation_quadrant: u8,
    #[serde(default = "default_shape_opacity")]
    opacity: f32,
    #[serde(default)]
    contents: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default = "default_print_flag")]
    print: bool,
}

#[tauri::command]
async fn add_stamp(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    args: StampArgs,
) -> Result<DocSnapshot, String> {
    let img_bytes = tokio::fs::read(&args.image_path)
        .await
        .map_err(|e| format!("read {}: {e}", args.image_path))?;
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let annot = pdf_mutate::StampAnnotation {
            rect: args.rect,
            image: img_bytes,
            rotation_quadrant: args.rotation_quadrant,
            opacity: args.opacity,
            contents: args.contents,
            author: args.author,
            print: args.print,
        };
        mdoc.add_stamp_annotation(args.page, &annot)
            .map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("add_stamp page={}: {:?}", args.page, t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

#[derive(Deserialize)]
struct TextNoteArgs {
    page: u32,
    /// Anchor point (top-origin, PDF points) — top-left of the icon.
    x_pt: f32,
    y_pt: f32,
    contents: String,
    #[serde(default = "default_textnote_color")]
    color: [f32; 3],
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default = "default_print_flag")]
    print: bool,
}
fn default_textnote_color() -> [f32; 3] { [1.0, 0.93, 0.25] }

#[tauri::command]
async fn add_text_note(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    args: TextNoteArgs,
) -> Result<DocSnapshot, String> {
    if args.contents.trim().is_empty() {
        return Err("text note: empty contents".into());
    }
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let annot = pdf_mutate::TextNoteAnnotation {
            x_pt: args.x_pt,
            y_pt: args.y_pt,
            contents: args.contents,
            color: args.color,
            icon: args.icon,
            author: args.author,
            print: args.print,
        };
        mdoc.add_text_note_annotation(args.page, &annot)
            .map_err(|e| e.to_string())?;
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("add_text_note page={}: {:?}", args.page, t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;

    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

/// One change of the form designer to an existing field.
#[derive(Debug, serde::Deserialize)]
struct FormFieldEdit {
    page: u32,
    /// Position of the widget in its page's /Annots (`FormFieldInfo::annot_index`).
    annot_index: u32,
    /// New place; unchanged when absent.
    #[serde(default)]
    rect: Option<pdf_types::RectPt>,
    design: pdf_types::FieldDesign,
}

/// A widget of the form designer: page and position in its /Annots.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
struct FormFieldRef {
    page: u32,
    annot_index: u32,
}

/// Documents whose form scripts may run: the user said so (setting "Form
/// scripts", or the question asked once per document), or made the
/// scripts in the form designer.
static FORM_SCRIPTS_ALLOWED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<DocumentId>>> = std::sync::LazyLock::new(Default::default);

fn form_scripts_allowed(document: DocumentId) -> bool {
    FORM_SCRIPTS_ALLOWED.lock().is_ok_and(|set| set.contains(&document))
}

/// Records whether the scripts of `document` may run.
#[tauri::command]
fn set_form_scripts_allowed(document: DocumentId, allowed: bool) {
    if let Ok(mut set) = FORM_SCRIPTS_ALLOWED.lock() {
        if allowed {
            set.insert(document);
        } else {
            set.remove(&document);
        }
    }
}

/// Runs the scripts of the form on `mdoc` (formats, validation,
/// calculations; sandboxed, see `pdf_formjs`) and writes what they did.
///
/// `changed` is a field with the value the user gave it: its scripts may
/// refuse the value (`Err("FORM_REJECTED: …")`, nothing is written) or
/// adjust it; then the calculations run and every changed field with a
/// format is drawn formatted. Without `changed` every calculation and
/// format runs (after a reset or a change in the designer).
///
/// `Ok(false)`: the form has no scripts and nothing was done; the caller
/// writes the value itself.
fn run_form_scripts(mdoc: &mut pdf_mutate::MutableDoc, changed: Option<(&str, &str)>) -> Result<bool, String> {
    let form = script_form(mdoc);
    if !form.has_scripts() {
        return Ok(false);
    }
    let t = std::time::Instant::now();
    let out = pdf_formjs::commit(&form, changed).map_err(|e| e.to_string())?;
    if out.rejected {
        return Err(format!("FORM_REJECTED: {}", out.message));
    }
    // The changed field first, also when its scripts left the value alone.
    if let Some((name, value)) = changed {
        let value = out.values.get(name).map_or(value, String::as_str);
        mdoc.set_form_field(name, value).map_err(|e| e.to_string())?;
    }
    apply_script_outcome(mdoc, &form, &out, changed.map(|c| c.0));
    tracing::info!("form scripts: {} values, {} formats in {:?}", out.values.len(), out.display.len(), t.elapsed());
    Ok(true)
}

/// The form as its scripts see it.
fn script_form(mdoc: &pdf_mutate::MutableDoc) -> pdf_formjs::Form {
    use pdf_types::FormFieldKind as K;
    let (fields, order) = mdoc.form_script_fields();
    pdf_formjs::Form {
        order,
        fields: fields
            .into_iter()
            .map(|f| {
                let kind = match f.kind {
                    K::Text => "text",
                    K::Checkbox => "checkbox",
                    K::Radio => "radio",
                    K::ComboBox => "combobox",
                    K::ListBox => "listbox",
                    K::PushButton => "pushbutton",
                    K::Signature => "signature",
                    K::Unknown => "unknown",
                };
                let field = pdf_formjs::Field {
                    value: f.value,
                    kind: kind.into(),
                    default_value: f.default_value,
                    readonly: f.readonly,
                    required: f.required,
                    display: f.display,
                    options: f.options.iter().map(|o| o.label.clone()).collect(),
                    exports: f.options.iter().map(|o| o.export.clone()).collect(),
                    scripts: pdf_formjs::Scripts { keystroke: f.keystroke, validate: f.validate, calculate: f.calculate, format: f.format },
                };
                (f.name, field)
            })
            .collect(),
    }
}

/// Writes what scripts did to the document: values (but the one of
/// `written`, which the caller wrote), field states, formatted texts.
fn apply_script_outcome(mdoc: &mut pdf_mutate::MutableDoc, form: &pdf_formjs::Form, out: &pdf_formjs::Outcome, written: Option<&str>) {
    for line in &out.log {
        tracing::warn!("form script: {line}");
    }
    for (name, value) in &out.values {
        if written == Some(name.as_str()) {
            continue;
        }
        if let Err(e) = mdoc.set_form_field(name, value) {
            tracing::warn!("form script: value of {name} not written: {e}");
        }
    }
    // What rules and scripts changed about fields: shown, locked, required.
    for (name, props) in &out.props {
        let flag = |key: &str| props.get(key).and_then(serde_json::Value::as_bool);
        let display = props.get("display").and_then(serde_json::Value::as_u64).map(|d| d.min(3) as u8);
        if flag("readonly").is_none() && flag("required").is_none() && display.is_none() {
            continue;
        }
        if let Err(e) = mdoc.set_form_field_state(name, flag("readonly"), flag("required"), display) {
            tracing::warn!("form script: state of {name} not written: {e}");
        }
    }
    for (name, shown) in &out.display {
        if form.fields.get(name).is_some_and(|f| f.kind == "text" || f.kind == "combobox") {
            let _ = mdoc.show_in_form_field(name, shown);
        }
    }
}

/// What a button's script did: the document after it, and what the script
/// told the user (`app.alert`).
#[derive(serde::Serialize)]
struct FormActionResult {
    snapshot: DocSnapshot,
    alerts: Vec<String>,
}

/// Runs the script of the button at `annot_index` of `page` (its click
/// action). Refused when the scripts of the document are not allowed.
#[tauri::command]
async fn run_form_action(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
    annot_index: u32,
) -> Result<FormActionResult, String> {
    if !form_scripts_allowed(document) {
        return Err("FORM_SCRIPTS_OFF".into());
    }
    let engine = state.engine.clone();
    #[allow(clippy::type_complexity)]
    let (pre_bytes, new_bytes, alerts) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>, Vec<String>), String> {
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let design = mdoc.form_designs().remove(&(page, annot_index)).ok_or("FIELD_NOT_FOUND")?;
        if design.action != pdf_types::FieldActionKind::Script {
            return Err("FIELD_NOT_FOUND".into());
        }
        let form = script_form(&mdoc);
        let out = pdf_formjs::action(&form, &design.name, &design.action_script).map_err(|e| e.to_string())?;
        apply_script_outcome(&mut mdoc, &form, &out, None);
        let changed = mdoc.to_bytes().map_err(|e| e.to_string())?;
        Ok((bytes, changed, out.alerts))
    })
    .await
    .map_err(|e| e.to_string())??;
    let snapshot = commit_mutation(state, document, pre_bytes, new_bytes).await?;
    Ok(FormActionResult { snapshot, alerts })
}

/// Runs a change of the form designer on the document and commits it as
/// one undo step.
async fn design_form(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    what: &'static str,
    change: impl FnOnce(&mut pdf_mutate::MutableDoc) -> Result<(), pdf_mutate::MutateError> + Send + 'static,
) -> Result<DocSnapshot, String> {
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        change(&mut mdoc).map_err(|e| e.to_string())?;
        // What the form shows and calculates follows the change at once.
        if form_scripts_allowed(document) {
            if let Err(e) = run_form_scripts(&mut mdoc, None) {
                tracing::warn!("{what}: form scripts: {e}");
            }
        }
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        tracing::info!("{what}: {:?}", t.elapsed());
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;
    commit_mutation(state, document, pre_bytes, new_bytes).await
}

/// Sets the order in which the calculated fields are calculated.
#[tauri::command]
async fn set_form_calc_order(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    names: Vec<String>,
) -> Result<DocSnapshot, String> {
    design_form(state, document, "set_form_calc_order", move |mdoc| mdoc.set_form_calc_order(&names)).await
}

/// A place on a page that looks like a form field, with a name from the
/// text next to it (empty when there is none).
#[derive(serde::Serialize)]
struct FieldSuggestion {
    kind: pdf_types::FormFieldKind,
    rect: pdf_types::RectPt,
    name: String,
}

/// Looks for boxes, lines and squares on `page` that could be form
/// fields (form designer). Changes nothing.
#[tauri::command]
async fn detect_form_fields(state: tauri::State<'_, AppState>, document: DocumentId, page: u32) -> Result<Vec<FieldSuggestion>, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        let t = std::time::Instant::now();
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        let found = mdoc.detect_form_fields(page).map_err(|e| e.to_string())?;
        // Without text the suggestions come without names.
        let texts: Vec<(String, pdf_types::RectPt)> =
            engine.page_text_layout(document, PageIndex(page)).unwrap_or_default().into_iter().map(|r| (r.text, r.rect_pt)).collect();
        let out: Vec<FieldSuggestion> = found
            .into_iter()
            .map(|f| FieldSuggestion { name: pdf_mutate::form_detect::name_from_label(&f, &texts), kind: f.kind, rect: f.rect })
            .collect();
        tracing::info!("detect_form_fields: page {page}, {} suggestions, {} texts in {:?}", out.len(), texts.len(), t.elapsed());
        Ok(out)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The script of the form's rules (form designer); empty without rules.
#[tauri::command]
async fn form_rules(state: tauri::State<'_, AppState>, document: DocumentId) -> Result<String, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        Ok(mdoc.form_rules())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Sets the script of the form's rules, and changes fields along with it
/// (a renamed field, a rule's target that starts hidden) in one undo step.
#[tauri::command]
async fn set_form_rules(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    script: String,
    edits: Vec<FormFieldEdit>,
) -> Result<DocSnapshot, String> {
    design_form(state, document, "set_form_rules", move |mdoc| {
        for e in &edits {
            mdoc.update_form_field(e.page, e.annot_index, e.rect.as_ref(), &e.design)?;
        }
        mdoc.set_form_rules(&script)
    })
    .await
}

/// A field to create: where and what.
#[derive(Debug, Clone, serde::Deserialize)]
struct NewFormField {
    page: u32,
    rect: pdf_types::RectPt,
    design: pdf_types::FieldDesign,
}

/// Creates several form fields in one undo step (paste, copy to pages).
#[tauri::command]
async fn add_form_fields(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    fields: Vec<NewFormField>,
) -> Result<DocSnapshot, String> {
    design_form(state, document, "add_form_fields", move |mdoc| {
        for f in &fields {
            mdoc.add_form_field(f.page, &f.rect, &f.design)?;
        }
        Ok(())
    })
    .await
}

/// Sets the tab order of the form fields of a page: the widgets in their
/// new order and the page's /Tabs ("R", "C", "S", or none for the order of
/// the annotations).
#[tauri::command]
async fn set_form_tab_order(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
    order: Vec<u32>,
    tabs: Option<String>,
) -> Result<DocSnapshot, String> {
    design_form(state, document, "set_form_tab_order", move |mdoc| mdoc.set_form_tab_order(page, &order, tabs.as_deref())).await
}

/// Creates a form field on `page` in `rect` (form designer, #74).
#[tauri::command]
async fn add_form_field(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    page: u32,
    rect: pdf_types::RectPt,
    design: pdf_types::FieldDesign,
) -> Result<DocSnapshot, String> {
    design_form(state, document, "add_form_field", move |mdoc| mdoc.add_form_field(page, &rect, &design)).await
}

/// Changes one or several form fields (properties, place) in one undo step.
#[tauri::command]
async fn update_form_fields(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    edits: Vec<FormFieldEdit>,
) -> Result<DocSnapshot, String> {
    if edits.is_empty() {
        return Err("update_form_fields: no fields".into());
    }
    design_form(state, document, "update_form_fields", move |mdoc| {
        for e in &edits {
            mdoc.update_form_field(e.page, e.annot_index, e.rect.as_ref(), &e.design)?;
        }
        Ok(())
    })
    .await
}

/// Removes one or several form fields in one undo step.
#[tauri::command]
async fn delete_form_fields(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    mut fields: Vec<FormFieldRef>,
) -> Result<DocSnapshot, String> {
    if fields.is_empty() {
        return Err("delete_form_fields: no fields".into());
    }
    // From the back: removing a widget moves the ones after it up.
    fields.sort_by_key(|f| std::cmp::Reverse((f.page, f.annot_index)));
    fields.dedup_by_key(|f| (f.page, f.annot_index));
    design_form(state, document, "delete_form_fields", move |mdoc| {
        for f in &fields {
            mdoc.delete_form_field(f.page, f.annot_index)?;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
async fn list_form_fields(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<Vec<FormFieldInfo>, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || styled_form_fields(engine.as_ref(), document))
        .await
        .map_err(|e| e.to_string())?
}

/// The document's form fields with the text styling of their appearances.
/// The engine knows the widgets and their values; font size, alignment and
/// rotation are read from the file itself, where the appearance streams
/// are, and joined by the widget's place in its page's /Annots.
fn styled_form_fields(
    engine: &dyn PdfEngine,
    document: DocumentId,
) -> Result<Vec<FormFieldInfo>, String> {
    let mut fields = engine.list_form_fields(document).map_err(|e| e.to_string())?;
    if fields.is_empty() {
        return Ok(fields);
    }
    let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
    // Fields without styling fall back to the editor's defaults.
    if let Ok(mdoc) = pdf_mutate::MutableDoc::from_bytes(&bytes) {
        let styles = mdoc.form_text_styles();
        let mut designs = mdoc.form_designs();
        let tabs = mdoc.form_page_tabs();
        // The field that carries the rules is not one of the user's.
        let has_rules = fields.iter().any(|f| f.id == pdf_mutate::form_design::RULES_FIELD);
        fields.retain(|f| f.id != pdf_mutate::form_design::RULES_FIELD);
        for f in &mut fields {
            f.has_rules = has_rules;
            f.page_tabs = tabs.get(&f.page).cloned();
            f.text_style = styles.get(&(f.page, f.annot_index)).cloned();
            f.design = designs.remove(&(f.page, f.annot_index));
        }
    }
    Ok(fields)
}

#[tauri::command]
async fn set_form_field(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    name: String,
    value: String,
) -> Result<Option<FormFieldInfo>, String> {
    let engine = state.engine.clone();
    let name_for_mutate = name.clone();
    let scripts = form_scripts_allowed(document);
    let (pre_bytes, new_bytes, styles) = tokio::task::spawn_blocking(move || {
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mut mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        // With scripts: validation may refuse the value, calculations and
        // formats follow it.
        if !(scripts && run_form_scripts(&mut mdoc, Some((&name_for_mutate, &value)))?) {
            mdoc.set_form_field(&name_for_mutate, &value).map_err(|e| e.to_string())?;
        }
        // The appearance just written, while the document is still parsed.
        let styles = mdoc.form_text_styles();
        let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
        Ok::<_, String>((bytes, out, styles))
    })
    .await
    .map_err(|e| e.to_string())??;
    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    // Return only the updated field: the UI patches its form state in place
    // and re-renders the page, which now draws the field's new appearance.
    let engine = state.engine.clone();
    let updated = tokio::task::spawn_blocking(move || {
        engine.list_form_fields(document).map_err(|e| e.to_string()).map(|fields| {
            fields.into_iter().find(|f| f.id == name).map(|mut f| {
                f.text_style = styles.get(&(f.page, f.annot_index)).cloned();
                f
            })
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(updated)
}

#[tauri::command]
async fn reset_form(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    // A button that resets part of the form: these fields only.
    names: Option<Vec<String>>,
) -> Result<DocSnapshot, String> {
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes) =
        tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
            let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
            let mut mdoc =
                pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
            mdoc.reset_form_fields(names.as_deref().unwrap_or(&[])).map_err(|e| e.to_string())?;
            if form_scripts_allowed(document) {
                if let Err(e) = run_form_scripts(&mut mdoc, None) {
                    tracing::warn!("reset_form: form scripts: {e}");
                }
            }
            let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
            Ok((bytes, out))
        })
        .await
        .map_err(|e| e.to_string())??;
    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

#[tauri::command]
async fn list_annotations(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<Vec<AnnotationInfo>, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || -> Result<Vec<AnnotationInfo>, String> {
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        Ok(mdoc.list_annotations())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn export_annotations_xfdf(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    path: String,
) -> Result<usize, String> {
    let engine = state.engine.clone();
    let xml = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let mdoc = pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
        mdoc.export_xfdf(None).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    let len = xml.len();
    tokio::fs::write(&path, &xml)
        .await
        .map_err(|e| format!("write {path}: {e}"))?;
    Ok(len)
}

#[tauri::command]
async fn import_annotations_xfdf(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    path: String,
) -> Result<DocSnapshot, String> {
    let xml = tokio::fs::read(&path)
        .await
        .map_err(|e| format!("read {path}: {e}"))?;
    let engine = state.engine.clone();
    let (pre_bytes, new_bytes, count) =
        tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>, usize), String> {
            let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
            let mut mdoc =
                pdf_mutate::MutableDoc::from_bytes(&bytes).map_err(|e| e.to_string())?;
            let n = mdoc.import_xfdf(&xml).map_err(|e| e.to_string())?;
            let out = mdoc.to_bytes().map_err(|e| e.to_string())?;
            Ok((bytes, out, n))
        })
        .await
        .map_err(|e| e.to_string())??;
    if count == 0 {
        return Err("xfdf: no importable annotations".into());
    }
    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

#[derive(Serialize)]
struct GhostscriptInfo {
    available: bool,
    path: Option<String>,
    version: Option<String>,
}

fn ghostscript_candidates() -> Vec<std::path::PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("GHOSTSCRIPT") {
        v.push(PathBuf::from(p));
    }
    #[cfg(target_os = "windows")]
    {
        v.push(PathBuf::from("gswin64c.exe"));
        v.push(PathBuf::from("gswin32c.exe"));
        v.push(PathBuf::from("gswin64c"));
        for base in [r"C:\Program Files\gs", r"C:\Program Files (x86)\gs"] {
            if let Ok(dir) = std::fs::read_dir(base) {
                for entry in dir.flatten() {
                    let p = entry.path().join("bin");
                    let exe64 = p.join("gswin64c.exe");
                    if exe64.exists() { v.push(exe64); }
                    let exe32 = p.join("gswin32c.exe");
                    if exe32.exists() { v.push(exe32); }
                }
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        v.push(PathBuf::from("gs"));
    }
    v
}

fn probe_ghostscript(path: &Path) -> Option<(String, String)> {
    use std::process::Command;
    let out = no_window(Command::new(path).arg("--version")).output().ok()?;
    if !out.status.success() { return None; }
    let ver = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if ver.is_empty() { return None; }
    Some((path.to_string_lossy().to_string(), ver))
}

pub(crate) fn find_ghostscript() -> Option<String> {
    for c in ghostscript_candidates() {
        if let Some((p, _)) = probe_ghostscript(&c) {
            return Some(p);
        }
    }
    None
}

pub(crate) fn probe_ghostscript_version(path: &Path) -> Option<String> {
    probe_ghostscript(path).map(|(_, v)| v)
}

/// `-sOutputFile=` argument for Ghostscript. GS treats `%` in the output
/// name as a page-number template (`%d`) and rejects any other `%` sequence,
/// so a literal `%` (e.g. "Invoice%202024.pdf", "100% done") must be `%%`.
pub(crate) fn gs_output_file_arg(path: &str) -> String {
    format!("-sOutputFile={}", path.replace('%', "%%"))
}

#[tauri::command]
async fn check_ghostscript() -> GhostscriptInfo {
    tokio::task::spawn_blocking(|| {
        for c in ghostscript_candidates() {
            if let Some((p, v)) = probe_ghostscript(&c) {
                return GhostscriptInfo { available: true, path: Some(p), version: Some(v) };
            }
        }
        GhostscriptInfo { available: false, path: None, version: None }
    })
    .await
    .unwrap_or(GhostscriptInfo { available: false, path: None, version: None })
}

#[derive(Deserialize)]
struct PdfaArgs {
    path: String,
    /// "1a" … "4f" (see `pdfa::LEVEL_IDS`).
    level: String,
    /// Document language for level a (e.g. "de-DE"), from the UI language.
    #[serde(default)]
    lang: Option<String>,
}

/// Whether to convert with the built-in converter: always, unless the
/// Ghostscript fallback was chosen and Ghostscript is installed.
async fn use_builtin_pdfa() -> bool {
    if pdfa::engine() == pdfa::PdfaEngine::Builtin {
        return true;
    }
    let available = check_ghostscript().await.available;
    pdfa::effective_engine(pdfa::engine(), available) == pdfa::PdfaEngine::Builtin
}

pub(crate) fn pdfa_flags_for(level: &str) -> Result<(&'static str, &'static str), String> {
    pdfa_flags(level)
}

/// Ghostscript's `-dPDFA` value for a level. Ghostscript only knows the b
/// levels of parts 1–3; everything else needs the built-in engine.
fn pdfa_flags(level: &str) -> Result<(&'static str, &'static str), String> {
    // (PDFA value, compat label)
    match level {
        "1b" | "1B" | "1" => Ok(("1", "PDF/A-1b")),
        "2b" | "2B" | "2" => Ok(("2", "PDF/A-2b")),
        "3b" | "3B" | "3" => Ok(("3", "PDF/A-3b")),
        other => Err(pdfa::ui_error("gs_level", other)),
    }
}

/// Plain bytes of an open document for conversion: protected documents
/// (opened with their password) are exported without security first.
fn plain_document_bytes(engine: &Arc<dyn PdfEngine>, document: DocumentId) -> Result<Vec<u8>, String> {
    if engine.is_protected(document).unwrap_or(false) {
        if let Ok(b) = engine.save_copy_bytes(document) {
            return Ok(b);
        }
    }
    engine.document_bytes(document).map_err(|e| e.to_string())
}

#[tauri::command]
async fn save_as_pdfa(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    args: PdfaArgs,
) -> Result<pdfa::PdfaSaved, String> {
    // As in `save_pdf_as`: the revision first, then the bytes.
    let revision = state.undo.lock().revision(document).revision;
    if use_builtin_pdfa().await {
        let engine = state.engine.clone();
        let bytes = tokio::task::spawn_blocking(move || plain_document_bytes(&engine, document))
            .await
            .map_err(|e| e.to_string())??;
        let (level, lang, path) = (args.level.clone(), args.lang.clone(), args.path.clone());
        return tokio::task::spawn_blocking(move || -> Result<pdfa::PdfaSaved, String> {
            let (out, mut saved) = pdfa::convert_builtin(&bytes, &level, lang)?;
            std::fs::write(&path, out).map_err(|e| pdfa::ui_error("write", format!("{path}: {e}")))?;
            saved.revision = revision;
            Ok(saved)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    let (pdfa_val, compat_label) = pdfa_flags(&args.level)?;
    let info = check_ghostscript().await;
    let gs_path = info.path.ok_or_else(|| {
        "Ghostscript not found. Install it from https://ghostscript.com/releases/gsdnld.html".to_string()
    })?;

    let engine = state.engine.clone();
    let bytes = tokio::task::spawn_blocking(move || {
        engine.document_bytes(document).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    let out_path = args.path.clone();
    tokio::task::spawn_blocking(move || -> Result<pdfa::PdfaSaved, String> {
        use std::io::Write;
        let t = std::time::Instant::now();
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let src = std::env::temp_dir().join(format!("rustpdf-gs-src-{ts}.pdf"));
        {
            let mut f = std::fs::File::create(&src)
                .map_err(|e| format!("temp create {}: {e}", src.display()))?;
            if let Err(e) = f.write_all(&bytes) {
                drop(f);
                let _ = std::fs::remove_file(&src);
                return Err(format!("temp write: {e}"));
            }
        }

        let mut cmd = std::process::Command::new(&gs_path);
        cmd.args([
            "-dBATCH",
            "-dNOPAUSE",
            "-dQUIET",
            "-sDEVICE=pdfwrite",
        ]);
        cmd.arg(format!("-dPDFA={pdfa_val}"));
        cmd.arg("-dPDFACompatibilityPolicy=1");
        cmd.arg("-sColorConversionStrategy=RGB");
        cmd.arg("-sProcessColorModel=DeviceRGB");
        cmd.arg(gs_output_file_arg(&out_path));
        cmd.arg(&src);

        let output = no_window(&mut cmd).output();
        let _ = std::fs::remove_file(&src);
        let output = output.map_err(|e| format!("gs spawn: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("gs failed: {}", stderr.trim()));
        }
        tracing::info!("save_as_pdfa level={compat_label} in {:?}", t.elapsed());
        Ok(pdfa::PdfaSaved { label: compat_label.to_string(), engine: pdfa::PdfaEngine::Ghostscript.id().into(), notes: Vec::new(), revision })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct ConvertResult {
    files: Vec<String>,
    failed: Vec<String>,
    /// One message per failed file (same order as `failed`).
    errors: Vec<String>,
}

#[tauri::command]
async fn convert_files_to_pdfa(
    paths: Vec<String>,
    out_dir: String,
    level: String,
    lang: Option<String>,
) -> Result<ConvertResult, String> {
    if paths.is_empty() {
        return Err("convert_files_to_pdfa: no input files".into());
    }
    if use_builtin_pdfa().await {
        let dir_str = out_dir.clone();
        return tokio::task::spawn_blocking(move || -> Result<ConvertResult, String> {
            let t = std::time::Instant::now();
            let dir = PathBuf::from(&dir_str);
            std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {dir_str}: {e}"))?;
            let mut res = ConvertResult { files: Vec::new(), failed: Vec::new(), errors: Vec::new() };
            for p in paths {
                let src = PathBuf::from(&p);
                let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("converted");
                let out = dir.join(format!("{stem}_pdfa-{level}.pdf"));
                let r = std::fs::read(&src)
                    .map_err(|e| pdfa::ui_error("read", format!("{p}: {e}")))
                    .and_then(|bytes| pdfa::convert_builtin(&bytes, &level, lang.clone()))
                    .and_then(|(bytes, _)| std::fs::write(&out, bytes).map_err(|e| pdfa::ui_error("write", e)));
                match r {
                    Ok(()) => res.files.push(out.to_string_lossy().to_string()),
                    Err(e) => {
                        tracing::warn!("convert_files_to_pdfa: {p}: {e}");
                        res.failed.push(p);
                        res.errors.push(e);
                    }
                }
            }
            tracing::info!(
                "convert_files_to_pdfa (builtin): {} ok / {} failed in {:?}",
                res.files.len(),
                res.failed.len(),
                t.elapsed()
            );
            Ok(res)
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    let (pdfa_val, compat_label) = pdfa_flags(&level)?;
    let info = check_ghostscript().await;
    let gs_path = info.path.ok_or_else(|| {
        "Ghostscript not found. Install it from https://ghostscript.com/releases/gsdnld.html"
            .to_string()
    })?;
    let dir_str = out_dir.clone();
    tokio::task::spawn_blocking(move || -> Result<ConvertResult, String> {
        let t = std::time::Instant::now();
        let dir = PathBuf::from(&dir_str);
        std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {dir_str}: {e}"))?;
        let mut written: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        for p in paths {
            let src = PathBuf::from(&p);
            let stem = src
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("converted");
            let out = dir.join(format!("{stem}_pdfa-{level}.pdf"));
            let mut cmd = std::process::Command::new(&gs_path);
            cmd.args([
                "-dBATCH",
                "-dNOPAUSE",
                "-dQUIET",
                "-sDEVICE=pdfwrite",
            ]);
            cmd.arg(format!("-dPDFA={pdfa_val}"));
            cmd.arg("-dPDFACompatibilityPolicy=1");
            cmd.arg("-sColorConversionStrategy=RGB");
            cmd.arg("-sProcessColorModel=DeviceRGB");
            cmd.arg(gs_output_file_arg(&out.to_string_lossy()));
            cmd.arg(&src);
            match no_window(&mut cmd).output() {
                Ok(o) if o.status.success() => {
                    written.push(out.to_string_lossy().to_string());
                }
                Ok(o) => {
                    let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    tracing::warn!("convert_files_to_pdfa: {} failed: {}", p, msg);
                    failed.push(p);
                    errors.push(msg);
                }
                Err(e) => {
                    tracing::warn!("convert_files_to_pdfa: spawn {p}: {e}");
                    failed.push(p);
                    errors.push(e.to_string());
                }
            }
        }
        tracing::info!(
            "convert_files_to_pdfa: {} ok / {} failed → {} ({}) in {:?}",
            written.len(),
            failed.len(),
            dir_str,
            compat_label,
            t.elapsed()
        );
        Ok(ConvertResult { files: written, failed, errors })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct UndoStatus {
    undo: usize,
    redo: usize,
    /// See `DocUndo::revision` / `RevisionInfo`.
    revision: u64,
    seq: u64,
}

#[tauri::command]
fn undo_status(state: tauri::State<'_, AppState>, document: DocumentId) -> UndoStatus {
    let g = state.undo.lock();
    let (u, r) = g.lengths(document);
    let rev = g.revision(document);
    UndoStatus { undo: u, redo: r, revision: rev.revision, seq: rev.seq }
}

async fn apply_swap(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    direction_redo: bool,
) -> Result<Option<DocSnapshot>, String> {
    let engine = state.engine.clone();
    let current = tokio::task::spawn_blocking(move || {
        engine.document_bytes(document).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    let target = {
        let mut g = state.undo.lock();
        if direction_redo {
            g.pop_redo(document, current)
        } else {
            g.pop_undo(document, current)
        }
    };
    let Some(target) = target else {
        return Ok(None);
    };

    state.cache.lock().remove_document(document);

    let engine = state.engine.clone();
    let reloaded = tokio::task::spawn_blocking(move || {
        engine
            .reload_bytes(document, target)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    if let Err(e) = reloaded {
        // The engine kept the bytes it had: so must the revision, or the
        // UI could show "saved" for bytes that were never written.
        state.undo.lock().rollback_pop(document, direction_redo);
        return Err(e);
    }

    snapshot_doc(state, document).await.map(Some)
}

#[tauri::command]
async fn undo_doc(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<Option<DocSnapshot>, String> {
    apply_swap(state, document, false).await
}

#[tauri::command]
async fn redo_doc(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<Option<DocSnapshot>, String> {
    apply_swap(state, document, true).await
}

#[tauri::command]
async fn list_printers() -> Result<Vec<print::PrinterEntry>, String> {
    tokio::task::spawn_blocking(print::list_printers).await.map_err(|e| e.to_string())?
}

/// What the printer can do and what it is set to.
#[tauri::command]
async fn printer_options(printer: String) -> Result<print::PrinterOptions, String> {
    tokio::task::spawn_blocking(move || print::printer_options(&printer)).await.map_err(|e| e.to_string())?
}

/// Show the printer driver's own settings dialog. `None` if cancelled.
#[tauri::command]
async fn printer_properties(
    window: tauri::WebviewWindow,
    printer: String,
    choices: print::Choices,
) -> Result<Option<print::PrinterOptions>, String> {
    #[cfg(windows)]
    let owner = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
    #[cfg(not(windows))]
    let owner = {
        let _ = window;
        0
    };
    tokio::task::spawn_blocking(move || print::printer_properties(&printer, choices, owner))
        .await
        .map_err(|e| e.to_string())?
}

/// Print the chosen pages. Returns `false` if the user cancelled in a dialog
/// of the printer.
#[tauri::command]
async fn print_document(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    job: print::PrintJob,
) -> Result<bool, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || print::print(&*engine, document, &job))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn document_metadata_cmd(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<DocMetadata, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        engine.document_metadata(document).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn document_permissions_cmd(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<DocPermissions, String> {
    // The resident engine copy of a protected document is plaintext
    // (decrypted on open), so pdfium would report "Unprotected" with all
    // permissions granted. Report the tracked protection settings instead —
    // they are what ends up in the saved file.
    if let Some(c) = state.doc_crypto.lock().get(&document) {
        let p = c.permissions;
        return Ok(DocPermissions {
            security_handler: "AES-256 (applied on save)".to_string(),
            can_print_high_quality: p.print,
            can_print_low_quality: p.print,
            can_modify_content: p.modify,
            can_extract_text_and_graphics: p.copy,
            can_annotate: p.annotate,
            can_fill_forms: p.annotate,
            can_assemble: p.modify,
        });
    }
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        engine.document_permissions(document).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Color the native Windows title bar to match the app theme (Windows 11+,
/// DWM caption attributes; silently ignored on older Windows).
#[cfg(windows)]
#[tauri::command]
fn set_titlebar_theme(window: tauri::WebviewWindow, dark: bool) -> Result<(), String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
    };
    let hwnd = HWND(window.hwnd().map_err(|e| e.to_string())?.0);
    // COLORREF is 0x00BBGGRR. Values mirror the CSS vars in template.ts:
    // dark --bg #2b2b2c / --text #e4e4e4, light --bg #ffffff / --text #2c2e33.
    let (caption, text): (u32, u32) = if dark {
        (0x002C2B2B, 0x00E4E4E4)
    } else {
        (0x00FFFFFF, 0x00332E2C)
    };
    let dark_flag: i32 = if dark { 1 } else { 0 };
    unsafe {
        // Dark-mode hint first so hover/inactive states follow suit; the
        // explicit caption color is what actually matches the ribbon.
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_flag as *const i32 as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        )
        .map_err(|e| format!("caption color: {e}"))?;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            &text as *const u32 as *const _,
            std::mem::size_of::<u32>() as u32,
        );
    }
    Ok(())
}

#[cfg(not(windows))]
#[tauri::command]
fn set_titlebar_theme(_window: tauri::WebviewWindow, _dark: bool) -> Result<(), String> {
    Ok(())
}

#[tauri::command]
fn open_external(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    let allowed = ["http://", "https://", "mailto:"];
    if !allowed.iter().any(|p| lower.starts_with(p)) {
        return Err(format!("scheme not allowed: {trimmed}"));
    }
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(trimmed, None::<&str>)
        .map_err(|e| e.to_string())
}

// ----------------- Saved signatures (Fill & Sign) -----------------

/// Reusable signatures (drawn or imported) live as PNG files under the app
/// config dir so they survive restarts and can be re-stamped onto any PDF.
fn signatures_dir(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("signatures");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn sanitize_signature_kind(kind: &str) -> String {
    kind.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect()
}

#[derive(serde::Serialize)]
struct SignatureEntry {
    kind: String,
    path: String,
}

#[tauri::command]
fn save_signature(app: tauri::AppHandle, kind: String, data: Vec<u8>) -> Result<String, String> {
    let safe = sanitize_signature_kind(&kind);
    if safe.is_empty() {
        return Err("invalid signature name".into());
    }
    let path = signatures_dir(&app)?.join(format!("{safe}.png"));
    std::fs::write(&path, &data).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command]
fn list_signatures(app: tauri::AppHandle) -> Result<Vec<SignatureEntry>, String> {
    let dir = signatures_dir(&app)?;
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("png") {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    out.push(SignatureEntry {
                        kind: stem.to_string(),
                        path: p.to_string_lossy().into_owned(),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.kind.cmp(&b.kind));
    Ok(out)
}

#[tauri::command]
fn import_signature(
    app: tauri::AppHandle,
    kind: String,
    src_path: String,
) -> Result<String, String> {
    let safe = sanitize_signature_kind(&kind);
    if safe.is_empty() {
        return Err("invalid signature name".into());
    }
    // Copy the raw bytes verbatim; the stamp decoder sniffs the format by
    // content, so a non-PNG source keeps working (and PNG keeps its alpha).
    let dest = signatures_dir(&app)?.join(format!("{safe}.png"));
    std::fs::copy(&src_path, &dest).map_err(|e| e.to_string())?;
    Ok(dest.to_string_lossy().into_owned())
}

#[tauri::command]
fn delete_signature(app: tauri::AppHandle, kind: String) -> Result<(), String> {
    let safe = sanitize_signature_kind(&kind);
    if safe.is_empty() {
        return Err("invalid signature name".into());
    }
    let path = signatures_dir(&app)?.join(format!("{safe}.png"));
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ----------------- Digital signatures (PAdES) -----------------

#[derive(Deserialize, Default)]
struct DigitalSignMeta {
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    contact: Option<String>,
    /// Optional RFC 3161 timestamp authority URL (PAdES-B-T).
    #[serde(default)]
    tsa_url: Option<String>,
}

fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Format a UTC PDF date string `D:YYYYMMDDHHmmSS+00'00'` from epoch seconds.
fn pdf_utc_date(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let sod = epoch.rem_euclid(86_400);
    let (h, mi, s) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("D:{year:04}{m:02}{d:02}{h:02}{mi:02}{s:02}+00'00'")
}

fn sign_options(meta: DigitalSignMeta, epoch: i64) -> pdf_sign::SignOptions {
    pdf_sign::SignOptions {
        reason: meta.reason,
        name: meta.name,
        location: meta.location,
        contact: meta.contact,
        pdf_date: pdf_utc_date(epoch),
        signing_time_epoch: epoch,
        ..Default::default()
    }
}

async fn apply_signed_bytes(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    pre_bytes: Vec<u8>,
    new_bytes: Vec<u8>,
) -> Result<DocSnapshot, String> {
    state.cache.lock().remove_document(document);
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reload_bytes(document, new_bytes).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())??;
    state.undo.lock().record(document, pre_bytes);
    snapshot_doc(state, document).await
}

#[tauri::command]
async fn sign_pdf_pkcs12(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    pfx_path: String,
    password: String,
    meta: DigitalSignMeta,
) -> Result<DocSnapshot, String> {
    if state.doc_crypto.lock().contains_key(&document) {
        return Err("PROTECTED_DOC".into());
    }
    let pfx = tokio::fs::read(&pfx_path)
        .await
        .map_err(|e| format!("read {pfx_path}: {e}"))?;
    let engine = state.engine.clone();
    let epoch = now_epoch();
    let (pre, new) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let signer = pdf_sign::load_pkcs12(&pfx, &password).map_err(|e| e.to_string())?;
        let tsa = meta.tsa_url.clone().filter(|u| !u.is_empty()).map(pdf_sign::TsaClient::new);
        let opt = sign_options(meta, epoch);
        let out = pdf_sign::sign_pdf(
            &bytes,
            &signer,
            &opt,
            tsa.as_ref().map(|t| t as &dyn pdf_sign::TimestampClient),
        )
        .map_err(|e| e.to_string())?;
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;
    apply_signed_bytes(state, document, pre, new).await
}

#[tauri::command]
async fn verify_signatures(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
) -> Result<Vec<pdf_sign::SignatureReport>, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || {
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        pdf_sign::verify(&bytes).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(windows)]
#[tauri::command]
fn list_windows_certificates() -> Result<Vec<pdf_sign::windows::WinCertEntry>, String> {
    pdf_sign::windows::list_certificates().map_err(|e| e.to_string())
}

#[cfg(not(windows))]
#[tauri::command]
fn list_windows_certificates() -> Result<Vec<serde_json::Value>, String> {
    Err("Windows certificate store is only available on Windows".into())
}

#[cfg(windows)]
#[tauri::command]
async fn sign_pdf_windows_cert(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    thumbprint: String,
    meta: DigitalSignMeta,
) -> Result<DocSnapshot, String> {
    if state.doc_crypto.lock().contains_key(&document) {
        return Err("PROTECTED_DOC".into());
    }
    let engine = state.engine.clone();
    let epoch = now_epoch();
    let (pre, new) = tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, Vec<u8>), String> {
        let bytes = engine.document_bytes(document).map_err(|e| e.to_string())?;
        let signer = pdf_sign::windows::WindowsSigner::from_thumbprint(&thumbprint)
            .map_err(|e| e.to_string())?;
        let tsa = meta.tsa_url.clone().filter(|u| !u.is_empty()).map(pdf_sign::TsaClient::new);
        let opt = sign_options(meta, epoch);
        let out = pdf_sign::sign_pdf(
            &bytes,
            &signer,
            &opt,
            tsa.as_ref().map(|t| t as &dyn pdf_sign::TimestampClient),
        )
        .map_err(|e| e.to_string())?;
        Ok((bytes, out))
    })
    .await
    .map_err(|e| e.to_string())??;
    apply_signed_bytes(state, document, pre, new).await
}

#[cfg(not(windows))]
#[tauri::command]
async fn sign_pdf_windows_cert(
    _state: tauri::State<'_, AppState>,
    _document: DocumentId,
    _thumbprint: String,
    _meta: DigitalSignMeta,
) -> Result<DocSnapshot, String> {
    Err("Windows certificate store is only available on Windows".into())
}

#[tauri::command]
async fn search_document(
    state: tauri::State<'_, AppState>,
    document: DocumentId,
    term: String,
    case_sensitive: bool,
) -> Result<Vec<SearchHit>, String> {
    let engine = state.engine.clone();
    let query = SearchQuery {
        term,
        case_sensitive,
        whole_word: false,
    };
    tokio::task::spawn_blocking(move || {
        engine.search(document, &query).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// `full_chroma`: colour at full resolution (4:4:4) instead of half.
fn encode_jpeg(width: u32, height: u32, rgba: &[u8], quality: u8, full_chroma: bool) -> Result<Vec<u8>, String> {
    // mozjpeg (libjpeg-turbo SIMD). PDFium writes opaque RGBA — feed JCS_EXT_RGBA
    // directly so the encoder drops alpha without an explicit compositing pass.
    let t_jpg = std::time::Instant::now();
    let mut comp = mozjpeg::Compress::new(mozjpeg::ColorSpace::JCS_EXT_RGBA);
    // JCP_FASTEST profile: baseline (no progressive), no trellis, no scan
    // optimization, no Huffman 2nd pass. ~2-3× faster than default at a
    // small filesize cost.
    comp.set_fastest_defaults();
    comp.set_optimize_coding(false);
    comp.set_size(width as usize, height as usize);
    comp.set_quality(quality as f32);
    if full_chroma {
        comp.set_chroma_sampling_pixel_sizes((1, 1), (1, 1));
    }
    let mut started = comp.start_compress(Vec::with_capacity(rgba.len() / 10))
        .map_err(|e| e.to_string())?;
    started.write_scanlines(rgba).map_err(|e| e.to_string())?;
    let out = started.finish().map_err(|e| e.to_string())?;
    tracing::info!(
        "encode_jpeg {}x{} q={} jpeg={:?} out={}KB",
        width, height, quality, t_jpg.elapsed(), out.len() / 1024
    );
    Ok(out)
}

/// Render-cache budget applied when the user has not chosen one.
const DEFAULT_CACHE_MB: u64 = 256;

#[derive(Serialize, Deserialize, Default)]
struct PersistedSettings {
    recent_files: VecDeque<RecentFile>,
    /// `"off"` or a level from `pdfa::LEVEL_IDS`. Defaults to `"off"` (plain PDF).
    #[serde(default)]
    default_pdfa_level: Option<String>,
    /// `"builtin"` (default) or `"ghostscript"` (previous converter).
    #[serde(default)]
    pdfa_engine: Option<String>,
    /// What converts the PostScript of the virtual printer to PDF:
    /// `"builtin"` (default) or `"ghostscript"`, see vprinter.rs.
    #[serde(default)]
    vprinter_converter: Option<String>,
    /// "Keep images lossless": the built-in converter leaves photographs as
    /// they are instead of storing them as JPEG. Off by default.
    #[serde(default)]
    pdfa_images_lossless: bool,
    /// Tesseract language code(s) for OCR, e.g. `"deu"` or `"deu+eng"`.
    #[serde(default)]
    ocr_language: Option<String>,
    /// Render-cache memory budget in megabytes. `None` → `DEFAULT_CACHE_MB`.
    #[serde(default)]
    cache_mb: Option<u64>,
    /// Keep the app running in the system tray when the window is closed, so
    /// the print-to-PDF spool watcher stays active in the background.
    #[serde(default)]
    run_in_background: bool,
    /// Look for a newer release on GitHub at startup (update.rs). `None` = on.
    #[serde(default)]
    update_check: Option<bool>,
    /// Unix time of the last startup check (at most one a day).
    #[serde(default)]
    update_last_check: Option<u64>,
    /// Version whose update hint the user closed; not shown again at startup.
    #[serde(default)]
    update_dismissed: Option<String>,
}

fn load_settings(path: &Path) -> PersistedSettings {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_settings(path: &Path, s: &PersistedSettings) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_vec_pretty(s)?;
    std::fs::write(path, data)
}

fn pdfa_pref_from_settings(s: &PersistedSettings) -> Option<String> {
    match s.default_pdfa_level.as_deref() {
        Some(v) if v != "off" && !v.is_empty() => Some(v.to_string()),
        _ => None,
    }
}

#[tauri::command]
fn get_default_pdfa(state: tauri::State<'_, AppState>) -> String {
    let guard = state.settings_path.lock();
    if let Some(path) = guard.as_ref() {
        let s = load_settings(path);
        return s.default_pdfa_level.unwrap_or_else(|| "off".to_string());
    }
    "off".to_string()
}

#[tauri::command]
fn set_default_pdfa(state: tauri::State<'_, AppState>, level: String) -> Result<(), String> {
    if !pdfa::LEVEL_IDS.contains(&level.as_str()) {
        return Err(format!("invalid pdfa level: {level}"));
    }
    let guard = state.settings_path.lock();
    let Some(cfg) = guard.as_ref() else {
        return Err("settings path unavailable".into());
    };
    let mut s = load_settings(cfg);
    s.default_pdfa_level = Some(level.clone());
    save_settings(cfg, &s).map_err(|e| e.to_string())?;
    vprinter::set_pdfa_default(pdfa_pref_from_settings(&s));
    Ok(())
}

fn vprinter_converter_from_settings(s: &PersistedSettings) -> vprinter::Converter {
    s.vprinter_converter.as_deref().and_then(vprinter::Converter::parse).unwrap_or(vprinter::DEFAULT_CONVERTER)
}

#[tauri::command]
fn get_vprinter_converter() -> String {
    vprinter::converter().id().to_string()
}

/// Choose what converts print jobs to PDF. Takes effect with the next job.
#[tauri::command]
fn set_vprinter_converter(state: tauri::State<'_, AppState>, converter: String) -> Result<(), String> {
    let c = vprinter::Converter::parse(&converter).ok_or_else(|| format!("invalid converter: {converter}"))?;
    let guard = state.settings_path.lock();
    let Some(cfg) = guard.as_ref() else {
        return Err("settings path unavailable".into());
    };
    let mut s = load_settings(cfg);
    s.vprinter_converter = Some(c.id().to_string());
    save_settings(cfg, &s).map_err(|e| e.to_string())?;
    vprinter::set_converter(c);
    Ok(())
}

fn pdfa_engine_from_settings(s: &PersistedSettings) -> pdfa::PdfaEngine {
    s.pdfa_engine.as_deref().and_then(pdfa::PdfaEngine::parse).unwrap_or(pdfa::PdfaEngine::Builtin)
}

#[tauri::command]
fn get_pdfa_engine() -> String {
    pdfa::engine().id().to_string()
}

#[tauri::command]
fn set_pdfa_engine(state: tauri::State<'_, AppState>, engine: String) -> Result<(), String> {
    let e = pdfa::PdfaEngine::parse(&engine).ok_or_else(|| format!("invalid pdfa engine: {engine}"))?;
    let guard = state.settings_path.lock();
    let Some(cfg) = guard.as_ref() else {
        return Err("settings path unavailable".into());
    };
    let mut s = load_settings(cfg);
    s.pdfa_engine = Some(e.id().to_string());
    save_settings(cfg, &s).map_err(|e| e.to_string())?;
    pdfa::set_engine(e);
    Ok(())
}

#[tauri::command]
fn get_pdfa_images_lossless() -> bool {
    pdfa::images_lossless()
}

#[tauri::command]
fn set_pdfa_images_lossless(state: tauri::State<'_, AppState>, lossless: bool) -> Result<(), String> {
    let guard = state.settings_path.lock();
    let Some(cfg) = guard.as_ref() else {
        return Err("settings path unavailable".into());
    };
    let mut s = load_settings(cfg);
    s.pdfa_images_lossless = lossless;
    save_settings(cfg, &s).map_err(|e| e.to_string())?;
    pdfa::set_images_lossless(lossless);
    Ok(())
}

/// Current render-cache budget in megabytes (the value actually in effect,
/// after clamping to the minimum).
#[tauri::command]
fn get_cache_mb(state: tauri::State<'_, AppState>) -> u64 {
    state.cache.lock().budget_mb()
}

/// Resize the render-cache budget, persist it, and evict down to it now.
#[tauri::command]
fn set_cache_mb(state: tauri::State<'_, AppState>, mb: u64) -> Result<u64, String> {
    let applied = {
        let mut cache = state.cache.lock();
        cache.set_budget_mb(mb);
        cache.budget_mb()
    };
    let guard = state.settings_path.lock();
    if let Some(cfg) = guard.as_ref() {
        let mut s = load_settings(cfg);
        s.cache_mb = Some(applied);
        save_settings(cfg, &s).map_err(|e| e.to_string())?;
    }
    Ok(applied)
}

/// Whether the app stays in the tray (spool watcher alive) on window close.
#[tauri::command]
fn get_run_in_background(state: tauri::State<'_, AppState>) -> bool {
    let guard = state.settings_path.lock();
    guard.as_ref().map(|p| load_settings(p).run_in_background).unwrap_or(false)
}

#[tauri::command]
fn set_run_in_background(state: tauri::State<'_, AppState>, enabled: bool) -> Result<(), String> {
    let guard = state.settings_path.lock();
    let Some(cfg) = guard.as_ref() else {
        return Err("settings path unavailable".into());
    };
    let mut s = load_settings(cfg);
    s.run_in_background = enabled;
    save_settings(cfg, &s).map_err(|e| e.to_string())
}

/// Reveal and focus the main window (from the tray menu).
fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// PDF path the app was launched with (file association / "open with" /
/// drag onto the exe). Consumed once by the frontend on startup.
#[tauri::command]
fn take_startup_file() -> Option<String> {
    let arg = std::env::args().nth(1)?;
    let p = std::path::PathBuf::from(&arg);
    if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) && p.exists() {
        Some(arg)
    } else {
        None
    }
}

#[tauri::command]
fn recent_files(state: tauri::State<'_, AppState>) -> Vec<RecentFile> {
    let guard = state.settings_path.lock();
    let Some(path) = guard.as_ref() else {
        return Vec::new();
    };
    load_settings(path).recent_files.into_iter().collect()
}

#[tauri::command]
fn push_recent(state: tauri::State<'_, AppState>, path: String) -> Result<(), String> {
    let guard = state.settings_path.lock();
    let Some(cfg) = guard.as_ref() else {
        return Err("settings path unavailable".into());
    };
    let mut s = load_settings(cfg);
    let pb = PathBuf::from(&path);
    s.recent_files.retain(|e| e.path != pb);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    s.recent_files.push_front(RecentFile {
        path: pb,
        opened_at_unix: now,
    });
    while s.recent_files.len() > 20 {
        s.recent_files.pop_back();
    }
    save_settings(cfg, &s).map_err(|e| e.to_string())
}

/// One-time migration from the pre-rebrand identifier (com.rustpdf.app):
/// copy settings.json and the saved signatures into the new config dir so
/// recents, preferences and signatures survive the rename to Docura PDF.
fn migrate_legacy_config(new_settings: &Path) {
    if new_settings.exists() {
        return;
    }
    let Some(new_dir) = new_settings.parent() else { return };
    let Some(base) = new_dir.parent() else { return };
    let old_dir = base.join("com.rustpdf.app");
    let old_settings = old_dir.join("settings.json");
    if !old_settings.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(new_dir);
    let _ = std::fs::copy(&old_settings, new_settings);
    let old_sigs = old_dir.join("signatures");
    if old_sigs.is_dir() {
        let new_sigs = new_dir.join("signatures");
        let _ = std::fs::create_dir_all(&new_sigs);
        if let Ok(rd) = std::fs::read_dir(&old_sigs) {
            for e in rd.flatten() {
                let _ = std::fs::copy(e.path(), new_sigs.join(e.file_name()));
            }
        }
    }
    tracing::info!("migrated legacy rustpdf config from {}", old_dir.display());
}

pub fn run() {
    // Default to INFO so open_pdf / render timings show. Override via RUST_LOG.
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,desktop_tauri_lib=info,pdf_pdfium=info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init()
        .ok();

    let engine: Arc<dyn PdfEngine> = match PdfiumEngine::new() {
        Ok(e) => Arc::new(e),
        Err(e) => {
            tracing::error!("pdfium unavailable at startup: {e}");
            Arc::new(NullEngine)
        }
    };

    let cache = RenderCache::with_budget_mb(DEFAULT_CACHE_MB);

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None::<Vec<&str>>,
        ))
        .on_window_event(|window, event| {
            // Close-to-tray: when "run in background" is on, hide the main
            // window instead of quitting so the spool watcher keeps running.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    let run_bg = {
                        let state = window.app_handle().state::<AppState>();
                        let guard = state.settings_path.lock();
                        guard.as_ref().map(|p| load_settings(p).run_in_background).unwrap_or(false)
                    };
                    if run_bg {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .setup(|app| {
            let settings_path = app
                .path()
                .app_config_dir()
                .ok()
                .map(|d| d.join("settings.json"));
            let state: tauri::State<'_, AppState> = app.state();
            if let Some(path) = settings_path.as_ref() {
                migrate_legacy_config(path);
                let s = load_settings(path);
                vprinter::set_pdfa_default(pdfa_pref_from_settings(&s));
                vprinter::set_converter(vprinter_converter_from_settings(&s));
                pdfa::set_engine(pdfa_engine_from_settings(&s));
                pdfa::set_images_lossless(s.pdfa_images_lossless);
                // Apply the persisted render-cache budget over the default.
                state
                    .cache
                    .lock()
                    .set_budget_mb(s.cache_mb.unwrap_or(DEFAULT_CACHE_MB));
            }
            *state.settings_path.lock() = settings_path;
            // Every change of a document's revision (edit, undo, redo) goes
            // to the UI, whichever command made it: the saved/unsaved
            // indicator must not depend on each caller remembering to ask.
            let handle = app.handle().clone();
            state.undo.lock().listener = Some(Box::new(move |info| {
                let _ = handle.emit("doc-revision", info);
            }));
            // Bound the on-disk thumbnail cache (best-effort, off the UI path).
            if let Ok(dir) = thumb_cache_dir(app.handle()) {
                std::thread::spawn(move || prune_thumb_cache(&dir, THUMB_CACHE_MAX_BYTES));
            }

            // System tray: keeps the app (and the print spool watcher)
            // reachable when the window is closed to the background.
            let show_i = tauri::menu::MenuItem::with_id(app, "tray_show", "Docura PDF", true, None::<&str>)?;
            let quit_i = tauri::menu::MenuItem::with_id(app, "tray_quit", "Quit", true, None::<&str>)?;
            let menu = tauri::menu::Menu::with_items(app, &[&show_i, &quit_i])?;
            let mut tray = tauri::tray::TrayIconBuilder::with_id("main-tray")
                .tooltip("Docura PDF")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "tray_show" => show_main(app),
                    "tray_quit" => app.exit(0),
                    _ => {}
                });
            if let Some(icon) = app.default_window_icon().cloned() {
                tray = tray.icon(icon);
            }
            tray.build(app)?;

            vprinter::start_spool_watcher(app.handle().clone());
            Ok(())
        })
        .manage(AppState {
            engine,
            cache: Mutex::new(cache),
            settings_path: Mutex::new(None),
            undo: Mutex::new(UndoStacks::default()),
            doc_crypto: Mutex::new(HashMap::new()),
        })
        .invoke_handler(tauri::generate_handler![
            open_pdf,
            open_pdf_path,
            close_pdf,
            render_page,
            render_region,
            render_thumbnail,
            page_text_layout_cmd,
            search_document,
            page_links_cmd,
            open_external,
            list_attachments_cmd,
            save_attachment_cmd,
            document_metadata_cmd,
            document_permissions_cmd,
            list_printers,
            printer_options,
            printer_properties,
            print_document,
            save_pdf_as,
            get_pdf_security,
            set_pdf_protection,
            remove_pdf_protection,
            redact_regions,
            sanitize_metadata_cmd,
            find_hidden_content,
            find_pattern_regions,
            export_pages_as_images,
            export_text_file,
            export_html_file,
            export_docx_file,
            export_xlsx_file,
            images_to_pdf_and_open,
            office_to_pdf_and_open,
            set_titlebar_theme,
            delete_page,
            delete_pages,
            rotate_pages,
            reorder_pages,
            extract_pages,
            save_region,
            insert_pdf_files,
            merge_files_and_open,
            split_pdf,
            add_watermark,
            add_header_footer,
            add_image_watermark,
            add_annotation,
            delete_annotation,
            add_shape,
            add_freetext,
            update_freetext,
            page_text_blocks_cmd,
            list_fonts,
            font_data,
            replace_page_text,
            add_ink,
            add_stamp,
            add_text_note,
            save_signature,
            list_signatures,
            import_signature,
            delete_signature,
            sign_pdf_pkcs12,
            verify_signatures,
            list_windows_certificates,
            sign_pdf_windows_cert,
            list_form_fields,
            add_form_field,
            update_form_fields,
            delete_form_fields,
            add_form_fields,
            set_form_tab_order,
            set_form_calc_order,
            form_rules,
            set_form_rules,
            run_form_action,
            detect_form_fields,
            set_form_scripts_allowed,
            set_form_field,
            reset_form,
            list_annotations,
            threed::list_3d,
            threed::load_3d_scene,
            threed::export_3d_model,
            threed::insert_3d_model,
            threed::read_3d_file,
            export_annotations_xfdf,
            import_annotations_xfdf,
            check_ghostscript,
            save_as_pdfa,
            convert_files_to_pdfa,
            ocr::check_tesseract,
            ocr::download_ocr_language,
            ocr::ocr_document,
            ocr::ocr_files_batch,
            ocr::detect_needs_ocr,
            ocr::get_ocr_language,
            ocr::set_ocr_language,
            vprinter::virtual_printer_status,
            vprinter::install_virtual_printer,
            vprinter::uninstall_virtual_printer,
            vprinter::open_print_output_folder,
            undo_doc,
            redo_doc,
            undo_status,
            take_startup_file,
            recent_files,
            push_recent,
            get_default_pdfa,
            get_pdfa_engine,
            set_pdfa_engine,
            get_vprinter_converter,
            set_vprinter_converter,
            get_pdfa_images_lossless,
            set_pdfa_images_lossless,
            set_default_pdfa,
            get_cache_mb,
            set_cache_mb,
            get_run_in_background,
            set_run_in_background,
            update::check_for_update,
            update::get_update_settings,
            update::set_update_check,
            update::dismiss_update
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

struct NullEngine;

impl PdfEngine for NullEngine {
    fn open_bytes_with_password(
        &self,
        _: Vec<u8>,
        _: Option<String>,
    ) -> pdf_core::CoreResult<DocumentId> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn close(&self, _: DocumentId) -> pdf_core::CoreResult<()> {
        Ok(())
    }
    fn page_count(&self, _: DocumentId) -> pdf_core::CoreResult<u32> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn page_size(&self, _: DocumentId, _: PageIndex) -> pdf_core::CoreResult<PageSize> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn render(&self, _: pdf_core::RenderRequest) -> pdf_core::CoreResult<pdf_core::RenderedPage> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn extract_text(&self, _: DocumentId, _: PageIndex) -> pdf_core::CoreResult<String> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn page_text_layout(&self, _: DocumentId, _: PageIndex) -> pdf_core::CoreResult<Vec<TextRun>> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn outline(&self, _: DocumentId) -> pdf_core::CoreResult<Vec<OutlineNode>> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn search(&self, _: DocumentId, _: &SearchQuery) -> pdf_core::CoreResult<Vec<SearchHit>> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn page_links(&self, _: DocumentId, _: PageIndex) -> pdf_core::CoreResult<Vec<PageLink>> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn list_attachments(&self, _: DocumentId) -> pdf_core::CoreResult<Vec<AttachmentInfo>> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn read_attachment(&self, _: DocumentId, _: u32) -> pdf_core::CoreResult<Vec<u8>> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn document_metadata(&self, _: DocumentId) -> pdf_core::CoreResult<DocMetadata> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn document_permissions(&self, _: DocumentId) -> pdf_core::CoreResult<DocPermissions> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn document_bytes(&self, _: DocumentId) -> pdf_core::CoreResult<Vec<u8>> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn reload_bytes(&self, _: DocumentId, _: Vec<u8>) -> pdf_core::CoreResult<()> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
    fn list_form_fields(
        &self,
        _: DocumentId,
    ) -> pdf_core::CoreResult<Vec<pdf_types::FormFieldInfo>> {
        Err(pdf_core::CoreError::Engine("pdfium not loaded".into()))
    }
}

#[cfg(test)]
mod undo_revision_tests {
    use super::*;
    use std::sync::{Arc, Mutex as StdMutex};

    /// Stable ids for the test documents 1 and 2.
    fn doc(n: usize) -> DocumentId {
        static IDS: std::sync::OnceLock<[DocumentId; 2]> = std::sync::OnceLock::new();
        IDS.get_or_init(|| [DocumentId::new(), DocumentId::new()])[n - 1]
    }

    #[test]
    fn opened_document_is_revision_zero() {
        let u = UndoStacks::default();
        assert_eq!(u.revision(doc(1)), RevisionInfo { document: doc(1), revision: 0, seq: 0 });
    }

    #[test]
    fn edits_get_fresh_revisions_and_undo_redo_restore_them() {
        let mut u = UndoStacks::default();
        let d = doc(1);
        u.record(d, b"v0".to_vec());
        let r1 = u.revision(d).revision;
        u.record(d, b"v1".to_vec());
        let r2 = u.revision(d).revision;
        assert!(r1 != 0 && r2 != 0 && r1 != r2);
        // Undo twice: back to the opened state, revision 0 again.
        assert_eq!(u.pop_undo(d, b"v2".to_vec()), Some(b"v1".to_vec()));
        assert_eq!(u.revision(d).revision, r1);
        assert_eq!(u.pop_undo(d, b"v1".to_vec()), Some(b"v0".to_vec()));
        assert_eq!(u.revision(d).revision, 0);
        assert_eq!(u.pop_undo(d, b"v0".to_vec()), None);
        // Redo brings back exactly the revisions the states had.
        assert_eq!(u.pop_redo(d, b"v0".to_vec()), Some(b"v1".to_vec()));
        assert_eq!(u.revision(d).revision, r1);
        assert_eq!(u.pop_redo(d, b"v1".to_vec()), Some(b"v2".to_vec()));
        assert_eq!(u.revision(d).revision, r2);
    }

    #[test]
    fn a_new_edit_after_undo_never_reuses_a_revision() {
        let mut u = UndoStacks::default();
        let d = doc(1);
        u.record(d, b"v0".to_vec());
        let r1 = u.revision(d).revision;
        u.pop_undo(d, b"v1".to_vec());
        // A different edit from the same starting point: not r1, although
        // the history has the same length as after the first edit.
        u.record(d, b"v0".to_vec());
        let r1b = u.revision(d).revision;
        assert_ne!(r1b, r1);
        assert_ne!(r1b, 0);
        assert_eq!(u.lengths(d), (1, 0));
    }

    #[test]
    fn revisions_survive_the_undo_cap() {
        let mut u = UndoStacks::default();
        let d = doc(1);
        for i in 0..(UNDO_CAP + 5) {
            u.record(d, vec![i as u8]);
        }
        assert_eq!(u.lengths(d).0, UNDO_CAP);
        // Undo all the way: the oldest kept state is not the opened one,
        // so the revision never becomes 0 (a document saved at open time
        // must not look saved).
        let mut cur = vec![255u8];
        while let Some(prev) = u.pop_undo(d, cur.clone()) {
            cur = prev;
            assert_ne!(u.revision(d).revision, 0);
        }
    }

    #[test]
    fn failed_reload_rolls_the_revision_back() {
        let mut u = UndoStacks::default();
        let d = doc(1);
        u.record(d, b"v0".to_vec());
        let r1 = u.revision(d).revision;
        u.pop_undo(d, b"v1".to_vec());
        assert_eq!(u.revision(d).revision, 0);
        u.rollback_pop(d, false);
        assert_eq!(u.revision(d).revision, r1);
        assert_eq!(u.lengths(d), (0, 0));
        // Same for redo.
        u.record(d, b"v1".to_vec());
        let r2 = u.revision(d).revision;
        u.pop_undo(d, b"v2".to_vec());
        let r_back = u.revision(d).revision;
        u.pop_redo(d, b"v1".to_vec());
        assert_eq!(u.revision(d).revision, r2);
        u.rollback_pop(d, true);
        assert_eq!(u.revision(d).revision, r_back);
    }

    /// Issue #90: the page view gets text as PNG (exact), photographs as
    /// JPEG; thumbnails are always JPEG; the variants do not share a cache
    /// entry.
    #[test]
    fn page_bitmaps_for_the_screen_are_exact_where_it_matters() {
        let (w, h) = (64u32, 48u32);
        // Text: white with a few dark pixels.
        let mut text = vec![255u8; (w * h * 4) as usize];
        for i in (0..text.len()).step_by(4 * 7) {
            text[i..i + 3].copy_from_slice(&[0, 0, 0]);
        }
        // A photograph: no two neighbours alike.
        let mut seed = 1u32;
        let mut photo = vec![255u8; (w * h * 4) as usize];
        for p in photo.as_chunks_mut::<4>().0 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            p[..3].copy_from_slice(&seed.to_be_bytes()[..3]);
        }
        assert!(mostly_flat(w, h, &text) && !mostly_flat(w, h, &photo));
        // Nothing to look at: not flat (and never out of bounds).
        assert!(!mostly_flat(1, 5, &[0; 20]) && !mostly_flat(4, 0, &[]) && !mostly_flat(8, 8, &[0; 16]));

        let decode = |url: &str, mime: &str| {
            let b64 = url.strip_prefix(&format!("data:{mime};base64,")).unwrap_or_else(|| panic!("{}", &url[..30]));
            base64::engine::general_purpose::STANDARD.decode(b64).unwrap()
        };
        for lcd in [false, true] {
            let url = encode_data_url(w, h, &text, RenderFor::Screen { lcd }).unwrap();
            let png = image::load_from_memory(&decode(&url, "image/png")).unwrap().to_rgb8();
            assert_eq!((png.width(), png.height()), (w, h));
            // Every pixel as rendered.
            assert!(png.as_raw().as_chunks::<3>().0.iter().zip(text.as_chunks::<4>().0).all(|(a, b)| a == &b[..3]));
            let url = encode_data_url(w, h, &photo, RenderFor::Screen { lcd }).unwrap();
            assert!(decode(&url, "image/jpeg").starts_with(&[0xFF, 0xD8]));
        }
        for bitmap in [&text, &photo] {
            let url = encode_data_url(w, h, bitmap, RenderFor::Thumbnail).unwrap();
            assert!(data_url_jpeg(&url).is_some_and(|j| j.starts_with(&[0xFF, 0xD8])));
        }
        // Colour at full resolution keeps a one-pixel colour stripe apart
        // from its neighbours; at half resolution it bleeds into them.
        let mut stripes = vec![255u8; (w * h * 4) as usize];
        for (i, p) in stripes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if i % 2 == 0 {
                p[..3].copy_from_slice(&[255, 0, 0]);
            }
        }
        let error = |full: bool| {
            let jpeg = encode_jpeg(w, h, &stripes, 88, full).unwrap();
            let back = image::load_from_memory(&jpeg).unwrap().to_rgb8();
            back.as_raw().as_chunks::<3>().0.iter().zip(stripes.as_chunks::<4>().0).map(|(a, b)| (0..3).map(|k| a[k].abs_diff(b[k]) as u64).sum::<u64>()).sum::<u64>()
        };
        assert!(error(true) * 3 < error(false), "{} {}", error(true), error(false));

        let targets = [RenderFor::Thumbnail, RenderFor::Screen { lcd: false }, RenderFor::Screen { lcd: true }];
        let keys: Vec<CacheKey> = targets.iter().map(|t| make_cache_key(doc(1), 0, 1.0, 0, *t)).collect();
        assert!(keys[0] != keys[1] && keys[1] != keys[2] && keys[0] != keys[2]);
        assert_eq!(keys[1], make_cache_key(doc(1), 0, 1.0, 4, RenderFor::Screen { lcd: false }));
        // (Whatever the system says: asking must not fail.)
        let _ = lcd_text_enabled();
    }

    #[test]
    fn listener_sees_every_change_in_order_per_document() {
        let seen: Arc<StdMutex<Vec<RevisionInfo>>> = Arc::default();
        let sink = seen.clone();
        let mut u = UndoStacks { listener: Some(Box::new(move |info| sink.lock().unwrap().push(info))), ..Default::default() };
        let (a, b) = (doc(1), doc(2));
        u.record(a, b"a0".to_vec());
        u.record(b, b"b0".to_vec());
        u.pop_undo(a, b"a1".to_vec());
        u.pop_undo(a, b"a0".to_vec()); // nothing to undo: no event
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].document, a);
        assert_eq!(seen[1].document, b);
        assert_eq!(seen[2], RevisionInfo { document: a, revision: 0, seq: 3 });
        assert!(seen.windows(2).all(|w| w[0].seq < w[1].seq));
        // Documents have their own revisions.
        assert_eq!(u.revision(a).revision, 0);
        assert_ne!(u.revision(b).revision, 0);
        assert_eq!(u.revision(a).seq, 3);
        assert_eq!(u.revision(b).seq, 2);
    }

    #[test]
    fn closing_forgets_the_document() {
        let mut u = UndoStacks::default();
        let d = doc(1);
        u.record(d, b"v0".to_vec());
        u.clear_doc(d);
        assert_eq!(u.revision(d).revision, 0);
        assert_eq!(u.lengths(d), (0, 0));
    }
}

#[cfg(test)]
mod pattern_tests {
    use super::*;

    fn cb(ch: char, x0: f32, y0: f32, x1: f32, y1: f32) -> pdf_types::CharBox {
        pdf_types::CharBox {
            ch,
            rect_pt: RectPt { x0, y0, x1, y1 },
        }
    }

    #[test]
    fn match_rects_merge_per_line() {
        // "ab" on line 1, "cd" on line 2 — expect two padded boxes.
        let chars = vec![
            cb('a', 10.0, 100.0, 16.0, 112.0),
            cb('b', 16.0, 100.0, 22.0, 112.0),
            cb('c', 10.0, 120.0, 16.0, 132.0),
            cb('d', 16.0, 120.0, 22.0, 132.0),
        ];
        let rects = match_line_rects(&chars);
        assert_eq!(rects.len(), 2);
        assert!((rects[0].x0 - 9.0).abs() < 0.01);
        assert!((rects[0].x1 - 23.0).abs() < 0.01);
        assert!((rects[1].y0 - 119.0).abs() < 0.01);
    }

    #[test]
    fn atomic_write_replaces_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("docura-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("out file.pdf");
        std::fs::write(&dest, b"old contents that are longer").unwrap();
        write_file_atomic(&dest, b"new").unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".docura-tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp file left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gs_output_file_escapes_percent() {
        assert_eq!(
            gs_output_file_arg(r"C:\Docs\100% Invoice%202024.pdf"),
            r"-sOutputFile=C:\Docs\100%% Invoice%%202024.pdf"
        );
        assert_eq!(gs_output_file_arg(r"C:\a b\x.pdf"), r"-sOutputFile=C:\a b\x.pdf");
    }

    #[test]
    fn empty_char_boxes_are_skipped() {
        let chars = vec![
            cb('a', 10.0, 100.0, 16.0, 112.0),
            cb(' ', 16.0, 100.0, 16.0, 100.0), // degenerate box
            cb('b', 18.0, 100.0, 24.0, 112.0),
        ];
        let rects = match_line_rects(&chars);
        assert_eq!(rects.len(), 1);
        assert!((rects[0].x1 - 25.0).abs() < 0.01);
    }
}
