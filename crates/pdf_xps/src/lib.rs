//! XPS in, PDF out.
//!
//! Converts the XPS documents the Windows spooler writes for the virtual
//! printer "Docura PDF" (driver with an empty filter pipeline, issue #50)
//! into PDF: every page in exactly the size the program asked for, text as
//! text (embedded fonts, searchable through the Unicode string of each
//! `Glyphs` element), vector graphics as vectors, JPEG images unchanged.
//! No platform APIs, no `unsafe`.
//!
//! XPS maps closely onto PDF: `FixedPage` → page, `Path` → path with fill
//! and stroke, `Glyphs` → text with an embedded TrueType font, brushes →
//! colours, shadings and images, `Opacity` → transparency. What this
//! converter does not implement is reported in [`Output::warnings`] and
//! approximated (there is no second converter for XPS to fall back to);
//! only a document it cannot read at all is an error.

mod font;
mod geom;
mod image;
mod package;
mod page;
mod writer;

use std::time::Duration;

/// Upper bounds that turn a hostile or broken job into an error instead of
/// a hang or an out-of-memory abort.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Bytes of all parts of the package after decompression.
    pub max_unpacked: u64,
    pub max_pages: usize,
    /// Depth of nested `Canvas` elements.
    pub max_depth: usize,
    pub max_time: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_unpacked: 4 << 30,
            max_pages: 100_000,
            max_depth: 256,
            max_time: Duration::from_secs(300),
        }
    }
}

#[derive(Clone, Default)]
pub struct Options {
    pub limits: Limits,
    /// Title for the document information when the job names none.
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum XpsError {
    /// Not an XPS package, or a part the document needs is missing or
    /// broken.
    Package(String),
    /// A bound of [`Limits`] was exceeded.
    Limit(String),
    /// The document has no page.
    NoPages,
    /// Writing the PDF failed.
    Output(String),
    /// A defect of the converter itself (a panic that was caught).
    Internal(String),
}

impl std::fmt::Display for XpsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            XpsError::Package(w) => write!(f, "cannot read the XPS document: {w}"),
            XpsError::Limit(w) => write!(f, "limit exceeded: {w}"),
            XpsError::NoPages => write!(f, "the job has no pages"),
            XpsError::Output(w) => write!(f, "cannot write the PDF: {w}"),
            XpsError::Internal(w) => write!(f, "internal error of the converter: {w}"),
        }
    }
}

impl std::error::Error for XpsError {}

#[derive(Debug, Clone)]
pub struct Output {
    pub pdf: Vec<u8>,
    pub pages: usize,
    /// Title from the core properties of the package, when it has one.
    pub title: Option<String>,
    /// Things the user may want to know (features drawn approximately …).
    pub warnings: Vec<String>,
}

/// Is this an XPS package (a ZIP file) rather than PostScript? The spool
/// file of the printer tells by its first bytes.
pub fn is_xps(data: &[u8]) -> bool {
    data.starts_with(b"PK\x03\x04")
}

/// Convert an XPS document to PDF.
///
/// Never panics: a defect of the converter comes back as
/// [`XpsError::Internal`], so that one bad job cannot take the caller down.
pub fn convert(input: &[u8], opts: &Options) -> Result<Output, XpsError> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert_inner(input, opts))) {
        Ok(r) => r,
        Err(p) => {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            Err(XpsError::Internal(msg))
        }
    }
}

fn convert_inner(input: &[u8], opts: &Options) -> Result<Output, XpsError> {
    let start = std::time::Instant::now();
    let pkg = package::Package::open(input, &opts.limits)?;
    let pages = pkg.pages()?;
    if pages.is_empty() {
        return Err(XpsError::NoPages);
    }
    if pages.len() > opts.limits.max_pages {
        return Err(XpsError::Limit(format!("{} pages", pages.len())));
    }
    let mut w = writer::Writer::new(&pkg);
    for name in &pages {
        if start.elapsed() > opts.limits.max_time {
            return Err(XpsError::Limit("time".into()));
        }
        page::render(&mut w, name, &opts.limits)?;
    }
    let title = opts.title.clone().or_else(|| pkg.title());
    w.finish(title)
}
