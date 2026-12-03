//! The error corpus: jobs that are broken, hostile or beyond what the
//! converter supports. Each must end in an error (or a PDF) within its
//! limits: no panic, no endless loop, no unbounded memory.

mod common;

use std::time::{Duration, Instant};

use common::synth;
use pdf_ps::{Limits, Options, PsError};

fn tight() -> Options {
    Options { limits: Limits { max_steps: 3_000_000, max_time: Duration::from_secs(4), max_operands: 20_000, max_exec_depth: 2_000, max_alloc: 64 << 20, max_pages: 50, max_resources: 200, ..Default::default() }, ..Default::default() }
}

fn run(src: &[u8]) -> Result<pdf_ps::Output, PsError> {
    let t = Instant::now();
    let r = pdf_ps::convert(src, &tight());
    assert!(t.elapsed() < Duration::from_secs(20), "took {:?}", t.elapsed());
    if let Err(PsError::Internal(m)) = &r {
        panic!("internal error: {m}\njob: {}", String::from_utf8_lossy(&src[..src.len().min(300)]));
    }
    r
}

fn limit(src: &str) {
    match run(src.as_bytes()) {
        Err(PsError::Limit(_)) => {}
        other => panic!("{src}: expected a limit error, got {:?}", other.map(|o| o.pages)),
    }
}

fn program_error(src: &str, name: &str) {
    match run(src.as_bytes()) {
        Err(PsError::Program { error, .. }) => assert_eq!(error, name, "{src}"),
        other => panic!("{src}: expected {name}, got {:?}", other.map(|o| o.pages)),
    }
}

#[test]
fn endless_programs_hit_a_limit() {
    limit("{} loop");
    limit("{ 1 pop } loop");
    limit("/f { f } def f");
    limit("0 1 1e30 { pop } for");
    limit("{ showpage } loop");
    limit("{ 60000 string pop } loop");
    limit("/a 6000 array def { a aload pop clear } loop");
    limit("{ currentfile 1 string readstring pop pop } loop");
    limit("{ (x) cvn pop } loop");
    // Procedures called from inside operators.
    limit("/Courier-None 1 dict def { << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 /PaintProc { pop {} loop } >> matrix makepattern pop } exec");
}

#[test]
fn overflowing_stacks_are_postscript_errors() {
    program_error("{ 1 } loop", "stackoverflow");
    program_error("/f { f 1 } def f", "execstackoverflow");
    // A string that executes itself over and over.
    program_error("/s (s cvx exec) def s cvx exec", "execstackoverflow");
    program_error("{ 1 dict begin } loop", "dictstackoverflow");
    program_error("{ gsave } loop", "limitcheck");
    program_error("{ save pop } loop", "limitcheck");
    program_error("{ clipsave } loop", "limitcheck");
}

#[test]
fn errors_of_the_program_are_reported_with_the_operator() {
    program_error("1 0 div showpage", "undefinedresult");
    program_error("nosuchthing showpage", "undefined");
    program_error("pop", "stackunderflow");
    program_error("(a) 1 add", "typecheck");
    program_error("[1 2] 5 get", "rangecheck");
    program_error("10 10 lineto", "nocurrentpoint");
    program_error("<< /PageSize [0 100] >> setpagedevice", "rangecheck");
    program_error("<< /PageSize [1e9 100] >> setpagedevice", "rangecheck");
    program_error("/Helvetica findfont", "invalidfont");
    program_error("(abc", "syntaxerror");
    program_error("{ 1 2", "syntaxerror");
    program_error("1 }", "syntaxerror");
    program_error("<41 4G>", "syntaxerror");
    program_error("stop", "stop");
    match run(b"1 0 div") {
        Err(PsError::Program { command, .. }) => assert_eq!(command, "div"),
        other => panic!("{:?}", other.map(|o| o.pages)),
    }
}

#[test]
fn unsupported_features_say_what_they_are() {
    for (src, what) in [
        ("<< /ShadingType 2 >> shfill", "shfill"),
        ("currentfile eexec", "eexec"),
        ("(x) run", "run"),
        ("[/Separation /Gold /DeviceCMYK {}] setcolorspace", "Separation"),
        ("[/CIEBasedA << >>] setcolorspace", "CIEBasedA"),
        ("<< /PatternType 2 >> matrix makepattern", "pattern type 2"),
        ("currentfile /CCITTFaxDecode filter", "CCITTFaxDecode"),
        ("/DeviceGray setcolorspace << /ImageType 1 /Width 1 /Height 1 /BitsPerComponent 12 /Decode [0 1] /ImageMatrix [1 0 0 1 0 0] /DataSource <0000> >> image", "12 bits"),
    ] {
        match run(src.as_bytes()) {
            Err(PsError::Unsupported(w)) => assert!(w.contains(what), "{src}: {w}"),
            other => panic!("{src}: expected unsupported, got {:?}", other.map(|o| o.pages)),
        }
    }
}

#[test]
fn a_job_without_pages_is_an_error() {
    assert_eq!(run(b"%!PS\n1 2 add pop\n").unwrap_err(), PsError::NoPages);
    assert_eq!(run(b"").unwrap_err(), PsError::NoPages);
    assert_eq!(run(b"\x1b%-12345X@PJL EOJ\r\n").unwrap_err(), PsError::NoPages);
    // quit ends the job; pages painted before it count.
    assert_eq!(run(b"showpage quit showpage").unwrap().pages, 1);
}

#[test]
fn absurd_sizes_do_not_allocate() {
    // Images whose data would not fit anywhere.
    for src in [
        "1000000 1000000 8 [1 0 0 1 0 0] {<00>} image",
        "100000 100000 8 [1 0 0 1 0 0] <00> image",
        "100000 100000 8 [1 0 0 1 0 0] {<00>} image",
        "/DeviceRGB setcolorspace << /ImageType 1 /Width 65000 /Height 65000 /BitsPerComponent 16 /Decode [0 1 0 1 0 1] /ImageMatrix [1 0 0 1 0 0] /DataSource currentfile >> image",
        "2147483647 string",
        "2147483647 array",
        "{ 65535 string } loop",
        "2147483647 dict 0 1 100000000 { 2 copy 1 put pop } for",
    ] {
        assert!(run(src.as_bytes()).is_err(), "{src}");
    }
    // Numbers at the edge of the number range paint nothing sensible but
    // do not break the output.
    let out = run(b"0 0 moveto 1e308 1e308 lineto 1e308 0 lineto closepath fill 1e300 1e300 scale 0 0 1 1 rectfill 1e-300 setlinewidth 0 0 moveto 1 1 lineto stroke showpage").unwrap();
    assert!(lopdf::Document::load_mem(&out.pdf).is_ok());
}

#[test]
fn files_that_read_themselves_or_end_early() {
    assert!(run(b"currentfile closefile showpage").is_err());
    assert_eq!(run(b"showpage currentfile closefile showpage").unwrap().pages, 1);
    assert!(run(b"currentfile /ASCII85Decode filter 100 string readstring").is_err());
    assert!(run(b"currentfile /FlateDecode filter 100 string readstring\nnot zlib data at all").is_err());
    assert!(run(b"currentfile /DCTDecode filter 100 string readstring\nnot a jpeg").is_err());
    assert!(run(b"/DeviceRGB setcolorspace << /ImageType 1 /Width 4 /Height 4 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [4 0 0 -4 0 4] /DataSource currentfile /DCTDecode filter >> image\n\xff\xd8\xff\xe0").is_err());
    // An image whose data ends early is painted with what there is.
    assert_eq!(run(b"8 8 8 [8 0 0 -8 0 8] {<0102>} image showpage").unwrap().pages, 1);
    assert_eq!(run(b"8 8 8 [8 0 0 -8 0 8] {()} image showpage").unwrap().pages, 1);
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn jobs() -> Vec<Vec<u8>> {
    let font = synth::test_font();
    vec![
        include_bytes!("corpus/paths.ps").to_vec(),
        include_bytes!("corpus/clip.ps").to_vec(),
        include_bytes!("corpus/pattern.ps").to_vec(),
        include_bytes!("corpus/language.ps").to_vec(),
        include_bytes!("corpus/type3.ps").to_vec(),
        synth::images_job(),
        synth::fonts_job(&font),
    ]
}

#[test]
fn truncated_jobs_never_panic() {
    for job in jobs() {
        let step = (job.len() / 150).max(1);
        for end in (0..job.len()).step_by(step) {
            let _ = run(&job[..end]);
        }
    }
}

#[test]
fn damaged_jobs_never_panic() {
    // Bytes changed, removed, doubled and swapped at random places; the
    // sequence is fixed, so a failure can be repeated.
    let mut rng = Rng(0x9E3779B97F4A7C15);
    let tokens: [&[u8]; 12] = [b" pop ", b" exch ", b" } ", b" { ", b" restore ", b" -1 ", b" 1e9 ", b" [] ", b" null ", b" show ", b" end ", b" grestore "];
    for job in jobs() {
        for _ in 0..120 {
            let mut j = job.clone();
            for _ in 0..1 + rng.below(4) {
                let at = rng.below(j.len());
                match rng.below(5) {
                    0 => j[at] = rng.next() as u8,
                    1 => {
                        let n = rng.below(40).min(j.len() - at);
                        j.drain(at..at + n);
                    }
                    2 => {
                        let n = rng.below(200).min(j.len() - at);
                        let part = j[at..at + n].to_vec();
                        j.splice(at..at, part);
                    }
                    3 => {
                        let t = tokens[rng.below(tokens.len())];
                        j.splice(at..at, t.iter().copied());
                    }
                    _ => {
                        let other = rng.below(j.len());
                        j.swap(at, other);
                    }
                }
                if j.is_empty() {
                    break;
                }
            }
            let _ = run(&j);
        }
    }
}

#[test]
fn random_bytes_never_panic() {
    let mut rng = Rng(42);
    for len in [0usize, 1, 2, 7, 64, 500, 4000] {
        for _ in 0..40 {
            let noise: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            let _ = run(&noise);
            // The same behind a PostScript header and as printable text.
            let mut with_head = b"%!PS-Adobe-3.0\n".to_vec();
            with_head.extend(noise.iter().map(|b| 32 + b % 95));
            let _ = run(&with_head);
        }
    }
}
