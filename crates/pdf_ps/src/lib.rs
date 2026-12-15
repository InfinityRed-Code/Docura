//! PostScript in, PDF out.
//!
//! A PostScript interpreter for print jobs that writes what the program
//! paints as PDF: text stays text (embedded fonts, searchable where the
//! original font can be identified), vector graphics stay vectors, JPEG
//! images pass through unchanged. No platform APIs, no `unsafe`.
//!
//! The interpreter covers the language (Level 2 operator set for control,
//! stacks, numbers, strings, arrays, dictionaries, graphics state, paths,
//! fonts, images) but not every feature of every producer. What it does not
//! support ends the conversion with [`PsError::Unsupported`], so that the
//! caller can fall back to another converter; it never guesses a page.

mod file;
pub mod fontsrc;
mod gfx;
mod image;
mod interp;
mod obj;
mod ops;
mod out;
mod scan;
mod text;
mod ttf;

use std::sync::Arc;
use std::time::Duration;

pub use fontsrc::{DirFonts, FontFile, FontSource};
pub use ttf::{build as build_truetype, gsub_rules, text_by_glyph};

/// Upper bounds that turn a hostile or broken job into an error instead of
/// a hang or an out-of-memory abort.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Objects executed.
    pub max_steps: u64,
    pub max_time: Duration,
    pub max_operands: usize,
    pub max_exec_depth: usize,
    pub max_dict_depth: usize,
    /// Depth of procedures called from inside operators (`cshow`, filters
    /// reading from procedures, pattern and glyph procedures).
    pub max_nested_calls: u32,
    pub max_gsave_depth: usize,
    /// Bytes of strings, arrays, dictionaries and decoded data created. The
    /// effective bound is at least 16 times the size of the job.
    pub max_alloc: u64,
    pub max_pages: usize,
    /// Fonts, images and patterns, each.
    pub max_resources: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_steps: 4_000_000_000,
            max_time: Duration::from_secs(300),
            max_operands: 500_000,
            max_exec_depth: 10_000,
            max_dict_depth: 256,
            max_nested_calls: 32,
            max_gsave_depth: 1_000,
            max_alloc: 2 << 30,
            max_pages: 100_000,
            max_resources: 100_000,
        }
    }
}

#[derive(Clone, Default)]
pub struct Options {
    pub limits: Limits,
    /// Where to look for the original of a font the job embeds without
    /// Unicode information. Without it such text is visible but cannot be
    /// searched or copied.
    pub fonts: Option<Arc<dyn FontSource>>,
    /// Title for the document information when the job names none.
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PsError {
    /// The job uses something this converter does not implement.
    Unsupported(String),
    /// A bound of [`Limits`] was exceeded.
    Limit(String),
    /// The program raised an error and did not handle it.
    Program { error: String, command: String, detail: String },
    /// The job painted no page.
    NoPages,
    /// Writing the PDF failed.
    Output(String),
    /// A defect of the converter itself (a panic that was caught).
    Internal(String),
}

impl std::fmt::Display for PsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PsError::Unsupported(w) => write!(f, "unsupported PostScript: {w}"),
            PsError::Limit(w) => write!(f, "limit exceeded: {w}"),
            PsError::Program { error, command, detail } => {
                write!(f, "PostScript error {error} in {command}")?;
                if !detail.is_empty() {
                    write!(f, " ({detail})")?;
                }
                Ok(())
            }
            PsError::NoPages => write!(f, "the job has no pages"),
            PsError::Output(w) => write!(f, "cannot write the PDF: {w}"),
            PsError::Internal(w) => write!(f, "internal error of the converter: {w}"),
        }
    }
}

impl std::error::Error for PsError {}

#[derive(Debug, Clone)]
pub struct Output {
    pub pdf: Vec<u8>,
    pub pages: usize,
    /// `%%Title` of the job, when it has one.
    pub title: Option<String>,
    /// Things the user may want to know (text that is not searchable …).
    pub warnings: Vec<String>,
}

/// The PostScript program inside a spool file: without a PJL wrapper and
/// without what follows the end-of-job mark.
fn program(input: &[u8]) -> &[u8] {
    const UEL: &[u8] = b"\x1b%-12345X";
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);
    let mut body = input;
    if body.starts_with(UEL) || body.starts_with(b"@PJL") || body.starts_with(b"%-12345X") {
        // PJL lines up to the one that enters PostScript.
        let head = &body[..body.len().min(1 << 16)];
        match find(head, b"%!") {
            Some(at) => body = &body[at..],
            None => {
                if let Some(at) = find(head, b"ENTER LANGUAGE") {
                    let line_end = head[at..].iter().position(|c| *c == b'\n').map_or(head.len(), |n| at + n + 1);
                    body = &body[line_end..];
                }
            }
        }
    }
    if let Some(at) = find(body, UEL) {
        body = &body[..at];
    }
    // A Ctrl-D some drivers send as end of job.
    while let [rest @ .., 4] = body {
        body = rest;
    }
    body
}

/// Convert a PostScript job to PDF.
///
/// Never panics: a defect of the converter comes back as
/// [`PsError::Internal`], so that one bad job cannot take the caller down.
pub fn convert(input: &[u8], opts: &Options) -> Result<Output, PsError> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| convert_inner(input, opts))) {
        Ok(r) => r,
        Err(p) => {
            let msg = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "panic".into());
            Err(PsError::Internal(msg))
        }
    }
}

fn convert_inner(input: &[u8], opts: &Options) -> Result<Output, PsError> {
    let body = program(input);
    let mut it = interp::Interp::new(opts, body.len());
    let run = it.run_program(body.to_vec());
    match run {
        Ok(()) => {}
        Err(interp::Flow::Fatal(e)) => return Err(e),
        Err(interp::Flow::Err(name, detail)) => {
            return Err(PsError::Program { error: name.to_string(), command: it.names.text(it.current_op), detail });
        }
        Err(interp::Flow::Quit) => {}
        // `stop` or `exit` outside any context: the program gave up.
        Err(interp::Flow::Stop) => return Err(PsError::Program { error: "stop".into(), command: it.names.text(it.current_op), detail: "stop outside a stopped context".into() }),
        Err(interp::Flow::Exit) => return Err(PsError::Program { error: "invalidexit".into(), command: it.names.text(it.current_op), detail: String::new() }),
    }
    if it.g.pages.is_empty() {
        return Err(PsError::NoPages);
    }
    out::write(&mut it)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_pjl_wrapper() {
        let job = b"\x1b%-12345X@PJL COMMENT x\r\n@PJL ENTER LANGUAGE=POSTSCRIPT\r\n%!PS-Adobe-3.0\nshowpage\n\x1b%-12345X@PJL EOJ\r\n";
        assert_eq!(program(job), b"%!PS-Adobe-3.0\nshowpage\n");
        assert_eq!(program(b"%!PS\nshowpage\n\x04"), b"%!PS\nshowpage\n");
        assert_eq!(program(b"@PJL ENTER LANGUAGE=POSTSCRIPT\nshowpage"), b"showpage");
    }
}
