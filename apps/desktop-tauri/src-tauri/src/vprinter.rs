use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

pub const PRINTER_NAME: &str = "Docura PDF";

/// Driver of the PostScript route.
pub const PS_DRIVER: &str = "Microsoft PS Class Driver";
/// Driver of the PDF route, part of Windows 10 and 11.
pub const PDF_DRIVER: &str = "Microsoft Print To PDF";

/// How a print job becomes a PDF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The fallback, for those who have Ghostscript installed: "Microsoft
    /// PS Class Driver" writes PostScript, Ghostscript converts it (the
    /// only way up to version 1.4).
    PostScript,
    /// The standard: "Microsoft Print To PDF" writes the finished PDF to
    /// our port; the app only post-processes it. No Ghostscript.
    Pdf,
}

impl Route {
    pub fn parse(s: &str) -> Option<Route> {
        match s {
            "postscript" => Some(Route::PostScript),
            "pdf" => Some(Route::Pdf),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Route::PostScript => "postscript",
            Route::Pdf => "pdf",
        }
    }

    pub fn driver(self) -> &'static str {
        match self {
            Route::PostScript => PS_DRIVER,
            Route::Pdf => PDF_DRIVER,
        }
    }

    /// Route of a printer with this driver.
    pub fn of_driver(driver: &str) -> Option<Route> {
        [Route::PostScript, Route::Pdf].into_iter().find(|r| r.driver() == driver)
    }

    /// File the printer port writes to.
    pub fn port_path(self) -> PathBuf {
        match self {
            Route::PostScript => port_path(),
            Route::Pdf => pdf_port_path(),
        }
    }

    /// `-Mode` of nsis/printer-setup.ps1.
    pub fn setup_mode(self) -> &'static str {
        match self {
            Route::PostScript => "PostScript",
            Route::Pdf => "Pdf",
        }
    }
}

static ROUTE: Mutex<Route> = Mutex::new(Route::Pdf);

/// Route the printer is installed with (or switched to) from now on. Jobs
/// of both routes are processed whatever is set here.
pub fn set_route(route: Route) {
    *ROUTE.lock().unwrap() = route;
}

pub fn route() -> Route {
    *ROUTE.lock().unwrap()
}

static PDFA_LEVEL: Mutex<Option<String>> = Mutex::new(None);

/// Set the default PDF/A level applied to virtual-printer output.
/// `level` is one of `pdfa::LEVEL_IDS` (except "off"). `None` disables PDF/A.
pub fn set_pdfa_default(level: Option<String>) {
    *PDFA_LEVEL.lock().unwrap() = level;
}

pub fn pdfa_default() -> Option<String> {
    PDFA_LEVEL.lock().unwrap().clone()
}

pub fn spool_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(pd) = std::env::var("ProgramData") {
            return PathBuf::from(pd).join("DocuraPDF").join("spool");
        }
    }
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("DocuraPDF")
        .join("spool")
}

pub fn output_dir() -> PathBuf {
    dirs::document_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Docura PDF")
}

pub fn port_path() -> PathBuf {
    spool_dir().join("docura-spool.ps")
}

/// Port of the PDF route.
pub fn pdf_port_path() -> PathBuf {
    spool_dir().join(PDF_PORT_FILE)
}

const PDF_PORT_FILE: &str = "docura-spool.pdf";

#[derive(Serialize)]
pub struct VirtualPrinterInfo {
    pub installed: bool,
    pub printer_name: String,
    pub port_path: String,
    pub output_dir: String,
    pub ghostscript_available: bool,
    pub ghostscript_version: Option<String>,
    pub supported: bool,
    /// Route chosen in the settings (`Route::id`).
    pub route: String,
    /// Route of the installed printer, by its driver. `None`: not
    /// installed, or a driver that is neither of ours.
    pub installed_route: Option<String>,
    /// The driver of the PDF route is registered with the spooler.
    pub pdf_driver_available: bool,
}

#[derive(Clone, Serialize)]
struct PrintJobReady {
    path: String,
}

#[derive(Clone, Serialize)]
struct PrintJobFailed {
    message: String,
}

pub fn start_spool_watcher(app: AppHandle) {
    let _ = std::fs::create_dir_all(spool_dir());
    let _ = std::fs::create_dir_all(output_dir());

    let app_scan = app.clone();
    std::thread::spawn(move || scan_and_process(&app_scan));

    std::thread::spawn(move || watcher_loop(app));
}

fn watcher_loop(app: AppHandle) {
    use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

    let (tx, rx) = std::sync::mpsc::channel::<notify::Result<Event>>();
    let mut watcher = match RecommendedWatcher::new(tx, notify::Config::default()) {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!("vprinter: watcher init failed: {e}");
            return;
        }
    };
    if let Err(e) = watcher.watch(&spool_dir(), RecursiveMode::NonRecursive) {
        tracing::warn!("vprinter: watch {} failed: {e}", spool_dir().display());
        return;
    }

    // PostScript jobs: scan once the directory has been quiet for 750 ms.
    // PDF jobs: take the port file the moment the spooler lets go of it
    // (see `claim_pdf`), so the next job in the queue cannot overwrite it.
    let mut pending = false;
    let mut last_event = std::time::Instant::now();
    let mut pdf_waiting = false;
    loop {
        let wait = if pdf_waiting { PDF_CLAIM_INTERVAL } else { Duration::from_millis(750) };
        match rx.recv_timeout(wait) {
            Ok(Ok(ev)) => {
                if matches!(ev.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any) {
                    if ev.paths.iter().any(|p| is_pdf_port(p)) {
                        pdf_waiting = true;
                    } else if ev.paths.iter().any(|p| is_postscript_job(p)) {
                        pending = true;
                        last_event = std::time::Instant::now();
                    }
                }
            }
            Ok(Err(_)) => {}
            // Also look without an event: one that got lost must not leave
            // a job lying until the next one arrives.
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => pdf_waiting = true,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if pdf_waiting {
            pdf_waiting = take_pdf_job(&app);
        }
        if pending && last_event.elapsed() >= Duration::from_millis(750) {
            pending = false;
            scan_and_process(&app);
        }
    }
}

fn is_pdf_port(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()) == Some(PDF_PORT_FILE)
}

/// A file the PostScript scan looks at (see `scan_and_process`).
fn is_postscript_job(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("ps"))
}

/// How often the PDF port file is tried while the spooler writes it. The
/// spooler starts the next queued job roughly 100 ms after the last one.
const PDF_CLAIM_INTERVAL: Duration = Duration::from_millis(20);

/// Try to take the PDF route's port file and hand it to a worker thread.
/// Returns whether to try again shortly: the spooler is still writing, or
/// a job was taken and the next one of the queue may follow.
fn take_pdf_job(app: &AppHandle) -> bool {
    match claim_pdf(&pdf_port_path(), &spool_dir()) {
        Claim::Nothing => false,
        Claim::Busy => true,
        Claim::Taken(work) => {
            let app = app.clone();
            // Off the watcher thread, which has to be back for the next job.
            std::thread::spawn(move || process_pdf(&app, &work));
            true
        }
    }
}

/// Outcome of trying to take a port file.
#[derive(Debug, PartialEq, Eq)]
enum Claim {
    /// No port file there.
    Nothing,
    /// The spooler still has it open.
    Busy,
    /// Moved to this path; it is ours now.
    Taken(PathBuf),
}

fn job_stamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Move the port file `port` to a job file of its own in `spool`.
///
/// The spooler keeps the port file open without sharing it for deletion
/// while it writes a job, so renaming fails until the job is complete and
/// succeeds right after: no guessing from the file size. The spooler
/// creates the file anew for the next job.
fn claim_pdf(port: &Path, spool: &Path) -> Claim {
    if !port.exists() {
        return Claim::Nothing;
    }
    let work = spool.join(format!("job-{}.pdf.work", job_stamp()));
    match std::fs::rename(port, &work) {
        Ok(()) => Claim::Taken(work),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Claim::Nothing,
        Err(_) => Claim::Busy,
    }
}

/// A complete PDF file: header at the start, end-of-file marker at the end.
fn is_complete_pdf(bytes: &[u8]) -> bool {
    let tail = &bytes[bytes.len().saturating_sub(1024)..];
    bytes.starts_with(b"%PDF-") && tail.windows(5).any(|w| w == b"%%EOF")
}

/// What Windows applications put in front of the document name when they
/// name a print job.
const JOB_NAME_PREFIXES: [&str; 5] = ["Microsoft Word - ", "Microsoft Excel - ", "Microsoft PowerPoint - ", "Microsoft Outlook - ", "Microsoft Visio - "];

/// Job names that say nothing about the document.
const EMPTY_JOB_NAMES: [&str; 5] = ["Print Document", "Document", "Dokument", "Untitled", "Unbenannt"];

/// Document title from the name of a print job (the driver stores the job
/// name as the title). `None`: the name says nothing.
fn title_from_job_name(job: &str) -> Option<String> {
    let mut name = job.trim();
    for prefix in JOB_NAME_PREFIXES {
        // Trimming above took the blank of a prefix with nothing behind it.
        if let Some(rest) = name.strip_prefix(prefix).or_else(|| name.strip_prefix(prefix.trim_end()).filter(|r| r.is_empty())) {
            name = rest.trim();
            break;
        }
    }
    (!name.is_empty() && !EMPTY_JOB_NAMES.contains(&name)).then(|| name.to_string())
}

/// Longest file name (without ".pdf") made from a job name, in characters.
const MAX_STEM_CHARS: usize = 120;

/// Extensions of the documents people print: "Rechnung.docx" becomes
/// "Rechnung.pdf", not "Rechnung.docx.pdf".
const DOCUMENT_EXTENSIONS: [&str; 32] = [
    "doc", "docx", "docm", "dot", "dotx", "rtf", "odt", "txt", "xls", "xlsx", "xlsm", "csv", "ods", "ppt", "pptx", "odp", "pdf", "htm", "html", "mht", "msg", "eml",
    "xml", "vsd", "vsdx", "dwg", "dxf", "png", "jpg", "jpeg", "tif", "tiff",
];

/// Names Windows keeps for devices; no file may be called that.
fn is_reserved_name(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let numbered = |prefix: &str| base.strip_prefix(prefix).is_some_and(|n| n.len() == 1 && n != "0" && n.chars().all(|c| c.is_ascii_digit()));
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
}

/// File name (without extension) for a document with this title: what
/// Windows does not allow in file names is replaced, a document extension
/// dropped. `None` when nothing usable is left.
fn file_stem_from_title(title: &str) -> Option<String> {
    let clean: String = title.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let mut stem = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((front, ext)) = stem.rsplit_once('.') {
        if DOCUMENT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) && !front.trim().is_empty() {
            stem = front.to_string();
        }
    }
    let mut stem: String = stem.chars().take(MAX_STEM_CHARS).collect();
    // Windows drops dots and blanks at the end of a name.
    while stem.ends_with(['.', ' ']) {
        stem.pop();
    }
    if stem.chars().all(|c| matches!(c, '_' | '.' | ' ' | '-')) {
        return None;
    }
    if is_reserved_name(&stem) {
        stem.insert(0, '_');
    }
    Some(stem)
}

/// Local date and time: year, month, day, hour, minute, second.
type DateTime = (u32, u32, u32, u32, u32, u32);

#[cfg(windows)]
fn local_now() -> DateTime {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (t.wYear as u32, t.wMonth as u32, t.wDay as u32, t.wHour as u32, t.wMinute as u32, t.wSecond as u32)
}

#[cfg(not(windows))]
fn local_now() -> DateTime {
    // UTC: the printer only exists on Windows.
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, rem) = (secs / 86400, secs % 86400);
    let z = days as i64 + 719468;
    let (era, doe) = (z.div_euclid(146097), z.rem_euclid(146097));
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y as u32, m as u32, d as u32, (rem / 3600) as u32, (rem % 3600 / 60) as u32, (rem % 60) as u32)
}

/// File name for a job whose name says nothing (and for the PostScript
/// route, where the job name does not reach us).
fn fallback_stem((y, mo, d, h, mi, s): DateTime) -> String {
    format!("Docura PDF {y:04}-{mo:02}-{d:02} {h:02}.{mi:02}.{s:02}")
}

/// File name (without extension) for a job with this title.
fn output_stem(title: Option<&str>, now: DateTime) -> String {
    title.and_then(file_stem_from_title).unwrap_or_else(|| fallback_stem(now))
}

/// Create "`stem`.pdf" in `dir`, or "`stem` (2).pdf", "`stem` (3).pdf" …
/// when that exists. The empty file reserves the name against other jobs.
fn create_output(dir: &Path, stem: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    for n in 1..=9999u32 {
        let name = if n == 1 { format!("{stem}.pdf") } else { format!("{stem} ({n}).pdf") };
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("too many files named '{stem}'")))
}

/// `Producer` and `Creator` of PDFs from the PDF route.
const PRODUCER: &str = "Docura PDF";
const CREATOR: &str = "Docura PDF (virtual printer)";

/// A print job after post-processing.
#[derive(Debug)]
struct PdfJob {
    bytes: Vec<u8>,
    title: Option<String>,
    /// PDF/A was asked for but the conversion failed; `bytes` is the
    /// plain PDF.
    pdfa_error: Option<String>,
}

/// Turn the driver's output into the file the user gets: fonts reduced to
/// what the pages show, document information set, title from the job
/// name, and PDF/A when `level` asks for it (`convert` is the built-in
/// converter). Fails only when `raw` is no complete PDF.
fn postprocess_pdf(raw: &[u8], level: Option<&str>, convert: impl Fn(&[u8], &str) -> Result<Vec<u8>, String>) -> Result<PdfJob, String> {
    if !is_complete_pdf(raw) {
        return Err(format!("the printer driver delivered an incomplete PDF ({} bytes)", raw.len()));
    }
    let info = pdf_pdfa::ReduceOptions { producer: Some(PRODUCER.into()), creator: Some(CREATOR.into()), title: None, retitle: Some(title_from_job_name) };
    let reduced = pdf_pdfa::reduce(raw, &info).map_err(|e| e.to_string())?;
    // A job name that says nothing stays in the file but is no title.
    let title = reduced.title.as_deref().and_then(title_from_job_name);
    let mut job = PdfJob { bytes: reduced.bytes, title, pdfa_error: None };
    if let Some(level) = level {
        match convert(&job.bytes, level) {
            Ok(bytes) => job.bytes = bytes,
            // The plain PDF is still delivered.
            Err(e) => job.pdfa_error = Some(e),
        }
    }
    Ok(job)
}

/// Post-process the claimed job file `work` and write the result into
/// `out_dir`, named after the job (see `output_stem`). Returns the job and
/// the file written. On failure the job file stays in the spool directory
/// under a `failed-` name; an empty error means there was no job at all.
fn finish_pdf_job(work: &Path, out_dir: &Path, level: Option<&str>, convert: impl Fn(&[u8], &str) -> Result<Vec<u8>, String>, now: DateTime) -> Result<(PdfJob, PathBuf), String> {
    let keep_failed = |why: String| {
        let name = work.file_name().and_then(|n| n.to_str()).unwrap_or("job.pdf.work");
        let dead = work.with_file_name(format!("failed-{}", name.trim_end_matches(".work")));
        let _ = std::fs::rename(work, dead);
        why
    };
    let raw = std::fs::read(work).map_err(|e| keep_failed(e.to_string()))?;
    if raw.is_empty() {
        // A cancelled job leaves an empty port file: nothing to report.
        let _ = std::fs::remove_file(work);
        return Err(String::new());
    }
    let job = postprocess_pdf(&raw, level, convert).map_err(keep_failed)?;
    let out_pdf = create_output(out_dir, &output_stem(job.title.as_deref(), now)).map_err(|e| keep_failed(format!("{}: {e}", out_dir.display())))?;
    if let Err(e) = std::fs::write(&out_pdf, &job.bytes) {
        let _ = std::fs::remove_file(&out_pdf);
        return Err(keep_failed(format!("{}: {e}", out_pdf.display())));
    }
    let _ = std::fs::remove_file(work);
    Ok((job, out_pdf))
}

/// Worker for one claimed job of the PDF route.
fn process_pdf(app: &AppHandle, work: &Path) {
    // One job at a time: claiming must not wait for a job in work, but the
    // jobs themselves have no reason to compete (and the PDF/A converter's
    // fallback renderer is not made for it).
    static ONE_JOB: Mutex<()> = Mutex::new(());
    let _guard = ONE_JOB.lock().unwrap_or_else(|e| e.into_inner());
    let level = pdfa_default();
    let t = std::time::Instant::now();
    let convert = |bytes: &[u8], level: &str| crate::pdfa::convert_builtin(bytes, level, None).map(|(b, _)| b);
    match finish_pdf_job(work, &output_dir(), level.as_deref(), convert, local_now()) {
        Ok((job, out_pdf)) => {
            if let Some(e) = &job.pdfa_error {
                tracing::warn!("vprinter: PDF/A conversion failed: {e}");
            }
            tracing::info!("vprinter: pdf job {:?} → {} in {:?}", job.title, out_pdf.display(), t.elapsed());
            let _ = app.emit("print-job-ready", PrintJobReady { path: out_pdf.to_string_lossy().to_string() });
        }
        Err(e) if e.is_empty() => {}
        Err(e) => {
            let msg = format!("Print job could not be processed: {e}");
            tracing::warn!("{msg}");
            let _ = app.emit("print-job-failed", PrintJobFailed { message: msg });
        }
    }
}

fn scan_and_process(app: &AppHandle) {
    // A job of the PDF route printed while the app was not running.
    take_pdf_job(app);
    let spool = spool_dir();
    let Ok(entries) = std::fs::read_dir(&spool) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "ps" {
            continue;
        }
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !name.starts_with("docura-spool") && !name.starts_with("rustpdf-spool") && !name.starts_with("job-") {
            continue;
        }
        if !is_stable(&p) {
            continue;
        }
        process_one(app, &p);
    }
}

fn process_one(app: &AppHandle, ps: &Path) {
    let stamp = job_stamp();
    let work = spool_dir().join(format!("job-{stamp}.ps.work"));
    if std::fs::rename(ps, &work).is_err() {
        return;
    }
    let gs = match crate::find_ghostscript() {
        Some(g) => g,
        None => {
            let _ = std::fs::rename(&work, spool_dir().join(format!("failed-nogs-{stamp}.ps")));
            let _ = app.emit("print-job-failed", PrintJobFailed { message: NO_GHOSTSCRIPT.to_string() });
            return;
        }
    };
    // The job name does not get through PostScript ("%%Title: MSxpsPS"):
    // the file is named after the time.
    let out_pdf = match create_output(&output_dir(), &fallback_stem(local_now())) {
        Ok(p) => p,
        Err(e) => {
            let _ = std::fs::rename(&work, spool_dir().join(format!("failed-{stamp}.ps")));
            let _ = app.emit("print-job-failed", PrintJobFailed { message: format!("Print job could not be saved: {e}") });
            return;
        }
    };

    // PostScript → PDF needs Ghostscript; PDF/A happens there only with the
    // Ghostscript engine, otherwise the built-in converter runs afterwards.
    let builtin = crate::pdfa::engine() == crate::pdfa::PdfaEngine::Builtin;
    let gs_pdfa = pdfa_default().filter(|_| !builtin).and_then(|level| crate::pdfa_flags_for(&level).ok()).map(|(val, _)| val);
    match ghostscript_to_pdf(&gs, &work, &out_pdf, gs_pdfa) {
        Ok(()) => {
            let _ = std::fs::remove_file(&work);
            if let (true, Some(level)) = (builtin, pdfa_default()) {
                let converted = std::fs::read(&out_pdf)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| crate::pdfa::convert_builtin(&bytes, &level, None))
                    .and_then(|(bytes, _)| std::fs::write(&out_pdf, bytes).map_err(|e| e.to_string()));
                if let Err(e) = converted {
                    // The plain PDF is still delivered.
                    tracing::warn!("vprinter: PDF/A-{level} conversion failed: {e}");
                }
            }
            tracing::info!("vprinter: job → {}", out_pdf.display());
            let _ = app.emit(
                "print-job-ready",
                PrintJobReady {
                    path: out_pdf.to_string_lossy().to_string(),
                },
            );
        }
        Err(why) => {
            // The name was only reserved.
            let _ = std::fs::remove_file(&out_pdf);
            let dead = spool_dir().join(format!("failed-{stamp}.ps"));
            let _ = std::fs::rename(&work, &dead);
            let msg = format!("Ghostscript conversion failed: {why}");
            tracing::warn!("{msg}");
            let _ = app.emit("print-job-failed", PrintJobFailed { message: msg });
        }
    }
}

/// The fallback route's conversion: Ghostscript (`gs`) turns the PostScript
/// job `ps` into `out_pdf`. `pdfa` is Ghostscript's `-dPDFA` value when it
/// shall write PDF/A itself (the Ghostscript converter is chosen).
fn ghostscript_to_pdf(gs: &str, ps: &Path, out_pdf: &Path, pdfa: Option<&str>) -> Result<(), String> {
    let mut cmd = std::process::Command::new(gs);
    cmd.args(["-dBATCH", "-dNOPAUSE", "-dQUIET", "-sDEVICE=pdfwrite"]);
    if let Some(val) = pdfa {
        cmd.arg(format!("-dPDFA={val}"));
        cmd.arg("-dPDFACompatibilityPolicy=1");
        cmd.arg("-sColorConversionStrategy=RGB");
        cmd.arg("-sProcessColorModel=DeviceRGB");
    }
    cmd.arg(crate::gs_output_file_arg(&out_pdf.to_string_lossy()));
    cmd.arg(ps);
    match crate::no_window(&mut cmd).status() {
        Ok(s) if s.success() => Ok(()),
        other => Err(format!("{other:?}")),
    }
}

/// A PostScript job arrived, but there is no Ghostscript to convert it.
const NO_GHOSTSCRIPT: &str = "The printer uses the fallback route (PostScript), which needs Ghostscript, and Ghostscript is not installed. Switch the printer to \"Microsoft Print To PDF\" under Settings > Virtual printer, or install Ghostscript.";

fn is_stable(p: &Path) -> bool {
    let s1 = std::fs::metadata(p).ok().map(|m| m.len()).unwrap_or(0);
    std::thread::sleep(Duration::from_millis(400));
    let s2 = std::fs::metadata(p).ok().map(|m| m.len()).unwrap_or(0);
    s1 > 0 && s1 == s2
}

#[tauri::command]
pub async fn virtual_printer_status() -> VirtualPrinterInfo {
    let supported = cfg!(target_os = "windows");
    let state = if supported { printer_state().await.unwrap_or_default() } else { PrinterState::default() };
    let installed = state.installed;
    let installed_route = state.driver.as_deref().and_then(Route::of_driver);
    // Probing spawns several processes; keep it off the async workers.
    let (gs_ok, gs_ver) = tokio::task::spawn_blocking(|| match crate::find_ghostscript() {
        Some(p) => {
            let ver = crate::probe_ghostscript_version(Path::new(&p));
            (true, ver)
        }
        None => (false, None),
    })
    .await
    .unwrap_or((false, None));
    VirtualPrinterInfo {
        installed,
        printer_name: PRINTER_NAME.to_string(),
        port_path: installed_route.unwrap_or(route()).port_path().to_string_lossy().to_string(),
        output_dir: output_dir().to_string_lossy().to_string(),
        ghostscript_available: gs_ok,
        ghostscript_version: gs_ver,
        supported,
        route: route().id().to_string(),
        installed_route: installed_route.map(|r| r.id().to_string()),
        pdf_driver_available: state.pdf_driver,
    }
}

#[tauri::command]
pub async fn install_virtual_printer() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        install_with_setup_script(route()).await
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("Virtual printer is only available on Windows".to_string())
    }
}

#[tauri::command]
pub async fn uninstall_virtual_printer() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let quoted = |p: PathBuf| p.to_string_lossy().replace('\'', "''");
        let script = format!(
            "Remove-Printer -Name '{name}' -ErrorAction SilentlyContinue; \
             Remove-PrinterPort -Name '{port}' -ErrorAction SilentlyContinue; \
             Remove-PrinterPort -Name '{pdf_port}' -ErrorAction SilentlyContinue",
            port = quoted(port_path()),
            pdf_port = quoted(pdf_port_path()),
            name = PRINTER_NAME,
        );
        run_powershell_elevated(&script).await
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("Virtual printer is only available on Windows".to_string())
    }
}

#[tauri::command]
pub async fn open_print_output_folder(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = output_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    app.opener()
        .open_path(dir.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// What the spooler knows about our printer and the PDF route's driver.
#[derive(Debug, Default, PartialEq, Eq)]
struct PrinterState {
    installed: bool,
    /// Driver of the installed printer.
    driver: Option<String>,
    /// "Microsoft Print To PDF" is registered.
    pdf_driver: bool,
}

/// PowerShell that prints `installed|driver|pdf driver` for `printer`.
fn printer_state_script(printer: &str) -> String {
    format!(
        "$p = Get-Printer -Name '{printer}' -ErrorAction SilentlyContinue; \
         $d = Get-PrinterDriver -Name '{PDF_DRIVER}' -ErrorAction SilentlyContinue; \
         '{{0}}|{{1}}|{{2}}' -f [bool]$p, $p.DriverName, [bool]$d",
        printer = printer.replace('\'', "''"),
    )
}

fn parse_printer_state(out: &str) -> PrinterState {
    let mut parts = out.trim().split('|');
    let installed = parts.next() == Some("True");
    let driver = parts.next().map(str::trim).filter(|d| installed && !d.is_empty()).map(str::to_string);
    let pdf_driver = parts.next() == Some("True");
    PrinterState { installed, driver, pdf_driver }
}

#[cfg(target_os = "windows")]
async fn printer_state() -> Result<PrinterState, String> {
    let out = run_powershell_capture(&printer_state_script(PRINTER_NAME)).await?;
    Ok(parse_printer_state(&out))
}

#[cfg(not(target_os = "windows"))]
async fn printer_state() -> Result<PrinterState, String> {
    Ok(PrinterState::default())
}

/// nsis/printer-setup.ps1 as the installer put it next to the program. In
/// the program directory only administrators can change it, which matters
/// because it runs elevated.
fn setup_script_path() -> Option<PathBuf> {
    let installed = std::env::current_exe().ok()?.parent()?.join("printer-setup.ps1");
    if installed.is_file() {
        return Some(installed);
    }
    // A development build runs from the source tree.
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("nsis").join("printer-setup.ps1");
    (cfg!(debug_assertions) && source.is_file()).then_some(source)
}

/// Arguments for powershell.exe to run the setup script `script`.
fn setup_script_args(script: &Path, action: &str, route: Route) -> Vec<String> {
    let mut args: Vec<String> = ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"].iter().map(|s| s.to_string()).collect();
    args.push(script.to_string_lossy().to_string());
    args.extend(["-Action", action, "-Mode", route.setup_mode()].iter().map(|s| s.to_string()));
    args
}

/// PowerShell that runs powershell.exe elevated with `args` and fails
/// with its exit code. Start-Process joins the arguments with spaces, so
/// each one is quoted for the command line.
fn elevated_launcher(args: &[String]) -> String {
    let list: Vec<String> = args.iter().map(|a| format!("'\"{}\"'", a.replace('\'', "''"))).collect();
    format!(
        "$p = Start-Process powershell -Verb RunAs -Wait -WindowStyle Hidden -PassThru -ArgumentList {}; \
         if ($p.ExitCode -ne 0) {{ Write-Error (\"exit=\" + $p.ExitCode); exit 1 }}",
        list.join(",")
    )
}

/// Install the printer for `route`, or switch an installed one to it, with
/// the setup script (elevated). For the PDF route the script turns on the
/// Windows feature "Microsoft Print to PDF" if it is off.
#[cfg(target_os = "windows")]
async fn install_with_setup_script(route: Route) -> Result<(), String> {
    let script = setup_script_path().ok_or("printer-setup.ps1 is missing in the program directory; run the Docura PDF installer again")?;
    std::fs::create_dir_all(output_dir()).map_err(|e| e.to_string())?;
    let launcher = elevated_launcher(&setup_script_args(&script, "Install", route));
    let failed = run_powershell_capture(&launcher).await.err();
    let state = printer_state().await.unwrap_or_default();
    if state.installed && state.driver.as_deref() == Some(route.driver()) {
        return Ok(());
    }
    Err(setup_error(route, &state, failed.as_deref()))
}

/// Why the setup script did not leave the printer on `route`.
fn setup_error(route: Route, state: &PrinterState, launcher_error: Option<&str>) -> String {
    let log = spool_dir().with_file_name("printer-setup.log");
    if route == Route::Pdf && !state.pdf_driver {
        return format!(
            "The Windows feature 'Microsoft Print to PDF' could not be turned on (a restart of Windows may be pending), so the driver '{}' is missing. Restart Windows or turn the feature on under 'Turn Windows features on or off', then try again. Details: {}",
            route.driver(),
            log.display()
        );
    }
    match launcher_error {
        // Start-Process fails without output when the UAC prompt is declined.
        Some(e) if !e.contains("exit=") => "The administrator prompt was declined or could not be shown.".to_string(),
        _ => format!("Printer setup failed. Details: {}", log.display()),
    }
}

#[cfg(target_os = "windows")]
async fn run_powershell_capture(script: &str) -> Result<String, String> {
    let script = script.to_string();
    tokio::task::spawn_blocking(move || {
        let enc = encode_ps(&script);
        let out = crate::no_window(std::process::Command::new("powershell.exe").args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &enc,
        ]))
        .output()
        .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(target_os = "windows")]
async fn run_powershell_elevated(script: &str) -> Result<(), String> {
    let inner_enc = encode_ps(script);
    // Launcher PS that elevates a hidden powershell to run the encoded script
    let launcher = format!(
        "$p = Start-Process powershell -Verb RunAs -Wait -WindowStyle Hidden -PassThru -ArgumentList '-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-EncodedCommand','{inner_enc}'; \
         if ($p.ExitCode -ne 0) {{ Write-Error (\"exit=\" + $p.ExitCode); exit 1 }}"
    );
    tokio::task::spawn_blocking(move || {
        let enc = encode_ps(&launcher);
        let out = crate::no_window(std::process::Command::new("powershell.exe").args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &enc,
        ]))
        .output()
        .map_err(|e| e.to_string())?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(if err.trim().is_empty() {
                "Elevation cancelled or failed".to_string()
            } else {
                err.to_string()
            });
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(target_os = "windows")]
fn encode_ps(cmd: &str) -> String {
    use base64::Engine;
    let utf16: Vec<u16> = cmd.encode_utf16().collect();
    let mut bytes = Vec::with_capacity(utf16.len() * 2);
    for u in utf16 {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The installer registers the printer through nsis/printer-setup.ps1.
    /// Its names and paths must match this module, or the app reports the
    /// printer as missing and never sees its jobs: the installer step still
    /// used the pre-rename names ("rustpdf") until #5.
    #[test]
    fn installer_printer_setup_matches_app() {
        let script = include_str!("../nsis/printer-setup.ps1");
        let hooks = include_str!("../nsis/hooks.nsi");
        assert!(script.contains(&format!("[string] $PrinterName = '{PRINTER_NAME}'")));
        assert!(hooks.contains(&format!("!define DOCURA_PRINTER_NAME \"{PRINTER_NAME}\"")));
        assert!(script.contains(&format!("$PsDriver    = '{PS_DRIVER}'")));
        assert!(script.contains(&format!("[string] $PdfDriver = '{PDF_DRIVER}'")));

        let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
        let spool = spool_dir();
        let base = name(spool.parent().unwrap());
        assert!(script.contains(&format!("[string] $BaseDir = (Join-Path $env:ProgramData '{base}')")));
        assert!(script.contains(&format!("Join-Path $BaseDir '{}'", name(&spool))));
        assert!(script.contains(&format!("$PsPort      = Join-Path $SpoolDir '{}'", name(&port_path()))));
        assert!(script.contains(&format!("$PdfPort     = Join-Path $SpoolDir '{}'", name(&pdf_port_path()))));
        // The installer does not name a mode: the script decides (the PDF
        // route, unless the fallback was chosen on this computer).
        assert!(script.contains("[string] $Mode = 'Auto'"));
        assert!(!hooks.contains("-Mode"));
        // Nothing asks for Ghostscript at install time any more.
        assert!(!hooks.to_lowercase().contains("ghostscript.com") && !hooks.contains("DocuraOfferGhostscript"));
        for route in [Route::PostScript, Route::Pdf] {
            assert!(script.contains(&format!("'{}'", route.setup_mode())), "{route:?}");
            assert_eq!(Route::parse(route.id()), Some(route));
            assert_eq!(Route::of_driver(route.driver()), Some(route));
            assert_eq!(name(&route.port_path()).rsplit('.').next().unwrap(), if route == Route::Pdf { "pdf" } else { "ps" });
        }
        assert_eq!(Route::parse("ghostscript"), None);
        assert_eq!(Route::of_driver("PDF24"), None);
        assert!(script.is_ascii(), "Windows PowerShell 5.1 reads the script in the ANSI code page");
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("docura-vprinter-{tag}-{}-{}", std::process::id(), job_stamp()));
        std::fs::create_dir_all(&dir).unwrap();
        // The long form of the path: the spooler fails every job on a port
        // whose path has a short (8.3) part such as "LOCALA~1".
        let long = std::fs::canonicalize(&dir).unwrap();
        let long = long.to_string_lossy();
        PathBuf::from(long.strip_prefix(r"\\?\").unwrap_or(&long))
    }

    /// A one-page PDF as "Microsoft Print To PDF" writes it: the complete
    /// Roboto behind an Identity-H font with its descriptor inline, the job
    /// name as the title. Shows "Größe".
    fn driver_pdf(job: &str) -> Vec<u8> {
        use lopdf::{dictionary, Dictionary, Document, Object, Stream};
        let font = pdf_fonts::family("Roboto").unwrap().face(false, false).to_vec();
        let mut doc = Document::with_version("1.7");
        let file = doc.add_object(Stream::new(dictionary! { "Length1" => font.len() as i64 }, font));
        // Glyph ids of G, r, ö, ß, e in Roboto are not needed for the tests
        // here: any glyphs do, the text comes from the ToUnicode map.
        let (shown, text) = ("00480049004A004B004C", "Größe");
        let mut bf = String::new();
        for (i, c) in text.chars().enumerate() {
            bf.push_str(&format!("<{:04X}> <{:04X}>\n", 0x48 + i, c as u32));
        }
        let cmap = format!("/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Adobe-Identity-UCS def /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange 5 beginbfchar\n{bf}endbfchar endcmap CMapName currentdict /CMap defineresource pop end end");
        let to_unicode = doc.add_object(Stream::new(Dictionary::new(), cmap.into_bytes()));
        let descriptor = dictionary! { "Type" => "FontDescriptor", "FontName" => "CIDFont+F1", "Flags" => 6, "FontBBox" => vec![0.into(), (-200).into(), 1000.into(), 900.into()], "ItalicAngle" => 0, "Ascent" => 900, "Descent" => -200, "CapHeight" => 700, "StemV" => 80, "FontFile2" => file };
        let cid = dictionary! { "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "CIDFont+F1", "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 }, "CIDToGIDMap" => "Identity", "FontDescriptor" => descriptor };
        let f = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "CIDFont+F1", "Encoding" => "Identity-H", "DescendantFonts" => vec![Object::Dictionary(cid)], "ToUnicode" => to_unicode });
        let content = doc.add_object(Stream::new(Dictionary::new(), format!("BT /F1 12 Tf 72 700 Td <{shown}> Tj ET").into_bytes()));
        let pages = doc.new_object_id();
        let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()], "Contents" => content, "Resources" => dictionary! { "Font" => dictionary! { "F1" => f } } });
        doc.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", catalog);
        let info = doc.add_object(dictionary! { "Author" => Object::string_literal(""), "Producer" => Object::string_literal("Microsoft: Print To PDF"), "Title" => lopdf::text_string(job) });
        doc.trailer.set("Info", info);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    fn info_text(pdf: &[u8], key: &[u8]) -> Option<String> {
        let doc = lopdf::Document::load_mem(pdf).unwrap();
        let info = doc.get_dictionary(doc.trailer.get(b"Info").ok()?.as_reference().ok()?).ok()?;
        lopdf::decode_text_string(info.get(key).ok()?).ok()
    }

    fn page_text(pdf: &[u8]) -> String {
        lopdf::Document::load_mem(pdf).unwrap().extract_text(&[1]).unwrap().trim().to_string()
    }

    fn no_pdfa(_: &[u8], _: &str) -> Result<Vec<u8>, String> {
        panic!("no PDF/A level was asked for")
    }

    #[test]
    fn job_names_become_titles() {
        assert_eq!(title_from_job_name("Microsoft Word - Rechnung 4711.docx").as_deref(), Some("Rechnung 4711.docx"));
        assert_eq!(title_from_job_name("  Microsoft Excel - Mappe1 ").as_deref(), Some("Mappe1"));
        assert_eq!(title_from_job_name("Angebot – Müller GmbH").as_deref(), Some("Angebot – Müller GmbH"));
        // Only the first prefix goes, and only at the start.
        assert_eq!(title_from_job_name("Brief Microsoft Word - x").as_deref(), Some("Brief Microsoft Word - x"));
        for nothing in ["", "   ", "Print Document", "Microsoft Word - ", "Microsoft Word - Dokument", "Unbenannt"] {
            assert_eq!(title_from_job_name(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn complete_pdfs_are_told_from_fragments() {
        let pdf = driver_pdf("x");
        assert!(is_complete_pdf(&pdf));
        assert!(!is_complete_pdf(&pdf[..pdf.len() - 20]), "end missing");
        assert!(!is_complete_pdf(&pdf[5..]), "start missing");
        assert!(!is_complete_pdf(b""));
        assert!(!is_complete_pdf(b"%!PS-Adobe-3.0\n%%EOF\n"));
        assert!(is_complete_pdf(b"%PDF-1.7\n%%EOF"));
    }

    #[test]
    fn port_files_are_claimed_once_the_spooler_lets_go() {
        let spool = temp_dir("claim");
        let port = spool.join(PDF_PORT_FILE);
        assert_eq!(claim_pdf(&port, &spool), Claim::Nothing);
        std::fs::write(&port, b"job one").unwrap();
        #[cfg(windows)]
        {
            // The spooler writes: the file is open and not shared for deletion.
            use std::os::windows::fs::OpenOptionsExt;
            let writing = std::fs::OpenOptions::new().write(true).share_mode(1).open(&port).unwrap();
            assert_eq!(claim_pdf(&port, &spool), Claim::Busy);
            assert!(port.exists());
            drop(writing);
        }
        let Claim::Taken(first) = claim_pdf(&port, &spool) else { panic!("not taken") };
        assert_eq!(std::fs::read(&first).unwrap(), b"job one");
        assert!(!port.exists() && first.parent() == Some(spool.as_path()));
        assert!(first.to_string_lossy().ends_with(".pdf.work"));
        // The next job gets a file of its own.
        std::fs::write(&port, b"job two").unwrap();
        let Claim::Taken(second) = claim_pdf(&port, &spool) else { panic!("not taken") };
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&second).unwrap(), b"job two");
        assert_eq!(claim_pdf(&port, &spool), Claim::Nothing);
        assert!(is_pdf_port(&port) && !is_pdf_port(&first) && !is_postscript_job(&port));
        assert!(is_postscript_job(Path::new("docura-spool.PS")) && !is_postscript_job(Path::new("job-1.ps.work")));
        std::fs::remove_dir_all(&spool).unwrap();
    }

    #[test]
    fn driver_output_is_reduced_and_described() {
        let raw = driver_pdf("Microsoft Word - Rechnung 4711");
        assert_eq!(page_text(&raw), "Größe");
        let job = postprocess_pdf(&raw, None, no_pdfa).unwrap();
        assert!(job.bytes.len() * 4 < raw.len(), "{} of {}", job.bytes.len(), raw.len());
        assert_eq!(job.title.as_deref(), Some("Rechnung 4711"));
        assert_eq!(job.pdfa_error, None);
        assert_eq!(page_text(&job.bytes), "Größe", "text stays searchable");
        assert_eq!(info_text(&job.bytes, b"Title").as_deref(), Some("Rechnung 4711"));
        assert_eq!(info_text(&job.bytes, b"Producer").as_deref(), Some(PRODUCER));
        assert_eq!(info_text(&job.bytes, b"Creator").as_deref(), Some(CREATOR));
        assert_eq!(info_text(&job.bytes, b"Author"), None);

        // A job name that says nothing stays in the file but is no title.
        let job = postprocess_pdf(&driver_pdf("Print Document"), None, no_pdfa).unwrap();
        assert_eq!(job.title, None);
        assert_eq!(info_text(&job.bytes, b"Title").as_deref(), Some("Print Document"));

        // Not a PDF, half a PDF.
        for bad in [b"%!PS-Adobe-3.0".as_slice(), &raw[..raw.len() / 2]] {
            let e = postprocess_pdf(bad, None, no_pdfa).unwrap_err();
            assert!(e.contains("incomplete PDF"), "{e}");
        }
        // Complete by its ends, unreadable in between.
        let e = postprocess_pdf(b"%PDF-1.7\njunk\n%%EOF\n", None, no_pdfa).unwrap_err();
        assert!(!e.is_empty() && !e.contains("incomplete"), "{e}");
    }

    #[test]
    fn driver_output_becomes_pdfa_with_the_builtin_converter() {
        let raw = driver_pdf("Microsoft Word - Rechnung 4711");
        let convert = |bytes: &[u8], level: &str| crate::pdfa::convert_builtin(bytes, level, None).map(|(b, _)| b);
        for level in ["1b", "2b", "2u", "3b", "4"] {
            let job = postprocess_pdf(&raw, Some(level), convert).unwrap();
            assert_eq!(job.pdfa_error, None, "{level}");
            let text = String::from_utf8_lossy(&job.bytes).to_string();
            let part = &level[..1];
            assert!(text.contains(&format!("<pdfaid:part>{part}</pdfaid:part>")), "{level}");
            assert!(text.contains("Rechnung 4711"), "{level}: title in the metadata");
            assert!(job.bytes.len() * 3 < raw.len(), "{level}: {} of {}", job.bytes.len(), raw.len());
            assert_eq!(page_text(&job.bytes), "Größe", "{level}");
        }
        // A failed conversion still delivers the plain PDF.
        let job = postprocess_pdf(&raw, Some("2b"), |_, _| Err("no".into())).unwrap();
        assert_eq!(job.pdfa_error.as_deref(), Some("no"));
        assert!(job.bytes.starts_with(b"%PDF-1.7") && !String::from_utf8_lossy(&job.bytes).contains("pdfaid"));
    }

    #[test]
    fn job_files_end_up_in_the_output_folder_or_stay_as_failed() {
        let spool = temp_dir("finish");
        let out_dir = spool.join("out").join("Docura PDF");
        // A good job: written, job file gone.
        let work = spool.join("job-1.pdf.work");
        std::fs::write(&work, driver_pdf("Angebot")).unwrap();
        let (job, out) = finish_pdf_job(&work, &out_dir, None, no_pdfa, NOW).unwrap();
        assert_eq!(out, out_dir.join("Angebot.pdf"), "named after the job");
        assert_eq!(std::fs::read(&out).unwrap(), job.bytes);
        assert_eq!(job.title.as_deref(), Some("Angebot"));
        assert!(!work.exists());
        // The same job name again: a counter, the first file stays.
        for n in [2, 3] {
            std::fs::write(&work, driver_pdf("Microsoft Word - Angebot.docx")).unwrap();
            let (_, again) = finish_pdf_job(&work, &out_dir, None, no_pdfa, NOW).unwrap();
            assert_eq!(again, out_dir.join(format!("Angebot ({n}).pdf")));
        }
        assert_eq!(std::fs::read(&out).unwrap(), job.bytes);
        // A job name that says nothing: named after the time.
        std::fs::write(&work, driver_pdf("Print Document")).unwrap();
        let (_, timed) = finish_pdf_job(&work, &out_dir, None, no_pdfa, NOW).unwrap();
        assert_eq!(timed, out_dir.join("Docura PDF 2026-11-29 08.05.09.pdf"));
        // A cancelled job: empty file, silently removed.
        let files = || std::fs::read_dir(&out_dir).unwrap().count();
        let before = files();
        let work = spool.join("job-2.pdf.work");
        std::fs::write(&work, b"").unwrap();
        assert_eq!(finish_pdf_job(&work, &out_dir, None, no_pdfa, NOW).unwrap_err(), "");
        assert!(!work.exists());
        // A broken job: kept for a look, nothing in the output folder.
        let work = spool.join("job-3.pdf.work");
        std::fs::write(&work, b"%PDF-1.7 cut off").unwrap();
        let e = finish_pdf_job(&work, &out_dir, None, no_pdfa, NOW).unwrap_err();
        assert!(e.contains("incomplete PDF"), "{e}");
        assert!(!work.exists() && spool.join("failed-job-3.pdf").exists());
        // No job file at all.
        assert!(!finish_pdf_job(&spool.join("job-4.pdf.work"), &out_dir, None, no_pdfa, NOW).unwrap_err().is_empty());
        assert_eq!(files(), before, "failed jobs leave nothing in the output folder");
        // The output folder cannot be created (a file is in the way).
        std::fs::write(spool.join("blocked"), b"").unwrap();
        std::fs::write(&work, driver_pdf("Angebot")).unwrap();
        assert!(finish_pdf_job(&work, &spool.join("blocked"), None, no_pdfa, NOW).is_err());
        assert!(spool.join("failed-job-3.pdf").exists());
        std::fs::remove_dir_all(&spool).unwrap();
    }

    const NOW: DateTime = (2026, 11, 29, 8, 5, 9);

    #[test]
    fn output_files_are_named_after_the_job() {
        let stem = |t: &str| file_stem_from_title(t);
        assert_eq!(stem("Rechnung 4711").as_deref(), Some("Rechnung 4711"));
        // Document extensions go, other dots stay.
        assert_eq!(stem("Rechnung 4711.docx").as_deref(), Some("Rechnung 4711"));
        assert_eq!(stem("Bericht.v2.XLSX").as_deref(), Some("Bericht.v2"));
        assert_eq!(stem("Plan Rev. 3").as_deref(), Some("Plan Rev. 3"));
        assert_eq!(stem(".docx").as_deref(), Some(".docx"), "an extension alone is the name");
        // Characters Windows does not allow in file names, control characters.
        assert_eq!(stem(r#"A<B>C:D"E/F\G|H?I*J"#).as_deref(), Some("A_B_C_D_E_F_G_H_I_J"));
        assert_eq!(stem("https://example.com/a?b=1").as_deref(), Some("https___example.com_a_b=1"));
        assert_eq!(stem("Zeile1\r\nZeile2\tEnde").as_deref(), Some("Zeile1__Zeile2_Ende"));
        // Blanks collapse; dots and blanks at the end go.
        assert_eq!(stem("  Viel   Platz  . . ").as_deref(), Some("Viel Platz"));
        assert_eq!(stem("Umlaute äöüß € – ok").as_deref(), Some("Umlaute äöüß € – ok"));
        // Device names.
        for reserved in ["CON", "nul", "Com1", "LPT9", "aux.txt.bak"] {
            assert_eq!(stem(reserved), Some(format!("_{reserved}")), "{reserved}");
        }
        assert_eq!(stem("COM0").as_deref(), Some("COM0"));
        assert_eq!(stem("Console").as_deref(), Some("Console"));
        // Long names are cut by characters, not bytes.
        let long = "ä".repeat(300);
        assert_eq!(stem(&long).unwrap().chars().count(), MAX_STEM_CHARS);
        // Nothing usable.
        for nothing in ["", "   ", "...", "???", "_ - _", "\u{1}\u{2}"] {
            assert_eq!(stem(nothing), None, "{nothing:?}");
        }
        assert_eq!(output_stem(Some("Angebot.pdf"), NOW), "Angebot");
        assert_eq!(output_stem(Some("???"), NOW), "Docura PDF 2026-11-29 08.05.09");
        assert_eq!(output_stem(None, NOW), "Docura PDF 2026-11-29 08.05.09");
        let (y, mo, d, h, mi, s) = local_now();
        assert!(y >= 2026 && (1..=12).contains(&mo) && (1..=31).contains(&d) && h < 24 && mi < 60 && s < 61);

        // Names are reserved, so two jobs at the same moment get two files.
        let dir = temp_dir("names").join("new").join("folder");
        assert_eq!(create_output(&dir, "A").unwrap(), dir.join("A.pdf"));
        assert_eq!(create_output(&dir, "A").unwrap(), dir.join("A (2).pdf"));
        assert_eq!(create_output(&dir, "a").unwrap(), dir.join("a (3).pdf"), "Windows file names ignore case");
        std::fs::remove_file(dir.join("A (2).pdf")).unwrap();
        assert_eq!(create_output(&dir, "A").unwrap(), dir.join("A (2).pdf"));
        assert_eq!(std::fs::read(dir.join("A.pdf")).unwrap(), b"");
        std::fs::remove_dir_all(dir.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn printer_state_and_setup_commands() {
        assert_eq!(parse_printer_state("True|Microsoft PS Class Driver|True\r\n"), PrinterState { installed: true, driver: Some(PS_DRIVER.into()), pdf_driver: true });
        assert_eq!(parse_printer_state("False||True"), PrinterState { installed: false, driver: None, pdf_driver: true });
        assert_eq!(parse_printer_state("True|Microsoft Print To PDF|False"), PrinterState { installed: true, driver: Some(PDF_DRIVER.into()), pdf_driver: false });
        assert_eq!(parse_printer_state(""), PrinterState::default());
        let script = printer_state_script("It's");
        assert!(script.contains("Get-Printer -Name 'It''s'") && script.contains("'{0}|{1}|{2}' -f"), "{script}");
        assert!(script.contains(&format!("Get-PrinterDriver -Name '{PDF_DRIVER}'")));

        let args = setup_script_args(Path::new(r"C:\Program Files\Docura PDF\printer-setup.ps1"), "Install", Route::Pdf);
        assert_eq!(&args[4..], ["-File", r"C:\Program Files\Docura PDF\printer-setup.ps1", "-Action", "Install", "-Mode", "Pdf"]);
        let launcher = elevated_launcher(&args);
        assert!(launcher.contains(r#"'"C:\Program Files\Docura PDF\printer-setup.ps1"','"-Action"','"Install"','"-Mode"','"Pdf"'"#), "{launcher}");
        assert!(launcher.contains("-Verb RunAs") && launcher.contains("exit 1"));
        assert!(elevated_launcher(&["a'b".to_string()]).contains(r#"'"a''b"'"#));
        // In the source tree of a debug build the script is found.
        assert_eq!(setup_script_path().is_some(), cfg!(debug_assertions));

        // Why a setup did not work.
        let no_driver = PrinterState { installed: false, driver: None, pdf_driver: false };
        let with_driver = PrinterState { installed: false, driver: None, pdf_driver: true };
        assert!(setup_error(Route::Pdf, &no_driver, None).contains("Microsoft Print to PDF"));
        assert!(setup_error(Route::Pdf, &with_driver, Some("")).contains("declined"));
        assert!(setup_error(Route::Pdf, &with_driver, Some("Write-Error: exit=1")).contains("printer-setup.log"));
        assert!(setup_error(Route::PostScript, &no_driver, Some("exit=1")).contains("printer-setup.log"));
        assert!(NO_GHOSTSCRIPT.contains("Microsoft Print To PDF"));
    }

    #[cfg(windows)]
    fn powershell(script: &Path, args: &[&str]) -> std::process::Output {
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(script)
            .args(args)
            // A PowerShell 7 module path (inherited from some shells) breaks
            // the modules of Windows PowerShell.
            .env_remove("PSModulePath")
            .output()
            .unwrap();
        assert!(out.status.success(), "{} {args:?}: {}{}", script.display(), String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        out
    }

    /// Run a PowerShell command and return what it prints.
    #[cfg(windows)]
    fn powershell_command(command: &str) -> String {
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", command])
            .env_remove("PSModulePath")
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[cfg(windows)]
    fn default_printer() -> String {
        powershell_command("(Get-CimInstance Win32_Printer -Filter 'Default = TRUE').Name")
    }

    /// A queue for the PDF route under a test name, with its own directory;
    /// removed again when the test ends.
    #[cfg(windows)]
    struct TestQueue {
        name: String,
        base: PathBuf,
        /// Default printer before the test. With "Let Windows manage my
        /// default printer" the last printer used becomes the default,
        /// which would be the test queue.
        default_printer: String,
    }

    #[cfg(windows)]
    impl TestQueue {
        fn setup_script() -> PathBuf {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("nsis").join("printer-setup.ps1")
        }

        fn install() -> TestQueue {
            let q = TestQueue { name: format!("Docura PDF Test {}", std::process::id()), base: temp_dir("e2e"), default_printer: default_printer() };
            powershell(&Self::setup_script(), &["-Action", "Install", "-Mode", "Pdf", "-PrinterName", &q.name, "-BaseDir", &q.base.to_string_lossy()]);
            q
        }

        fn spool(&self) -> PathBuf {
            self.base.join("spool")
        }

        fn print(&self, job: &str, pages: u32) {
            let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join("print-testpage.ps1");
            powershell(&script, &["-Printer", &self.name, "-JobName", job, "-Pages", &pages.to_string()]);
        }

        /// Take `count` jobs off the port, the way the watcher does.
        fn claim(&self, count: usize) -> Vec<PathBuf> {
            let (port, spool) = (self.spool().join(PDF_PORT_FILE), self.spool());
            let start = std::time::Instant::now();
            let mut jobs = Vec::new();
            while jobs.len() < count {
                assert!(start.elapsed() < Duration::from_secs(120), "only {} of {count} jobs arrived", jobs.len());
                match claim_pdf(&port, &spool) {
                    Claim::Taken(work) => jobs.push(work),
                    _ => std::thread::sleep(PDF_CLAIM_INTERVAL),
                }
            }
            jobs
        }
    }

    #[cfg(windows)]
    impl Drop for TestQueue {
        fn drop(&mut self) {
            let _ = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(Self::setup_script())
                .args(["-Action", "Uninstall", "-PrinterName", &self.name, "-BaseDir", &self.base.to_string_lossy()])
                .env_remove("PSModulePath")
                .output();
            let _ = std::fs::remove_dir_all(&self.base);
            // Windows goes back to the old default printer when the queue
            // is removed; make sure of it.
            if !self.default_printer.is_empty() && default_printer() != self.default_printer {
                powershell_command(&format!(
                    "Get-CimInstance Win32_Printer | Where-Object Name -eq '{}' | Invoke-CimMethod -MethodName SetDefaultPrinter",
                    self.default_printer.replace('\'', "''")
                ));
            }
        }
    }

    /// The whole PDF route against the real spooler: a queue with
    /// "Microsoft Print To PDF" on a port of ours, GDI print jobs, claiming
    /// and post-processing as in the app.
    ///
    /// Adds a printer to this computer for the time of the test (no admin
    /// rights needed), so it only runs when asked to:
    /// `DOCURA_PRINTER_E2E=1 cargo test -p desktop-tauri --lib e2e_print`
    #[cfg(windows)]
    #[test]
    fn e2e_print_to_a_test_queue() {
        if std::env::var("DOCURA_PRINTER_E2E").as_deref() != Ok("1") {
            eprintln!("skipped: set DOCURA_PRINTER_E2E=1 to print to a test queue");
            return;
        }
        let queue = TestQueue::install();
        let convert = |bytes: &[u8], level: &str| crate::pdfa::convert_builtin(bytes, level, None).map(|(b, _)| b);

        // One job with three paper sizes.
        queue.print("Microsoft Word - Docura Testdruck", 0);
        let work = queue.claim(1).remove(0);
        let raw = std::fs::read(&work).unwrap();
        assert!(is_complete_pdf(&raw), "a claimed file is complete");
        let (job, out) = finish_pdf_job(&work, &queue.base.join("out"), None, no_pdfa, NOW).unwrap();
        assert_eq!(job.title.as_deref(), Some("Docura Testdruck"));
        assert_eq!(out, queue.base.join("out").join("Docura Testdruck.pdf"));
        assert!(job.bytes.len() * 2 < raw.len(), "fonts reduced: {} of {}", job.bytes.len(), raw.len());
        let doc = lopdf::Document::load_mem(&std::fs::read(&out).unwrap()).unwrap();
        let mm: Vec<(i64, i64)> = doc
            .page_iter()
            .map(|p| {
                let b = doc.get_dictionary(p).unwrap().get(b"MediaBox").unwrap().as_array().unwrap();
                let side = |i: usize| (b[i].as_float().unwrap() as f64 * 25.4 / 72.0).round() as i64;
                (side(2), side(3))
            })
            .collect();
        assert_eq!(mm, [(210, 297), (420, 297), (841, 1189)], "A4, A3 landscape, A0");
        for page in 1..=3 {
            let text = doc.extract_text(&[page]).unwrap();
            assert!(text.contains(&format!("Docura Seite {page} Arial Größe Übermut Straße € ‰ „Zitat“ →")), "page {page}: {text}");
            assert!(text.contains("The quick brown fox"), "page {page}: {text}");
        }
        assert_eq!(info_text(&job.bytes, b"Producer").as_deref(), Some(PRODUCER));

        // The same output as PDF/A.
        let pdfa = postprocess_pdf(&raw, Some("2b"), convert).unwrap();
        assert_eq!(pdfa.pdfa_error, None);
        assert!(String::from_utf8_lossy(&pdfa.bytes).contains("<pdfaid:part>2</pdfaid:part>"));
        assert!(lopdf::Document::load_mem(&pdfa.bytes).unwrap().extract_text(&[1]).unwrap().contains("Größe"));

        // Three jobs sent at once: the spooler writes them one after the
        // other to the same port file; none may be lost or cut off.
        let printing: Vec<_> = ["Eins", "Zwei", "Drei"]
            .into_iter()
            .map(|n| {
                let q = TestQueue { name: queue.name.clone(), base: queue.base.clone(), default_printer: String::new() };
                std::thread::spawn(move || {
                    q.print(&format!("Auftrag {n}"), 2);
                    // Not this handle's queue to remove.
                    std::mem::forget(q);
                })
            })
            .collect();
        let jobs = queue.claim(3);
        for t in printing {
            t.join().unwrap();
        }
        let mut titles = Vec::new();
        for work in &jobs {
            let (job, _) = finish_pdf_job(work, &queue.base.join("out"), None, no_pdfa, NOW).unwrap();
            assert_eq!(lopdf::Document::load_mem(&job.bytes).unwrap().get_pages().len(), 2);
            titles.push(job.title.unwrap());
        }
        titles.sort();
        assert_eq!(titles, ["Auftrag Drei", "Auftrag Eins", "Auftrag Zwei"]);
        assert_eq!(claim_pdf(&queue.spool().join(PDF_PORT_FILE), &queue.spool()), Claim::Nothing);

        // Nothing of the test stays behind.
        let (name, default) = (queue.name.clone(), queue.default_printer.clone());
        drop(queue);
        assert_eq!(powershell_command(&format!("[bool](Get-Printer -Name '{name}' -ErrorAction SilentlyContinue)")), "False");
        assert_eq!(default_printer(), default);
    }

    /// The fallback route against the real spooler and Ghostscript: a queue
    /// with the PostScript driver, a GDI print job, conversion as in the
    /// app. Needs Ghostscript; without it there is no fallback to test.
    #[cfg(windows)]
    #[test]
    fn e2e_fallback_postscript_route() {
        if std::env::var("DOCURA_PRINTER_E2E").as_deref() != Ok("1") {
            eprintln!("skipped: set DOCURA_PRINTER_E2E=1 to print to a test queue");
            return;
        }
        let Some(gs) = crate::find_ghostscript() else {
            eprintln!("skipped: Ghostscript is not installed");
            return;
        };
        let queue = TestQueue { name: format!("Docura PDF Test F{}", std::process::id()), base: temp_dir("fallback"), default_printer: default_printer() };
        powershell(&TestQueue::setup_script(), &["-Action", "Install", "-Mode", "PostScript", "-PrinterName", &queue.name, "-BaseDir", &queue.base.to_string_lossy()]);
        queue.print("Microsoft Word - Rueckfall", 2);
        // The port file of this route, taken once the spooler is done with it.
        let port = queue.spool().join("docura-spool.ps");
        let start = std::time::Instant::now();
        while !(port.exists() && is_stable(&port)) {
            assert!(start.elapsed() < Duration::from_secs(120), "no PostScript job arrived");
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(is_postscript_job(&port));
        let ps = std::fs::read(&port).unwrap();
        assert!(ps.windows(14).any(|w| w == b"%!PS-Adobe-3.0"));
        // The job name does not get through: the file is named after the time.
        assert!(!String::from_utf8_lossy(&ps[..ps.len().min(2000)]).contains("Rueckfall"));
        let out = create_output(&queue.base.join("out"), &fallback_stem(NOW)).unwrap();
        assert_eq!(out.file_name().unwrap().to_string_lossy(), "Docura PDF 2026-11-29 08.05.09.pdf");
        ghostscript_to_pdf(&gs, &port, &out, None).unwrap();
        let doc = lopdf::Document::load_mem(&std::fs::read(&out).unwrap()).unwrap();
        assert_eq!(doc.get_pages().len(), 2);
        // The same job as PDF/A written by Ghostscript itself.
        let pdfa = queue.base.join("out").join("pdfa.pdf");
        ghostscript_to_pdf(&gs, &port, &pdfa, Some("2")).unwrap();
        assert!(String::from_utf8_lossy(&std::fs::read(&pdfa).unwrap()).contains("pdfaid:part"));
        // A job Ghostscript cannot read is an error, not a broken PDF.
        let junk = queue.base.join("junk.ps");
        std::fs::write(&junk, b"%!PS\n(unbalanced").unwrap();
        assert!(ghostscript_to_pdf(&gs, &junk, &queue.base.join("out").join("junk.pdf"), None).is_err());
        assert!(ghostscript_to_pdf("no-such-ghostscript.exe", &port, &out, None).is_err());
    }

    /// The setup script against the real spooler, on a queue under a test
    /// name: new installation, update of a 1.4 printer, the fallback and
    /// what happens when the Windows feature is missing (DISM itself is
    /// simulated: `-FeatureResult`, driver name `-PdfDriver`).
    ///
    /// Adds a printer to this computer for the time of the test, so it only
    /// runs when asked to: `DOCURA_PRINTER_E2E=1 cargo test -p desktop-tauri --lib e2e_`
    #[cfg(windows)]
    #[test]
    fn e2e_setup_script_installs_switches_and_falls_back() {
        if std::env::var("DOCURA_PRINTER_E2E").as_deref() != Ok("1") {
            eprintln!("skipped: set DOCURA_PRINTER_E2E=1 to set up a test queue");
            return;
        }
        // Dropped at the end, also when an assertion fails: removes the queue.
        let queue = TestQueue { name: format!("Docura PDF Test S{}", std::process::id()), base: temp_dir("setup"), default_printer: default_printer() };
        let run = |args: &[&str]| -> (i32, String) {
            let out = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(TestQueue::setup_script())
                .args(["-PrinterName", &queue.name, "-BaseDir", &queue.base.to_string_lossy()])
                .args(args)
                .env_remove("PSModulePath")
                .output()
                .unwrap();
            (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).to_string())
        };
        // Driver and port file of the queue, "" when there is none.
        let state = || powershell_command(&format!("Get-Printer -Name '{}' -ErrorAction SilentlyContinue | ForEach-Object {{ $_.DriverName + '|' + (Split-Path $_.PortName -Leaf) }}", queue.name));
        let pdf = format!("{PDF_DRIVER}|{PDF_PORT_FILE}");
        let ps = format!("{PS_DRIVER}|docura-spool.ps");
        let chosen = || std::fs::read_to_string(queue.base.join("route.txt")).unwrap_or_default().trim().to_string();
        const NO_DRIVER: [&str; 2] = ["-PdfDriver", "No Such PDF Driver"];

        // A new installation: the PDF route, nothing remembered.
        assert_eq!(run(&["-Action", "Install"]).0, 0);
        assert_eq!(state(), pdf);
        assert_eq!(chosen(), "");
        // Again: nothing to do.
        let (code, log) = run(&["-Action", "Install"]);
        assert!(code == 0 && log.contains("already installed"), "{log}");
        assert_eq!(run(&["-Action", "Uninstall"]).0, 0);
        assert_eq!(state(), "");

        // Version 1.4: a PostScript printer nobody chose. The update moves
        // it to the PDF route and keeps the printer.
        assert_eq!(run(&["-Action", "Install", "-Mode", "PostScript"]).0, 0);
        std::fs::remove_file(queue.base.join("route.txt")).unwrap();
        assert_eq!(state(), ps);
        let (code, log) = run(&["-Action", "Install"]);
        assert!(code == 0 && log.contains("switched to 'Microsoft Print To PDF'"), "{log}");
        assert_eq!(state(), pdf);

        // The fallback chosen in the app survives updates; switching back works.
        assert_eq!(run(&["-Action", "Install", "-Mode", "PostScript"]).0, 0);
        assert_eq!((state(), chosen()), (ps.clone(), "PostScript".to_string()));
        assert_eq!(run(&["-Action", "Install"]).0, 0);
        assert_eq!(state(), ps);
        assert_eq!(run(&["-Action", "Install", "-Mode", "Pdf"]).0, 0);
        assert_eq!((state(), chosen()), (pdf.clone(), "Pdf".to_string()));

        // The Windows feature is off and cannot be turned on: the installer
        // (Auto) still leaves a printer, the fallback, and says so.
        assert_eq!(run(&["-Action", "Uninstall"]).0, 0);
        let (code, log) = run(&["-Action", "Install", NO_DRIVER[0], NO_DRIVER[1], "-FeatureResult", "Failed"]);
        assert!(code == 2 && log.contains("could not be turned on") && log.contains("fallback"), "{code}: {log}");
        assert_eq!((state(), chosen()), (ps.clone(), String::new()));
        // Turned on, restart pending.
        let (code, log) = run(&["-Action", "Install", NO_DRIVER[0], NO_DRIVER[1], "-FeatureResult", "Restart"]);
        assert!(code == 3 && log.contains("restart"), "{code}: {log}");
        assert_eq!(state(), ps);
        // After the restart the next run gets the PDF route.
        assert_eq!(run(&["-Action", "Install"]).0, 0);
        assert_eq!(state(), pdf);
        // Asked for the PDF route by name (the app): an error, and the
        // printer stays as it is.
        let (code, log) = run(&["-Action", "Install", "-Mode", "Pdf", NO_DRIVER[0], NO_DRIVER[1], "-FeatureResult", "Failed"]);
        assert!(code == 1 && log.contains("ERROR"), "{code}: {log}");
        assert_eq!(state(), pdf);
        // "Enabled" by DISM but the driver still does not show up.
        let (code, _) = run(&["-Action", "Install", NO_DRIVER[0], NO_DRIVER[1], "-FeatureResult", "Enabled"]);
        assert_eq!(code, 2);
        assert_eq!(state(), ps);

        // Everything is logged.
        let log = std::fs::read_to_string(queue.base.join("printer-setup.log")).unwrap();
        assert!(log.contains("Printing-PrintToPDFServices-Features") && log.contains("exit code 3"), "{log}");

        // Uninstall removes the printer, both ports and the note.
        assert_eq!(run(&["-Action", "Uninstall"]).0, 0);
        assert_eq!((state(), chosen()), (String::new(), String::new()));
        let ports = powershell_command(&format!("@(Get-PrinterPort | Where-Object Name -like '{}*').Count", queue.base.to_string_lossy()));
        assert_eq!(ports, "0");
    }

    #[test]
    fn route_setting() {
        // One test for the global: tests run in parallel.
        assert_eq!(route(), Route::Pdf, "the standard needs no Ghostscript");
        set_route(Route::PostScript);
        assert_eq!(route(), Route::PostScript);
        set_route(Route::Pdf);
        assert_eq!(route().id(), "pdf");
    }
}
