use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

pub const PRINTER_NAME: &str = "Docura PDF";

/// Driver of the printer, part of Windows: it writes each job as PostScript
/// to our port. Its PPD offers only Letter and A4.
pub const PS_DRIVER: &str = "Microsoft PS Class Driver";

/// Our own v4 driver package (issues #31, #50, `printer-driver/docurapdf.inf`):
/// a GPD with every ISO, ANSI and architectural size up to A0 and free
/// sizes, and no filters, so jobs arrive as XPS (converted by `pdf_xps`).
/// The setup script falls back to [`PS_DRIVER`] (PostScript, Letter/A4)
/// where Windows does not accept the package.
pub const DOCURA_DRIVER: &str = "Docura PDF Driver";

/// Whether the installer and the "repair" button install [`DOCURA_DRIVER`].
/// On since the elevated install test of 05.12.2026 (docs/printer-driver.md);
/// must match `DOCURA_PRINTER_DRIVER_PACKAGE` in nsis/hooks.nsi (a test
/// checks it).
pub const DRIVER_PACKAGE: bool = true;

/// What turns the PostScript of a print job into a PDF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Converter {
    /// Our own converter (crate `pdf_ps`). If it cannot process a job, the
    /// job goes to Ghostscript when that is installed.
    Builtin,
    /// Ghostscript, which the user has to install.
    Ghostscript,
}

/// Converter of a new installation.
pub const DEFAULT_CONVERTER: Converter = Converter::Builtin;

impl Converter {
    pub fn parse(s: &str) -> Option<Converter> {
        match s {
            "builtin" => Some(Converter::Builtin),
            "ghostscript" => Some(Converter::Ghostscript),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Converter::Builtin => "builtin",
            Converter::Ghostscript => "ghostscript",
        }
    }
}

static CONVERTER: Mutex<Converter> = Mutex::new(DEFAULT_CONVERTER);

pub fn set_converter(c: Converter) {
    *CONVERTER.lock().unwrap() = c;
}

pub fn converter() -> Converter {
    *CONVERTER.lock().unwrap()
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

/// File the printer port writes each job to.
pub fn port_path() -> PathBuf {
    spool_dir().join(PORT_FILE)
}

const PORT_FILE: &str = "docura-spool.ps";

#[derive(Serialize)]
pub struct VirtualPrinterInfo {
    pub installed: bool,
    pub printer_name: String,
    pub port_path: String,
    pub output_dir: String,
    pub ghostscript_available: bool,
    pub ghostscript_version: Option<String>,
    pub supported: bool,
    /// Converter chosen in the settings (`Converter::id`).
    pub converter: String,
    /// The printer exists but not on our driver and port (a test build
    /// 1.4.90 put it on "Microsoft Print To PDF"): installing it again
    /// repairs it.
    pub needs_repair: bool,
    /// Driver of the installed printer.
    pub driver: Option<String>,
    /// [`DRIVER_PACKAGE`]: the settings tell which driver is in use and
    /// offer to retry the package when the printer is on the class driver.
    pub driver_package: bool,
}

#[derive(Clone, Serialize)]
struct PrintJobReady {
    path: String,
}

#[derive(Clone, Serialize)]
struct PrintJobFailed {
    /// Why there is no PDF; the UI words it in its language.
    reason: Failure,
    /// Where the job file was kept, for a second try or a bug report.
    kept: Option<String>,
}

/// Why a print job gave no PDF.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Failure {
    /// The job file could not be read.
    Unreadable,
    /// The built-in converter cannot process it, and Ghostscript is not
    /// installed.
    BuiltinWithoutGhostscript,
    /// Neither the built-in converter nor Ghostscript could.
    Both,
    /// Ghostscript, the chosen converter, could not.
    Ghostscript,
    /// The PDF could not be written to the output folder.
    NotWritten,
    /// The built-in converter could not read an XPS job (from the driver
    /// with free paper sizes, #50); Ghostscript does not read XPS.
    Xps,
}

/// A print job that gave no PDF.
#[derive(Debug)]
struct Failed {
    reason: Failure,
    /// What went wrong, in technical terms, for the log.
    detail: String,
    /// The job file, kept under a `failed-` name.
    kept: Option<PathBuf>,
}

pub fn start_spool_watcher(app: AppHandle) {
    let _ = std::fs::create_dir_all(spool_dir());
    let _ = std::fs::create_dir_all(output_dir());
    crate::jobnames::start(PRINTER_NAME.to_string());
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

    // Take the port file the moment the spooler lets go of it (see
    // `claim_job`), so the next job in the queue cannot overwrite it. A job
    // printed while the app was not running is taken right away.
    let mut waiting = true;
    loop {
        if waiting {
            waiting = take_job(&app);
        }
        let wait = if waiting { CLAIM_INTERVAL } else { Duration::from_millis(750) };
        match rx.recv_timeout(wait) {
            Ok(Ok(ev)) => {
                if matches!(ev.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Any) && ev.paths.iter().any(|p| is_port_file(p)) {
                    waiting = true;
                }
            }
            Ok(Err(_)) => {}
            // Also look without an event: one that got lost must not leave
            // a job lying until the next one arrives.
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => waiting = true,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn is_port_file(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(PORT_FILE))
}

/// How often the port file is tried while the spooler writes it. The
/// spooler starts the next queued job roughly 100 ms after the last one.
const CLAIM_INTERVAL: Duration = Duration::from_millis(20);

/// Try to take the port file and hand it to a worker thread. Returns
/// whether to try again shortly: the spooler is still writing, or a job was
/// taken and the next one of the queue may follow.
fn take_job(app: &AppHandle) -> bool {
    match claim_job(&port_path(), &spool_dir()) {
        Claim::Nothing => false,
        Claim::Busy => true,
        Claim::Taken(work) => {
            // The spooler prints in the order of the queue: the oldest name
            // not handed out yet is the one of this file.
            let job_name = crate::jobnames::take();
            let app = app.clone();
            // Off the watcher thread, which has to be back for the next job.
            std::thread::spawn(move || process_job(&app, &work, job_name));
            true
        }
    }
}

/// Outcome of trying to take the port file.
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
fn claim_job(port: &Path, spool: &Path) -> Claim {
    if !port.exists() {
        return Claim::Nothing;
    }
    let work = spool.join(format!("job-{}.ps.work", job_stamp()));
    match std::fs::rename(port, &work) {
        Ok(()) => Claim::Taken(work),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Claim::Nothing,
        Err(_) => Claim::Busy,
    }
}

/// What Windows applications put in front of the document name when they
/// name a print job.
const JOB_NAME_PREFIXES: [&str; 5] = ["Microsoft Word - ", "Microsoft Excel - ", "Microsoft PowerPoint - ", "Microsoft Outlook - ", "Microsoft Visio - "];

/// Job names that say nothing about the document. "MSxpsPS" is what the
/// driver writes as `%%Title` of every job.
const EMPTY_JOB_NAMES: [&str; 6] = ["Print Document", "Document", "Dokument", "Untitled", "Unbenannt", "MSxpsPS"];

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

/// `name` without the extension of a document file ("Rechnung.docx" →
/// "Rechnung"); other dots stay ("Plan Rev. 3", "Bericht.v2").
fn without_document_extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((front, ext)) if DOCUMENT_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) && !front.trim().is_empty() => front.trim_end(),
        _ => name,
    }
}

/// Title of the PDF for a job of this name: the job name without what the
/// application put in front and without the file extension.
fn document_title(job: &str) -> Option<String> {
    title_from_job_name(job).map(|t| without_document_extension(&t).to_string())
}

/// `%%Title` of a PostScript job, from its header.
fn ps_title(ps: &[u8]) -> Option<String> {
    let head = &ps[..ps.len().min(64 << 10)];
    let at = head.windows(8).position(|w| w == b"%%Title:")? + 8;
    let line = head[at..].split(|c| matches!(c, b'\r' | b'\n')).next()?;
    let t = String::from_utf8_lossy(line);
    let t = t.trim();
    // DSC allows the title as a PostScript string.
    let t = t.strip_prefix('(').and_then(|t| t.strip_suffix(')')).unwrap_or(t).trim();
    (!t.is_empty()).then(|| t.to_string())
}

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
    let stem = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut stem: String = without_document_extension(&stem).chars().take(MAX_STEM_CHARS).collect();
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

/// `Producer` and `Creator` of the PDFs.
const PRODUCER: &str = "Docura PDF";
const CREATOR: &str = "Docura PDF (virtual printer)";

/// Installed fonts, to make printed text searchable (see `pdf_ps`). The
/// directories are read once, at the first job.
fn system_fonts() -> Arc<dyn pdf_ps::FontSource> {
    static FONTS: OnceLock<Arc<pdf_ps::DirFonts>> = OnceLock::new();
    FONTS.get_or_init(|| Arc::new(pdf_ps::DirFonts::system())).clone()
}

/// How a job is to be converted.
struct Conversion<'a> {
    converter: Converter,
    /// Ghostscript, when installed.
    ghostscript: Option<&'a str>,
    fonts: Option<Arc<dyn pdf_ps::FontSource>>,
    /// PDF/A level (`pdfa::LEVEL_IDS`) and the built-in PDF/A converter.
    pdfa: Option<&'a str>,
    /// Ghostscript's `-dPDFA` value when Ghostscript is the PDF/A converter
    /// chosen in the settings; used when Ghostscript converts the job.
    gs_pdfa: Option<&'a str>,
}

/// A print job as PDF.
#[derive(Debug)]
struct PdfJob {
    bytes: Vec<u8>,
    title: Option<String>,
    /// Converter that produced the PDF.
    by: Converter,
    /// The built-in converter was chosen but could not process the job;
    /// Ghostscript did it. Why the built-in one failed.
    fell_back: Option<String>,
    /// Remarks of the built-in converter (text that is not searchable …).
    warnings: Vec<String>,
    /// PDF/A was asked for but the conversion failed; `bytes` is the
    /// plain PDF.
    pdfa_error: Option<String>,
}

/// PostScript to PDF with Ghostscript (`gs`). `pdfa` is Ghostscript's
/// `-dPDFA` value when it shall write PDF/A itself.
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
    match crate::no_window(&mut cmd).output() {
        Ok(o) if o.status.success() && out_pdf.metadata().map(|m| m.len() > 0).unwrap_or(false) => Ok(()),
        Ok(o) => {
            let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            let said: String = said.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
            Err(format!("Ghostscript failed ({}): {said}", o.status))
        }
        Err(e) => Err(format!("Ghostscript could not be started: {e}")),
    }
}

/// Convert the PostScript job in the file `work` to PDF, set the document
/// information, and make it PDF/A when asked to (`convert_pdfa` is the
/// built-in PDF/A converter).
///
/// With the built-in converter chosen, a job it cannot process goes to
/// Ghostscript when that is installed; otherwise the error says so. With
/// Ghostscript chosen but not installed, the built-in converter does it.
///
/// The title of the PDF is the job name, else the job's own `%%Title`,
/// else `fallback` (the name of the file), each without the extension of
/// the document file.
fn convert_job(work: &Path, job_name: Option<&str>, fallback: &str, how: &Conversion, convert_pdfa: impl Fn(&[u8], &str) -> Result<Vec<u8>, String>) -> Result<PdfJob, (Failure, String)> {
    let ps = std::fs::read(work).map_err(|e| (Failure::Unreadable, e.to_string()))?;
    let title = job_name.and_then(document_title);
    if pdf_xps::is_xps(&ps) {
        // The driver with free paper sizes (#50) delivers XPS. Only the
        // built-in converter reads it (Ghostscript does not), whatever the
        // setting.
        let out = pdf_xps::convert(&ps, &pdf_xps::Options::default()).map_err(|e| (Failure::Xps, format!("The built-in converter could not read this XPS print job ({e})")))?;
        let pdf_title = title.clone().or_else(|| out.title.as_deref().and_then(document_title)).unwrap_or_else(|| fallback.to_string());
        let job = PdfJob { bytes: out.pdf, title: title.clone(), by: Converter::Builtin, fell_back: None, warnings: out.warnings, pdfa_error: None };
        return Ok(finish_pdf(job, pdf_title, how, convert_pdfa));
    }
    let pdf_title = title.clone().or_else(|| ps_title(&ps).as_deref().and_then(document_title)).unwrap_or_else(|| fallback.to_string());
    let by_ghostscript = |gs: &str| -> Result<(Vec<u8>, bool), String> {
        let out = work.with_extension("gs.pdf");
        let r = ghostscript_to_pdf(gs, work, &out, how.pdfa.and(how.gs_pdfa)).and_then(|_| std::fs::read(&out).map_err(|e| e.to_string()));
        let _ = std::fs::remove_file(&out);
        r.map(|bytes| (bytes, how.pdfa.is_some() && how.gs_pdfa.is_some()))
    };
    let builtin = || {
        let opts = pdf_ps::Options { fonts: how.fonts.clone(), ..Default::default() };
        pdf_ps::convert(&ps, &opts)
    };
    let (mut fell_back, mut warnings) = (None, Vec::new());
    let (raw, by, is_pdfa) = match (how.converter, how.ghostscript) {
        (Converter::Ghostscript, Some(gs)) => {
            let (bytes, is_pdfa) = by_ghostscript(gs).map_err(|g| (Failure::Ghostscript, g))?;
            (bytes, Converter::Ghostscript, is_pdfa)
        }
        (_, gs) => match builtin() {
            Ok(out) => {
                warnings = out.warnings;
                (out.pdf, Converter::Builtin, false)
            }
            Err(e) => match gs {
                Some(gs) => {
                    let (bytes, is_pdfa) = by_ghostscript(gs).map_err(|g| (Failure::Both, format!("The built-in converter could not process this print job ({e}), and neither could Ghostscript: {g}")))?;
                    fell_back = Some(e.to_string());
                    (bytes, Converter::Ghostscript, is_pdfa)
                }
                None => return Err((Failure::BuiltinWithoutGhostscript, format!("The built-in converter could not process this print job ({e}). Ghostscript, the other converter, is not installed."))),
            },
        },
    };
    let job = PdfJob { bytes: raw, title: title.clone(), by, fell_back, warnings, pdfa_error: None };
    if is_pdfa {
        // Ghostscript wrote PDF/A: leave the file as it is.
        return Ok(job);
    }
    Ok(finish_pdf(job, pdf_title, how, convert_pdfa))
}

/// Our document information on the converted PDF, then PDF/A when asked to.
fn finish_pdf(mut job: PdfJob, pdf_title: String, how: &Conversion, convert_pdfa: impl Fn(&[u8], &str) -> Result<Vec<u8>, String>) -> PdfJob {
    let info =pdf_pdfa::ReduceOptions { producer: Some(PRODUCER.into()), creator: Some(CREATOR.into()), title: Some(pdf_title), retitle: None };
    match pdf_pdfa::reduce(&job.bytes, &info) {
        Ok(reduced) => job.bytes = reduced.bytes,
        // The converter's PDF is still good; it only lacks our information.
        Err(e) => tracing::warn!("vprinter: document information not set: {e}"),
    }
    if let Some(level) = how.pdfa {
        match convert_pdfa(&job.bytes, level) {
            Ok(bytes) => job.bytes = bytes,
            // The plain PDF is still delivered.
            Err(e) => job.pdfa_error = Some(e),
        }
    }
    job
}

/// Convert the claimed job file `work` and write the result into `out_dir`,
/// named after the job (see `output_stem`). Returns the job and the file
/// written. On failure the job file stays in the spool directory under a
/// `failed-` name; `Err(None)` means there was no job at all.
fn finish_job(work: &Path, out_dir: &Path, job_name: Option<&str>, how: &Conversion, convert_pdfa: impl Fn(&[u8], &str) -> Result<Vec<u8>, String>, now: DateTime) -> Result<(PdfJob, PathBuf), Option<Failed>> {
    let keep_failed = |(reason, detail): (Failure, String)| {
        let name = work.file_name().and_then(|n| n.to_str()).unwrap_or("job.ps.work");
        let dead = work.with_file_name(format!("failed-{}", name.trim_end_matches(".work")));
        let kept = std::fs::rename(work, &dead).is_ok().then_some(dead);
        Some(Failed { reason, detail, kept })
    };
    let len = std::fs::metadata(work).map_err(|e| keep_failed((Failure::Unreadable, e.to_string())))?.len();
    if len == 0 {
        // A cancelled job leaves an empty port file: nothing to report.
        let _ = std::fs::remove_file(work);
        return Err(None);
    }
    let job = convert_job(work, job_name, &fallback_stem(now), how, convert_pdfa).map_err(keep_failed)?;
    let out_pdf = create_output(out_dir, &output_stem(job.title.as_deref(), now)).map_err(|e| keep_failed((Failure::NotWritten, format!("{}: {e}", out_dir.display()))))?;
    if let Err(e) = std::fs::write(&out_pdf, &job.bytes) {
        let _ = std::fs::remove_file(&out_pdf);
        return Err(keep_failed((Failure::NotWritten, format!("{}: {e}", out_pdf.display()))));
    }
    let _ = std::fs::remove_file(work);
    Ok((job, out_pdf))
}

/// Worker for one claimed job.
fn process_job(app: &AppHandle, work: &Path, job_name: Option<String>) {
    // One job at a time: claiming must not wait for a job in work, but the
    // jobs themselves have no reason to compete (and the PDF/A converter's
    // fallback renderer is not made for it).
    static ONE_JOB: Mutex<()> = Mutex::new(());
    let _guard = ONE_JOB.lock().unwrap_or_else(|e| e.into_inner());
    let level = pdfa_default();
    let gs = crate::find_ghostscript();
    // PDF/A by Ghostscript itself only when it is the PDF/A converter chosen.
    let gs_pdfa = level.as_deref().filter(|_| crate::pdfa::engine() == crate::pdfa::PdfaEngine::Ghostscript).and_then(|l| crate::pdfa_flags_for(l).ok()).map(|(val, _)| val);
    let how = Conversion { converter: converter(), ghostscript: gs.as_deref(), fonts: Some(system_fonts()), pdfa: level.as_deref(), gs_pdfa };
    let t = std::time::Instant::now();
    let convert_pdfa = |bytes: &[u8], level: &str| crate::pdfa::convert_builtin(bytes, level, None).map(|(b, _)| b);
    match finish_job(work, &output_dir(), job_name.as_deref(), &how, convert_pdfa, local_now()) {
        Ok((job, out_pdf)) => {
            if let Some(why) = &job.fell_back {
                tracing::warn!("vprinter: built-in converter failed, Ghostscript used: {why}");
            }
            for w in &job.warnings {
                tracing::info!("vprinter: {w}");
            }
            if let Some(e) = &job.pdfa_error {
                tracing::warn!("vprinter: PDF/A conversion failed: {e}");
            }
            tracing::info!("vprinter: job {:?} → {} by {} in {:?}", job.title, out_pdf.display(), job.by.id(), t.elapsed());
            let _ = app.emit("print-job-ready", PrintJobReady { path: out_pdf.to_string_lossy().to_string() });
        }
        Err(None) => {}
        Err(Some(f)) => {
            let kept = f.kept.as_ref().map(|p| p.display().to_string());
            tracing::warn!("vprinter: print job could not be processed ({:?}): {}; job file kept: {}", f.reason, f.detail, kept.as_deref().unwrap_or("no"));
            let _ = app.emit("print-job-failed", PrintJobFailed { reason: f.reason, kept });
        }
    }
}

#[tauri::command]
pub async fn virtual_printer_status() -> VirtualPrinterInfo {
    let supported = cfg!(target_os = "windows");
    let state = if supported { printer_state().await.unwrap_or_default() } else { PrinterState::default() };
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
        installed: state.installed,
        printer_name: PRINTER_NAME.to_string(),
        port_path: port_path().to_string_lossy().to_string(),
        output_dir: output_dir().to_string_lossy().to_string(),
        ghostscript_available: gs_ok,
        ghostscript_version: gs_ver,
        supported,
        converter: converter().id().to_string(),
        needs_repair: state.installed && !state.is_ours(&port_path()),
        driver: state.driver.clone(),
        driver_package: DRIVER_PACKAGE,
    }
}

/// Install the printer, or repair one that is on another driver or port.
#[tauri::command]
pub async fn install_virtual_printer() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        install_with_setup_script().await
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
        // The spooler, and the listener for job names in this app, let go
        // of the port a moment after the printer is gone. The second port
        // was left behind by the test builds 1.4.90.
        let script = format!(
            "Remove-Printer -Name '{name}' -ErrorAction SilentlyContinue; \
             foreach ($i in 1..5) {{ Remove-PrinterPort -Name '{port}' -ErrorAction SilentlyContinue; \
             if (-not (Get-PrinterPort -Name '{port}' -ErrorAction SilentlyContinue)) {{ break }}; Start-Sleep -Seconds 1 }}; \
             Remove-PrinterPort -Name '{old_port}' -ErrorAction SilentlyContinue",
            port = quoted(port_path()),
            old_port = quoted(port_path().with_extension("pdf")),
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

/// What the spooler knows about our printer.
#[derive(Debug, Default, PartialEq, Eq)]
struct PrinterState {
    installed: bool,
    /// Driver and port of the installed printer.
    driver: Option<String>,
    port: Option<String>,
}

impl PrinterState {
    /// On one of our drivers (ours or the class driver it falls back to)
    /// and the port `port`.
    fn is_ours(&self, port: &Path) -> bool {
        matches!(self.driver.as_deref(), Some(PS_DRIVER | DOCURA_DRIVER)) && self.port.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(&port.to_string_lossy()))
    }
}

/// PowerShell that prints `installed|driver|port` for `printer`.
fn printer_state_script(printer: &str) -> String {
    format!(
        "$p = Get-Printer -Name '{printer}' -ErrorAction SilentlyContinue; \
         '{{0}}|{{1}}|{{2}}' -f [bool]$p, $p.DriverName, $p.PortName",
        printer = printer.replace('\'', "''"),
    )
}

fn parse_printer_state(out: &str) -> PrinterState {
    let mut parts = out.trim().split('|');
    let installed = parts.next() == Some("True");
    let mut field = || parts.next().map(str::trim).filter(|d| installed && !d.is_empty()).map(str::to_string);
    let driver = field();
    let port = field();
    PrinterState { installed, driver, port }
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

/// The driver package next to the setup script (the installer puts it in
/// `printer-driver` of the program directory; a development build uses
/// `target/printer-driver` from scripts/build-printer-driver.ps1).
fn driver_package_dir(script: &Path) -> Option<PathBuf> {
    let dir = script.parent()?.join("printer-driver");
    if dir.join("docurapdf.inf").is_file() {
        return Some(dir);
    }
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/printer-driver");
    (cfg!(debug_assertions) && built.join("docurapdf.inf").is_file()).then_some(built)
}

/// Arguments for powershell.exe to run the setup script `script`, with the
/// driver package `package` if there is one.
fn setup_script_args(script: &Path, action: &str, package: Option<&Path>) -> Vec<String> {
    let mut args: Vec<String> = ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"].iter().map(|s| s.to_string()).collect();
    args.push(script.to_string_lossy().to_string());
    args.extend(["-Action", action].iter().map(|s| s.to_string()));
    if let Some(dir) = package {
        args.push("-DriverPackage".to_string());
        args.push(dir.to_string_lossy().to_string());
    }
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

/// Install the printer, or move an installed one to our driver and port,
/// with the setup script (elevated).
#[cfg(target_os = "windows")]
async fn install_with_setup_script() -> Result<(), String> {
    let script = setup_script_path().ok_or("printer-setup.ps1 is missing in the program directory; run the Docura PDF installer again")?;
    std::fs::create_dir_all(output_dir()).map_err(|e| e.to_string())?;
    let package = if DRIVER_PACKAGE { driver_package_dir(&script) } else { None };
    let launcher = elevated_launcher(&setup_script_args(&script, "Install", package.as_deref()));
    let failed = run_powershell_capture(&launcher).await.err();
    let state = printer_state().await.unwrap_or_default();
    if state.is_ours(&port_path()) {
        return Ok(());
    }
    Err(setup_error(failed.as_deref()))
}

/// Why the setup script did not leave the printer in place.
fn setup_error(launcher_error: Option<&str>) -> String {
    let log = spool_dir().with_file_name("printer-setup.log");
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
        assert!(script.contains(&format!("$DriverName  = '{PS_DRIVER}'")));
        // Our driver package (#31): same name everywhere, and installer and
        // app switch it on together.
        assert!(script.contains(&format!("$OwnDriver   = '{DOCURA_DRIVER}'")));
        assert!(include_str!("../printer-driver/docurapdf.inf").contains(&format!("\"{DOCURA_DRIVER}\" = DOCURA_PDF,")));
        assert!(hooks.contains(&format!("!define DOCURA_PRINTER_DRIVER_PACKAGE {}", u8::from(DRIVER_PACKAGE))));
        assert!(hooks.contains("-DriverPackage \"$INSTDIR\\printer-driver\""));

        let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
        let spool = spool_dir();
        let base = name(spool.parent().unwrap());
        assert!(script.contains(&format!("[string] $BaseDir = (Join-Path $env:ProgramData '{base}')")));
        assert!(script.contains(&format!("Join-Path $BaseDir '{}'", name(&spool))));
        assert!(script.contains(&format!("$PortPath    = Join-Path $SpoolDir '{}'", name(&port_path()))));
        assert!(is_port_file(&port_path()) && !is_port_file(Path::new("job-1.ps.work")) && is_port_file(Path::new("DOCURA-SPOOL.PS")));
        // One route: the script takes no mode, and nothing turns Windows
        // features on.
        assert!(!script.contains("$Mode") && !hooks.contains("-Mode"));
        assert!(!script.to_lowercase().contains("dism") && !script.contains("Enable-"));
        // "Microsoft Print To PDF" only as what a test build left behind.
        assert!(script.contains("$OldPdfDriver = 'Microsoft Print To PDF'") && script.contains("Migration:"));
        assert!(!hooks.contains("Print To PDF\"") && !hooks.contains("Print to PDF'"));
        // Nothing asks for Ghostscript at install time.
        assert!(!hooks.to_lowercase().contains("ghostscript.com") && !hooks.contains("DocuraOfferGhostscript"));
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

    fn info_text(pdf: &[u8], key: &[u8]) -> Option<String> {
        let doc = lopdf::Document::load_mem(pdf).unwrap();
        let info = doc.get_dictionary(doc.trailer.get(b"Info").ok()?.as_reference().ok()?).ok()?;
        lopdf::decode_text_string(info.get(key).ok()?).ok()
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
        for nothing in ["", "   ", "Print Document", "Microsoft Word - ", "Microsoft Word - Dokument", "Unbenannt", "MSxpsPS"] {
            assert_eq!(title_from_job_name(nothing), None, "{nothing:?}");
            assert_eq!(document_title(nothing), None, "{nothing:?}");
        }
        // The title of the PDF has no file extension; other dots stay.
        assert_eq!(document_title("Microsoft Word - Rechnung 4711.docx").as_deref(), Some("Rechnung 4711"));
        assert_eq!(document_title("Microsoft Excel - Umsatz.XLSX").as_deref(), Some("Umsatz"));
        assert_eq!(document_title("Handbuch.pdf").as_deref(), Some("Handbuch"));
        assert_eq!(document_title("Plan Rev. 3").as_deref(), Some("Plan Rev. 3"));
        assert_eq!(document_title("Bericht.v2.docx").as_deref(), Some("Bericht.v2"));
        assert_eq!(document_title(".docx").as_deref(), Some(".docx"));
        assert_eq!(document_title("Angebot: 12/2026.docx").as_deref(), Some("Angebot: 12/2026"), "the title keeps what file names cannot");
        // The %%Title of a job.
        assert_eq!(ps_title(b"%!PS-Adobe-3.0\r\n%%Title: MSxpsPS\r\n%%Creator: x\r\n").as_deref(), Some("MSxpsPS"));
        assert_eq!(ps_title(b"%!PS\n%%Title: (Angebot 7)\n").as_deref(), Some("Angebot 7"));
        assert_eq!(ps_title(b"%!PS\n%%Title:   \n"), None);
        assert_eq!(ps_title(b"%!PS\nshowpage\n"), None);
    }

    #[test]
    fn port_files_are_claimed_once_the_spooler_lets_go() {
        let spool = temp_dir("claim");
        let port = spool.join(PORT_FILE);
        assert_eq!(claim_job(&port, &spool), Claim::Nothing);
        std::fs::write(&port, b"job one").unwrap();
        #[cfg(windows)]
        {
            // The spooler writes: the file is open and not shared for deletion.
            use std::os::windows::fs::OpenOptionsExt;
            let writing = std::fs::OpenOptions::new().write(true).share_mode(1).open(&port).unwrap();
            assert_eq!(claim_job(&port, &spool), Claim::Busy);
            assert!(port.exists());
            drop(writing);
        }
        let Claim::Taken(first) = claim_job(&port, &spool) else { panic!("not taken") };
        assert_eq!(std::fs::read(&first).unwrap(), b"job one");
        assert!(!port.exists() && first.parent() == Some(spool.as_path()));
        assert!(first.to_string_lossy().ends_with(".ps.work"));
        // The next job gets a file of its own.
        std::fs::write(&port, b"job two").unwrap();
        let Claim::Taken(second) = claim_job(&port, &spool) else { panic!("not taken") };
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&second).unwrap(), b"job two");
        assert_eq!(claim_job(&port, &spool), Claim::Nothing);
        std::fs::remove_dir_all(&spool).unwrap();
    }

    /// A one-page job with text in Helvetica-like shapes is not needed: any
    /// PostScript both converters accept does. Shows a rectangle.
    const JOB: &[u8] = b"%!PS-Adobe-3.0\n%%Title: from the job\n<< /PageSize [595 842] >> setpagedevice\n0.2 setgray 100 600 200 100 rectfill showpage\n%%EOF\n";
    /// PostScript the built-in converter does not support (smooth shading).
    const UNSUPPORTED_JOB: &[u8] = b"%!PS-Adobe-3.0\n<< /PageSize [595 842] >> setpagedevice\n<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> shfill showpage\n%%EOF\n";

    fn how(converter: Converter, ghostscript: Option<&str>) -> Conversion<'_> {
        Conversion { converter, ghostscript, fonts: None, pdfa: None, gs_pdfa: None }
    }

    fn pages(pdf: &[u8]) -> usize {
        lopdf::Document::load_mem(pdf).unwrap().get_pages().len()
    }

    #[test]
    fn xps_jobs_from_the_free_size_driver() {
        // The driver with free paper sizes (#50) writes XPS to the same port.
        let dir = temp_dir("xps");
        let work = dir.join("job-2.ps.work");
        std::fs::write(&work, include_bytes!("../testdata/xps-job.xps")).unwrap();
        let size_mm = |pdf: &[u8]| {
            let doc = lopdf::Document::load_mem(pdf).unwrap();
            let page = doc.page_iter().next().unwrap();
            let mb = doc.get_dictionary(page).unwrap().get(b"MediaBox").unwrap().as_array().unwrap().clone();
            let f = |o: &lopdf::Object| o.as_float().map(|v| v as f64).or_else(|_| o.as_i64().map(|v| v as f64)).unwrap();
            ((f(&mb[2]) / 72.0 * 25.4).round() as i64, (f(&mb[3]) / 72.0 * 25.4).round() as i64)
        };
        // Whatever converter is chosen, and even with Ghostscript "installed":
        // only the built-in converter reads XPS.
        for h in [how(Converter::Builtin, None), how(Converter::Ghostscript, Some("C:\\no\\gswin64c.exe"))] {
            let job = convert_job(&work, Some("Microsoft Word - Plan.docx"), "Docura PDF 2026-12-15 10.00.00", &h, no_pdfa).unwrap();
            assert_eq!((job.by, job.fell_back.as_deref(), job.pdfa_error.as_deref()), (Converter::Builtin, None, None));
            assert_eq!(size_mm(&job.bytes), (500, 300), "the free size of the page");
            assert_eq!(info_text(&job.bytes, b"Title").as_deref(), Some("Plan"));
            assert_eq!(info_text(&job.bytes, b"Producer").as_deref(), Some(PRODUCER));
        }
        // Without a job name: the title of the document.
        let job = convert_job(&work, None, "Docura PDF 2026-12-15 10.00.00", &how(Converter::Builtin, None), no_pdfa).unwrap();
        assert_eq!(info_text(&job.bytes, b"Title").as_deref(), Some("Angebot XPS"));
        // PDF/A works on it like on any job.
        let convert = |bytes: &[u8], level: &str| crate::pdfa::convert_builtin(bytes, level, None).map(|(b, _)| b);
        let mut h = how(Converter::Builtin, None);
        h.pdfa = Some("2b");
        let job = convert_job(&work, Some("Angebot"), "x", &h, convert).unwrap();
        assert!(job.pdfa_error.is_none() && String::from_utf8_lossy(&job.bytes).contains("<pdfaid:part>2</pdfaid:part>"));
        // A broken XPS job: no Ghostscript fallback, its own reason.
        let mut broken = include_bytes!("../testdata/xps-job.xps").to_vec();
        broken.truncate(broken.len() / 2);
        std::fs::write(&work, broken).unwrap();
        let (why, _) = convert_job(&work, None, "x", &how(Converter::Builtin, Some("C:\\no\\gswin64c.exe")), no_pdfa).unwrap_err();
        assert_eq!(why, Failure::Xps);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jobs_are_converted_by_the_builtin_converter() {
        let dir = temp_dir("convert");
        let work = dir.join("job-1.ps.work");
        std::fs::write(&work, JOB).unwrap();
        // Chosen; and chosen Ghostscript that is not installed.
        for h in [how(Converter::Builtin, None), how(Converter::Ghostscript, None)] {
            let job = convert_job(&work, Some("Microsoft Word - Rechnung 4711.docx"), "Docura PDF 2026-11-29 08.05.09", &h, no_pdfa).unwrap();
            assert_eq!((job.by, job.fell_back.as_deref(), job.pdfa_error.as_deref()), (Converter::Builtin, None, None));
            assert_eq!(pages(&job.bytes), 1);
            assert_eq!(job.title.as_deref(), Some("Rechnung 4711"));
            assert_eq!(info_text(&job.bytes, b"Title").as_deref(), Some("Rechnung 4711"), "no file extension in the title");
            assert_eq!(info_text(&job.bytes, b"Producer").as_deref(), Some(PRODUCER));
            assert_eq!(info_text(&job.bytes, b"Creator").as_deref(), Some(CREATOR));
        }
        // Without a job name from the spooler the title of the job counts.
        let job = convert_job(&work, None, "Docura PDF 2026-11-29 08.05.09", &how(Converter::Builtin, None), no_pdfa).unwrap();
        assert_eq!(job.title, None);
        assert_eq!(info_text(&job.bytes, b"Title").as_deref(), Some("from the job"));
        // A job name that says nothing is no title.
        let job = convert_job(&work, Some("Print Document"), "Docura PDF 2026-11-29 08.05.09", &how(Converter::Builtin, None), no_pdfa).unwrap();
        assert_eq!(job.title, None);
        // The driver's %%Title says nothing: the title is the name of the file.
        let driver_job = String::from_utf8_lossy(JOB).replace("%%Title: from the job", "%%Title: MSxpsPS");
        std::fs::write(&work, driver_job).unwrap();
        let job = convert_job(&work, None, "Docura PDF 2026-11-29 08.05.09", &how(Converter::Builtin, None), no_pdfa).unwrap();
        assert_eq!(info_text(&job.bytes, b"Title").as_deref(), Some("Docura PDF 2026-11-29 08.05.09"));
        std::fs::write(&work, JOB).unwrap();

        // PDF/A with the built-in PDF/A converter.
        let convert = |bytes: &[u8], level: &str| crate::pdfa::convert_builtin(bytes, level, None).map(|(b, _)| b);
        let mut h = how(Converter::Builtin, None);
        h.pdfa = Some("2b");
        let job = convert_job(&work, Some("Angebot"), "Docura PDF 2026-11-29 08.05.09", &h, convert).unwrap();
        let text = String::from_utf8_lossy(&job.bytes).to_string();
        assert!(job.pdfa_error.is_none() && text.contains("<pdfaid:part>2</pdfaid:part>") && text.contains("Angebot"));
        // A failed PDF/A conversion still delivers the plain PDF.
        let job = convert_job(&work, None, "Docura PDF 2026-11-29 08.05.09", &h, |_, _| Err("no".into())).unwrap();
        assert_eq!(job.pdfa_error.as_deref(), Some("no"));
        assert!(!String::from_utf8_lossy(&job.bytes).contains("pdfaid"));

        // What the built-in converter cannot do, without Ghostscript: a
        // clear error.
        std::fs::write(&work, UNSUPPORTED_JOB).unwrap();
        let (why, e) = convert_job(&work, None, "Docura PDF 2026-11-29 08.05.09", &how(Converter::Builtin, None), no_pdfa).unwrap_err();
        assert!(e.contains("shfill") && e.contains("Ghostscript, the other converter, is not installed"), "{e}");
        assert_eq!(why, Failure::BuiltinWithoutGhostscript);
        // Ghostscript named but not runnable: both reasons.
        let (why, e) = convert_job(&work, None, "Docura PDF 2026-11-29 08.05.09", &how(Converter::Builtin, Some("no-such-ghostscript.exe")), no_pdfa).unwrap_err();
        assert!(e.contains("shfill") && e.contains("neither could Ghostscript") && e.contains("could not be started"), "{e}");
        assert_eq!(why, Failure::Both);
        // Ghostscript chosen and not runnable.
        let (why, _) = convert_job(&work, None, "Docura PDF 2026-11-29 08.05.09", &how(Converter::Ghostscript, Some("no-such-ghostscript.exe")), no_pdfa).unwrap_err();
        assert_eq!(why, Failure::Ghostscript);
        // Not PostScript at all.
        std::fs::write(&work, b"\x00\x01\x02 junk").unwrap();
        assert!(convert_job(&work, None, "Docura PDF 2026-11-29 08.05.09", &how(Converter::Builtin, None), no_pdfa).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Needs Ghostscript; without it there is no second converter to test.
    #[test]
    fn ghostscript_is_the_other_converter_and_the_fallback() {
        let Some(gs) = crate::find_ghostscript() else {
            eprintln!("skipped: Ghostscript is not installed");
            return;
        };
        let dir = temp_dir("gs");
        let work = dir.join("job-1.ps.work");
        std::fs::write(&work, JOB).unwrap();
        // Chosen.
        let job = convert_job(&work, Some("Angebot"), "Docura PDF 2026-11-29 08.05.09", &how(Converter::Ghostscript, Some(&gs)), no_pdfa).unwrap();
        assert_eq!((job.by, job.fell_back.as_deref()), (Converter::Ghostscript, None));
        assert_eq!(pages(&job.bytes), 1);
        assert_eq!(info_text(&job.bytes, b"Title").as_deref(), Some("Angebot"));
        assert_eq!(info_text(&job.bytes, b"Producer").as_deref(), Some(PRODUCER));
        // The built-in converter chosen: Ghostscript is not touched.
        let job = convert_job(&work, None, "Docura PDF 2026-11-29 08.05.09", &how(Converter::Builtin, Some(&gs)), no_pdfa).unwrap();
        assert_eq!((job.by, job.fell_back.as_deref()), (Converter::Builtin, None));
        // … unless the job is beyond it: then Ghostscript converts it.
        std::fs::write(&work, UNSUPPORTED_JOB).unwrap();
        let job = convert_job(&work, Some("Verlauf"), "Docura PDF 2026-11-29 08.05.09", &how(Converter::Builtin, Some(&gs)), no_pdfa).unwrap();
        assert_eq!(job.by, Converter::Ghostscript);
        assert!(job.fell_back.as_deref().is_some_and(|w| w.contains("shfill")), "{:?}", job.fell_back);
        assert_eq!(pages(&job.bytes), 1);
        assert_eq!(info_text(&job.bytes, b"Title").as_deref(), Some("Verlauf"));
        // PDF/A written by Ghostscript itself when it is the PDF/A converter.
        std::fs::write(&work, JOB).unwrap();
        let mut h = how(Converter::Ghostscript, Some(&gs));
        (h.pdfa, h.gs_pdfa) = (Some("2b"), Some("2"));
        let job = convert_job(&work, None, "Docura PDF 2026-11-29 08.05.09", &h, no_pdfa).unwrap();
        assert!(String::from_utf8_lossy(&job.bytes).contains("pdfaid:part"));
        // A job neither can read is an error, not a broken PDF.
        std::fs::write(&work, b"%!PS\n(unbalanced").unwrap();
        for c in [Converter::Builtin, Converter::Ghostscript] {
            assert!(convert_job(&work, None, "Docura PDF 2026-11-29 08.05.09", &how(c, Some(&gs)), no_pdfa).is_err(), "{c:?}");
        }
        assert!(!work.with_extension("gs.pdf").exists(), "no temporary file stays");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn job_files_end_up_in_the_output_folder_or_stay_as_failed() {
        let spool = temp_dir("finish");
        let out_dir = spool.join("out").join("Docura PDF");
        let h = how(Converter::Builtin, None);
        // A good job: written, job file gone.
        let work = spool.join("job-1.ps.work");
        std::fs::write(&work, JOB).unwrap();
        let (job, out) = finish_job(&work, &out_dir, Some("Angebot"), &h, no_pdfa, NOW).unwrap();
        assert_eq!(out, out_dir.join("Angebot.pdf"), "named after the job");
        assert_eq!(std::fs::read(&out).unwrap(), job.bytes);
        assert_eq!(job.title.as_deref(), Some("Angebot"));
        assert!(!work.exists());
        // The same job name again: a counter, the first file stays.
        for n in [2, 3] {
            std::fs::write(&work, JOB).unwrap();
            let (_, again) = finish_job(&work, &out_dir, Some("Microsoft Word - Angebot.docx"), &h, no_pdfa, NOW).unwrap();
            assert_eq!(again, out_dir.join(format!("Angebot ({n}).pdf")));
        }
        assert_eq!(std::fs::read(&out).unwrap(), job.bytes);
        // No job name, or one that says nothing: named after the time.
        std::fs::write(&work, JOB).unwrap();
        let (_, timed) = finish_job(&work, &out_dir, Some("Print Document"), &h, no_pdfa, NOW).unwrap();
        assert_eq!(timed, out_dir.join("Docura PDF 2026-11-29 08.05.09.pdf"));
        std::fs::write(&work, JOB).unwrap();
        let (_, timed) = finish_job(&work, &out_dir, None, &h, no_pdfa, NOW).unwrap();
        assert_eq!(timed, out_dir.join("Docura PDF 2026-11-29 08.05.09 (2).pdf"));
        // A cancelled job: empty file, silently removed.
        let files = || std::fs::read_dir(&out_dir).unwrap().count();
        let before = files();
        let work = spool.join("job-2.ps.work");
        std::fs::write(&work, b"").unwrap();
        assert!(finish_job(&work, &out_dir, None, &h, no_pdfa, NOW).unwrap_err().is_none());
        assert!(!work.exists());
        // A job that cannot be converted: kept for a look, nothing in the
        // output folder.
        let work = spool.join("job-3.ps.work");
        std::fs::write(&work, UNSUPPORTED_JOB).unwrap();
        let e = finish_job(&work, &out_dir, None, &h, no_pdfa, NOW).unwrap_err().unwrap();
        assert!(e.detail.contains("shfill"), "{e:?}");
        assert_eq!(e.reason, Failure::BuiltinWithoutGhostscript);
        assert_eq!(e.kept.as_deref(), Some(spool.join("failed-job-3.ps").as_path()), "the message can say where the job is");
        assert!(!work.exists() && spool.join("failed-job-3.ps").exists());
        assert_eq!(std::fs::read(spool.join("failed-job-3.ps")).unwrap(), UNSUPPORTED_JOB);
        // No job file at all.
        let e = finish_job(&spool.join("job-4.ps.work"), &out_dir, None, &h, no_pdfa, NOW).unwrap_err().unwrap();
        assert_eq!((e.reason, e.kept), (Failure::Unreadable, None));
        assert_eq!(files(), before, "failed jobs leave nothing in the output folder");
        // The output folder cannot be created (a file is in the way).
        std::fs::write(spool.join("blocked"), b"").unwrap();
        std::fs::write(&work, JOB).unwrap();
        let e = finish_job(&work, &spool.join("blocked"), None, &h, no_pdfa, NOW).unwrap_err().unwrap();
        assert_eq!(e.reason, Failure::NotWritten);
        // The payload for the UI: the reason as a word, and the path.
        let json = serde_json::to_string(&PrintJobFailed { reason: e.reason, kept: e.kept.map(|p| p.display().to_string()) }).unwrap();
        assert!(json.starts_with(r#"{"reason":"not_written","kept":""#), "{json}");
        assert!(spool.join("failed-job-3.ps").exists());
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
        let port = Path::new(r"C:\ProgramData\DocuraPDF\spool\docura-spool.ps");
        let ours = parse_printer_state("True|Microsoft PS Class Driver|C:\\ProgramData\\DocuraPDF\\spool\\docura-spool.ps\r\n");
        assert_eq!(ours, PrinterState { installed: true, driver: Some(PS_DRIVER.into()), port: Some(port.to_string_lossy().into()) });
        assert!(ours.is_ours(port));
        // The printer of a test build 1.4.90, and one on a foreign port.
        let test_build = parse_printer_state("True|Microsoft Print To PDF|C:\\ProgramData\\DocuraPDF\\spool\\docura-spool.pdf");
        assert!(test_build.installed && !test_build.is_ours(port));
        assert!(!parse_printer_state("True|Microsoft PS Class Driver|PORTPROMPT:").is_ours(port));
        assert_eq!(parse_printer_state("False||"), PrinterState::default());
        assert_eq!(parse_printer_state(""), PrinterState::default());
        assert!(!PrinterState::default().is_ours(port));
        let script = printer_state_script("It's");
        assert!(script.contains("Get-Printer -Name 'It''s'") && script.contains("'{0}|{1}|{2}' -f"), "{script}");

        // Our own driver counts as ours too; a foreign one does not.
        let own = parse_printer_state(r"True|Docura PDF Driver|C:\ProgramData\DocuraPDF\spool\docura-spool.ps");
        assert!(own.is_ours(port) && own.driver.as_deref() == Some(DOCURA_DRIVER));
        assert!(!parse_printer_state(r"True|Docura PDF Driver X|C:\ProgramData\DocuraPDF\spool\docura-spool.ps").is_ours(port));

        let args = setup_script_args(Path::new(r"C:\Program Files\Docura PDF\printer-setup.ps1"), "Install", None);
        assert_eq!(&args[4..], ["-File", r"C:\Program Files\Docura PDF\printer-setup.ps1", "-Action", "Install"]);
        let with_package = setup_script_args(Path::new(r"C:\Program Files\Docura PDF\printer-setup.ps1"), "Install", Some(Path::new(r"C:\Program Files\Docura PDF\printer-driver")));
        assert_eq!(&with_package[8..], ["-DriverPackage", r"C:\Program Files\Docura PDF\printer-driver"]);
        let launcher = elevated_launcher(&args);
        assert!(launcher.contains(r#"'"C:\Program Files\Docura PDF\printer-setup.ps1"','"-Action"','"Install"'"#), "{launcher}");
        assert!(launcher.contains("-Verb RunAs") && launcher.contains("exit 1"));
        assert!(elevated_launcher(&["a'b".to_string()]).contains(r#"'"a''b"'"#));
        // In the source tree of a debug build the script is found.
        assert_eq!(setup_script_path().is_some(), cfg!(debug_assertions));

        // Why a setup did not work.
        assert!(setup_error(Some("")).contains("declined"));
        assert!(setup_error(Some("Write-Error: exit=1")).contains("printer-setup.log"));
        assert!(setup_error(None).contains("printer-setup.log"));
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

    /// A queue with our driver under a test name, with its own directory;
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

        /// A queue that does not exist yet.
        fn new(tag: &str) -> TestQueue {
            TestQueue { name: format!("Docura Test {tag}{}", std::process::id()), base: temp_dir(tag), default_printer: default_printer() }
        }

        fn install(tag: &str) -> TestQueue {
            let q = Self::new(tag);
            powershell(&Self::setup_script(), &["-Action", "Install", "-PrinterName", &q.name, "-BaseDir", &q.base.to_string_lossy()]);
            q
        }

        fn spool(&self) -> PathBuf {
            self.base.join("spool")
        }

        /// Print the test page (`pages` 0: three pages A4, A3 landscape, A0)
        /// and put the default printer back right after.
        fn print(&self, job: &str, pages: u32) {
            let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join("print-testpage.ps1");
            powershell(&script, &["-Printer", &self.name, "-JobName", job, "-Pages", &pages.to_string()]);
        }

        /// Take `count` jobs off the port, the way the watcher does, each
        /// with the name noted for it.
        fn claim(&self, count: usize) -> Vec<(PathBuf, Option<String>)> {
            let (port, spool) = (self.spool().join(PORT_FILE), self.spool());
            let start = std::time::Instant::now();
            let mut jobs = Vec::new();
            while jobs.len() < count {
                assert!(start.elapsed() < Duration::from_secs(120), "only {} of {count} jobs arrived", jobs.len());
                match claim_job(&port, &spool) {
                    Claim::Taken(work) => jobs.push((work, crate::jobnames::take())),
                    _ => std::thread::sleep(CLAIM_INTERVAL),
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

    #[cfg(windows)]
    fn page_sizes_mm(pdf: &[u8]) -> Vec<(i64, i64)> {
        let doc = lopdf::Document::load_mem(pdf).unwrap();
        doc.page_iter()
            .map(|p| {
                let d = doc.get_dictionary(p).unwrap();
                let b = d.get(b"MediaBox").unwrap().as_array().unwrap();
                let side = |i: usize| (b[i].as_float().unwrap() as f64 * 25.4 / 72.0).round() as i64;
                (side(2), side(3))
            })
            .collect()
    }

    /// The whole way against the real spooler: a queue with the PostScript
    /// driver on a port of ours, GDI print jobs, job names from the queue,
    /// claiming and converting as in the app, with both converters.
    ///
    /// Adds a printer to this computer for the time of the test (no admin
    /// rights needed), so it only runs when asked to:
    /// `DOCURA_PRINTER_E2E=1 cargo test -p desktop-tauri --lib e2e_ -- --test-threads=1`
    #[cfg(windows)]
    #[test]
    fn e2e_print_to_a_test_queue() {
        if std::env::var("DOCURA_PRINTER_E2E").as_deref() != Ok("1") {
            eprintln!("skipped: set DOCURA_PRINTER_E2E=1 to print to a test queue");
            return;
        }
        let queue = TestQueue::install("P");
        crate::jobnames::start(queue.name.clone());
        // The listener opens the printer in its own thread.
        std::thread::sleep(Duration::from_secs(2));
        let out_dir = queue.base.join("out");
        let builtin = Conversion { converter: Converter::Builtin, ghostscript: None, fonts: Some(system_fonts()), pdfa: None, gs_pdfa: None };

        // One job of three pages. The class driver knows Letter and A4 only:
        // A3 and A0 arrive as A4 (larger formats need a driver package of
        // our own, issue #31).
        queue.print("Microsoft Word - Docura Testdruck", 0);
        let (work, name) = queue.claim(1).remove(0);
        assert_eq!(name.as_deref(), Some("Microsoft Word - Docura Testdruck"), "job name from the queue");
        let ps = std::fs::read(&work).unwrap();
        assert!(ps.windows(14).any(|w| w == b"%!PS-Adobe-3.0"));
        assert!(!String::from_utf8_lossy(&ps[..ps.len().min(4000)]).contains("Testdruck"), "the driver does not write the job name");
        let keep = queue.base.join("job.ps");
        std::fs::copy(&work, &keep).unwrap();
        let (job, out) = finish_job(&work, &out_dir, name.as_deref(), &builtin, no_pdfa, NOW).unwrap();
        assert_eq!((job.by, job.fell_back.as_deref()), (Converter::Builtin, None));
        assert_eq!(job.title.as_deref(), Some("Docura Testdruck"));
        assert_eq!(out, out_dir.join("Docura Testdruck.pdf"));
        assert!(job.warnings.is_empty(), "{:?}", job.warnings);
        let pdf = std::fs::read(&out).unwrap();
        assert_eq!(page_sizes_mm(&pdf).len(), 3);
        assert!(page_sizes_mm(&pdf).iter().all(|s| *s == (210, 297)), "{:?}", page_sizes_mm(&pdf));
        // Text is searchable: Arial is installed, so the converter finds
        // the characters of the glyphs.
        let doc = lopdf::Document::load_mem(&pdf).unwrap();
        for page in 1..=3 {
            let text = doc.extract_text(&[page]).unwrap();
            assert!(text.contains(&format!("Docura Seite {page} Arial Größe Übermut Straße € ‰ „Zitat“ →")), "page {page}: {text}");
            assert!(text.contains("The quick brown fox"), "page {page}: {text}");
        }
        assert_eq!(info_text(&pdf, b"Producer").as_deref(), Some(PRODUCER));
        assert_eq!(info_text(&pdf, b"Title").as_deref(), Some("Docura Testdruck"));

        // The same job as PDF/A.
        std::fs::copy(&keep, &work).unwrap();
        let convert = |bytes: &[u8], level: &str| crate::pdfa::convert_builtin(bytes, level, None).map(|(b, _)| b);
        let pdfa = Conversion { converter: Converter::Builtin, ghostscript: None, fonts: Some(system_fonts()), pdfa: Some("2b"), gs_pdfa: None };
        let job = convert_job(&work, name.as_deref(), "Docura PDF 2026-11-29 08.05.09", &pdfa, convert).unwrap();
        assert_eq!(job.pdfa_error, None);
        assert!(String::from_utf8_lossy(&job.bytes).contains("<pdfaid:part>2</pdfaid:part>"));
        assert!(lopdf::Document::load_mem(&job.bytes).unwrap().extract_text(&[1]).unwrap().contains("Größe"));

        // The same job with Ghostscript, when installed: same pages.
        if let Some(gs) = crate::find_ghostscript() {
            let with_gs = Conversion { converter: Converter::Ghostscript, ghostscript: Some(&gs), fonts: None, pdfa: None, gs_pdfa: None };
            let job = convert_job(&work, name.as_deref(), "Docura PDF 2026-11-29 08.05.09", &with_gs, no_pdfa).unwrap();
            assert_eq!(job.by, Converter::Ghostscript);
            assert_eq!(page_sizes_mm(&job.bytes), page_sizes_mm(&pdf));
        }
        std::fs::remove_file(&work).unwrap();

        // Three jobs sent at once: the spooler writes them one after the
        // other to the same port file; none may be lost or cut off, and
        // each gets its own name.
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
        for (work, name) in &jobs {
            let (job, out) = finish_job(work, &out_dir, name.as_deref(), &builtin, no_pdfa, NOW).unwrap();
            assert_eq!(lopdf::Document::load_mem(&job.bytes).unwrap().get_pages().len(), 2);
            // The name belongs to this file: the page says which job it is.
            let title = job.title.unwrap();
            assert_eq!(out.file_stem().unwrap().to_string_lossy(), title);
            titles.push(title);
        }
        titles.sort();
        assert_eq!(titles, ["Auftrag Drei", "Auftrag Eins", "Auftrag Zwei"]);
        assert_eq!(claim_job(&queue.spool().join(PORT_FILE), &queue.spool()), Claim::Nothing);

        // Nothing of the test stays behind.
        let (name, default) = (queue.name.clone(), queue.default_printer.clone());
        let base = queue.base.to_string_lossy().to_string();
        drop(queue);
        assert_eq!(powershell_command(&format!("[bool](Get-Printer -Name '{name}' -ErrorAction SilentlyContinue)")), "False");
        assert_eq!(powershell_command(&format!("@(Get-PrinterPort | Where-Object Name -like '{base}*').Count")), "0", "the port is gone although the app listened to the queue");
        assert_eq!(default_printer(), default);
    }

    /// The setup script against the real spooler, on a queue under a test
    /// name: new installation, repair, and the migration of a printer that a
    /// test build 1.4.90 put on "Microsoft Print To PDF".
    ///
    /// Adds a printer to this computer for the time of the test, so it only
    /// runs when asked to: `DOCURA_PRINTER_E2E=1 cargo test -p desktop-tauri --lib e2e_ -- --test-threads=1`
    #[cfg(windows)]
    #[test]
    fn e2e_setup_script_installs_repairs_and_migrates() {
        if std::env::var("DOCURA_PRINTER_E2E").as_deref() != Ok("1") {
            eprintln!("skipped: set DOCURA_PRINTER_E2E=1 to set up a test queue");
            return;
        }
        // Dropped at the end, also when an assertion fails: removes the queue.
        let queue = TestQueue::new("S");
        let base = queue.base.to_string_lossy().to_string();
        let run = |args: &[&str]| -> (i32, String) {
            let out = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
                .arg(TestQueue::setup_script())
                .args(["-PrinterName", &queue.name, "-BaseDir", &base])
                .args(args)
                .env_remove("PSModulePath")
                .output()
                .unwrap();
            (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).to_string())
        };
        // Driver and port file of the queue, "" when there is none.
        let state = || powershell_command(&format!("Get-Printer -Name '{}' -ErrorAction SilentlyContinue | ForEach-Object {{ $_.DriverName + '|' + (Split-Path $_.PortName -Leaf) }}", queue.name));
        let ports = || powershell_command(&format!("(Get-PrinterPort | Where-Object Name -like '{base}*' | ForEach-Object {{ Split-Path $_.Name -Leaf }} | Sort-Object) -join ','"));
        let ours = format!("{PS_DRIVER}|{PORT_FILE}");
        const OLD_DRIVER: &str = "Microsoft Print To PDF";
        const OLD_PORT: &str = "docura-spool.pdf";

        // A new installation.
        assert_eq!(run(&["-Action", "Install"]).0, 0);
        assert_eq!((state(), ports()), (ours.clone(), PORT_FILE.to_string()));
        // Again: nothing to do.
        let (code, log) = run(&["-Action", "Install"]);
        assert!(code == 0 && log.contains("already installed") && !log.contains("Migration"), "{log}");
        assert_eq!(run(&["-Action", "Uninstall"]).0, 0);
        assert_eq!((state(), ports()), (String::new(), String::new()));

        // Our driver package where Windows does not take it (#31), here an
        // unsigned development build: the class driver, the log says why,
        // and the setup does not fail.
        let package = queue.base.join("printer-driver");
        let built = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts/build-printer-driver.ps1"))
            .arg("-OutDir")
            .arg(&package)
            .env_remove("PSModulePath")
            .env_remove("DOCURA_SIGN_THUMBPRINT")
            .output()
            .unwrap();
        if built.status.success() {
            let (code, log) = run(&["-Action", "Install", "-DriverPackage", &package.to_string_lossy()]);
            assert_eq!(code, 0, "{log}");
            assert_eq!(state(), ours);
            assert!(log.contains(&format!("NOTE: '{DOCURA_DRIVER}' could not be installed: the driver package is not signed")), "{log}");
            assert!(log.contains(&format!("Result: printer '{}' uses '{PS_DRIVER}'", queue.name)), "{log}");
            assert_eq!(run(&["-Action", "Uninstall"]).0, 0);
            assert_eq!((state(), ports()), (String::new(), String::new()));
        } else {
            eprintln!("skipped the driver package: build-printer-driver.ps1 failed (Windows SDK missing?): {}", String::from_utf8_lossy(&built.stderr));
        }

        // The printer as a test build 1.4.90 left it: "Microsoft Print To
        // PDF" on the .pdf port, the route noted, a job not collected yet.
        let old_port = queue.spool().join(OLD_PORT);
        std::fs::create_dir_all(queue.spool()).unwrap();
        if powershell_command(&format!("[bool](Get-PrinterDriver -Name '{OLD_DRIVER}' -ErrorAction SilentlyContinue)")) != "True" {
            eprintln!("skipped the migration: the driver '{OLD_DRIVER}' is not on this computer");
            return;
        }
        powershell_command(&format!("Add-PrinterPort -Name '{}'; Add-Printer -Name '{}' -DriverName '{OLD_DRIVER}' -PortName '{}'", old_port.display(), queue.name, old_port.display()));
        std::fs::write(queue.base.join("route.txt"), "Pdf\r\n").unwrap();
        std::fs::write(&old_port, b"%PDF-1.7 a job of the old route").unwrap();
        assert_eq!((state(), ports()), (format!("{OLD_DRIVER}|{OLD_PORT}"), OLD_PORT.to_string()));

        // The update: same printer, back on the PostScript driver and the
        // .ps port; the .pdf port is gone, and the log says what happened.
        let (code, log) = run(&["-Action", "Install"]);
        assert_eq!(code, 0, "{log}");
        assert_eq!((state(), ports()), (ours.clone(), PORT_FILE.to_string()));
        assert!(log.contains("Migration: printer") && log.contains("is on 'Microsoft Print To PDF'"), "{log}");
        assert!(log.contains(&format!("switched to '{PS_DRIVER}'")) && log.contains("moved to") && log.contains(&format!("Removed port '{}'", old_port.display())), "{log}");
        assert!(!queue.base.join("route.txt").exists());
        assert!(old_port.exists(), "a job that was not collected is not deleted");
        let file = std::fs::read_to_string(queue.base.join("printer-setup.log")).unwrap();
        assert!(file.contains("Migration: printer") && file.contains("Removed port"), "{file}");
        // The migrated printer prints PostScript to the port the app watches.
        queue.print("Nach der Migration", 1);
        let (work, _) = queue.claim(1).remove(0);
        assert!(std::fs::read(&work).unwrap().windows(4).any(|w| w == b"%!PS"));
        let job = convert_job(&work, Some("Nach der Migration"), "Docura PDF 2026-11-29 08.05.09", &how(Converter::Builtin, None), no_pdfa).unwrap();
        assert_eq!(pages(&job.bytes), 1);
        // Once more: nothing left to migrate.
        let (code, log) = run(&["-Action", "Install"]);
        assert!(code == 0 && log.contains("already installed") && !log.contains("Migration"), "{log}");

        // A printer on our driver but a foreign port is repaired too.
        powershell_command(&format!("Set-Printer -Name '{}' -PortName 'PORTPROMPT:'", queue.name));
        let (code, log) = run(&["-Action", "Install"]);
        assert!(code == 0 && log.contains("was on port 'PORTPROMPT:'") && !log.contains("Migration"), "{log}");
        assert_eq!(state(), ours);

        // Uninstall removes the printer and its ports.
        assert_eq!(run(&["-Action", "Uninstall"]).0, 0);
        assert_eq!((state(), ports()), (String::new(), String::new()));
    }

    #[test]
    fn converter_setting() {
        // One test for the global: tests run in parallel.
        assert_eq!(converter(), DEFAULT_CONVERTER);
        assert_eq!(DEFAULT_CONVERTER, Converter::Builtin, "a new installation needs no Ghostscript");
        set_converter(Converter::Ghostscript);
        assert_eq!(converter().id(), "ghostscript");
        set_converter(DEFAULT_CONVERTER);
        for c in [Converter::Builtin, Converter::Ghostscript] {
            assert_eq!(Converter::parse(c.id()), Some(c));
        }
        assert_eq!(Converter::parse("pdf"), None, "the route setting of the test builds is not a converter");
    }
}
