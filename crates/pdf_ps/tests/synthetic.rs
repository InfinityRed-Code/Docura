//! The synthetic corpus: PostScript written for this test, covering what
//! the first version of the converter supports. Every job must convert;
//! where Ghostscript is installed, the result must look like Ghostscript's
//! (pages rendered with PDFium and compared within a tolerance) and have the
//! same page sizes. Text and page sizes are also checked on their own, so
//! the test means something without Ghostscript too.

mod common;

use std::sync::Arc;

use common::synth;

/// Mean difference and share of clearly different cells that still count
/// as the same page (see `common::diff`).
const MAX_MEAN: f64 = 1.5;
const MAX_BAD: f64 = 0.004;

struct OneFont(Vec<u8>);

impl pdf_ps::FontSource for OneFont {
    fn find(&self, name: &str) -> Vec<pdf_ps::FontFile> {
        if name == "Docura Test Shapes" {
            vec![pdf_ps::FontFile { data: Arc::new(self.0.clone()), index: 0 }]
        } else {
            Vec::new()
        }
    }
}

fn jobs() -> Vec<(&'static str, Vec<u8>)> {
    let font = synth::test_font();
    vec![
        ("paths", include_bytes!("corpus/paths.ps").to_vec()),
        ("clip", include_bytes!("corpus/clip.ps").to_vec()),
        ("pattern", include_bytes!("corpus/pattern.ps").to_vec()),
        ("pagesizes", include_bytes!("corpus/pagesizes.ps").to_vec()),
        ("language", include_bytes!("corpus/language.ps").to_vec()),
        ("type3", include_bytes!("corpus/type3.ps").to_vec()),
        ("images", synth::images_job()),
        ("truetype", synth::fonts_job(&font)),
        ("ligatures", synth::ligatures_job(&font)),
    ]
}

fn options() -> pdf_ps::Options {
    pdf_ps::Options { fonts: Some(Arc::new(OneFont(synth::test_font().file))), ..Default::default() }
}

#[test]
fn every_job_converts() {
    for (name, ps) in jobs() {
        let out = pdf_ps::convert(&ps, &options()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(out.pages >= 1, "{name}");
        assert!(out.pdf.starts_with(b"%PDF-"), "{name}");
        assert_eq!(out.title.as_deref(), Some(if name == "pagesizes" { "page sizes" } else { name }), "{name}: title from %%Title");
        std::fs::write(common::out_dir("synthetic").join(format!("{name}.pdf")), &out.pdf).unwrap();
    }
}

#[test]
fn matches_ghostscript() {
    let Some(gs) = common::ghostscript() else {
        eprintln!("Ghostscript not installed: comparison skipped");
        return;
    };
    let e = common::engine();
    let mut failed = Vec::new();
    for (name, ps) in jobs() {
        let (v, _) = common::compare(&e, &gs, &format!("syn-{name}"), &ps, &options(), MAX_MEAN, MAX_BAD);
        println!("{:<12} pages {:>2}  mean {:>5.2}  bad {:>6.3} %  {}", name, v.pages, v.worst_mean, v.worst_bad * 100.0, if v.problems.is_empty() { "ok" } else { "FAIL" });
        for p in &v.problems {
            println!("    {p}");
        }
        if !v.problems.is_empty() {
            failed.push(name);
        }
    }
    assert!(failed.is_empty(), "differences from Ghostscript: {failed:?} (images in target/pdf_ps-tests/diff)");
}

#[test]
fn page_sizes_follow_setpagedevice() {
    let out = pdf_ps::convert(include_bytes!("corpus/pagesizes.ps"), &options()).unwrap();
    let e = common::engine();
    let info = common::inspect(&e, &out.pdf, 200.0);
    let want = [(595.0, 842.0), (842.0, 1191.0), (2384.0, 3370.0), (300.5, 200.25), (595.0, 842.0), (595.0, 842.0), (1191.0, 842.0)];
    assert_eq!(info.sizes.len(), want.len());
    for (n, (got, want)) in info.sizes.iter().zip(want).enumerate() {
        assert!((got.0 - want.0).abs() < 0.01 && (got.1 - want.1).abs() < 0.01, "page {}: {:?}, expected {:?}", n + 1, got, want);
    }
}

#[test]
fn the_language_checks_all_pass() {
    // A failed check paints a black bar in the right half of the page.
    let out = pdf_ps::convert(include_bytes!("corpus/language.ps"), &options()).unwrap();
    let e = common::engine();
    let info = common::inspect(&e, &out.pdf, 842.0);
    let page = &info.pages[0];
    let dark_right = (0..page.h).flat_map(|y| (page.w / 2..page.w).map(move |x| (x, y))).filter(|(x, y)| page.px[y * page.w + x] < 128).count();
    assert_eq!(dark_right, 0, "a language check failed: see target/pdf_ps-tests/synthetic/language.pdf");
    // And the checks ran: there are many bars on the left.
    let dark_left = (0..page.h).filter(|y| page.px[y * page.w + 100] < 200).count();
    assert!(dark_left > 300, "only {dark_left} rows of bars");
}

#[test]
fn text_in_truetype_fonts_can_be_extracted() {
    let font = synth::test_font();
    let out = pdf_ps::convert(&synth::fonts_job(&font), &options()).unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let e = common::engine();
    let info = common::inspect(&e, &out.pdf, 600.0);
    let text = common::squash(&info.text[0]);
    // Type 42 with its own cmap; the CID font through the "installed"
    // original; simulated bold once, not once per paint operation.
    for part in ["ABCDAB", "DCBA", "ABA", "CDAB", "ABCD", "DC"] {
        assert!(text.contains(part), "{part:?} missing in {text:?}");
    }
    let count = |c: char| text.chars().filter(|x| *x == c).count();
    // A: 2+1+1 (Type 42), 2 (first CID line), 1, 1 (cshow), 1 (bold), 1 (mirrored).
    assert_eq!(count('A'), 10, "{text:?}");
    assert_eq!(text.chars().filter(|c| !"ABCD".contains(*c)).count(), 0, "only the four letters: {text:?}");
}

#[test]
fn without_the_original_font_text_is_visible_but_reported() {
    let font = synth::test_font();
    let out = pdf_ps::convert(&synth::fonts_job(&font), &pdf_ps::Options::default()).unwrap();
    assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
    assert!(out.warnings[0].contains("Docura Test Shapes"), "{:?}", out.warnings);
    // The page looks the same with and without the lookup.
    let with = pdf_ps::convert(&synth::fonts_job(&font), &options()).unwrap();
    let e = common::engine();
    let (a, b) = (common::inspect(&e, &out.pdf, 800.0), common::inspect(&e, &with.pdf, 800.0));
    let d = common::diff(&a.pages[0], &b.pages[0], 4);
    assert!(d.mean < 0.01, "mean {}", d.mean);
}

#[test]
fn a_font_that_only_shares_the_name_is_not_used() {
    // The "installed" font has the same name but other outlines: no proof,
    // no Unicode.
    let font = synth::test_font();
    let mut other = font.file.clone();
    // A coordinate of the outline of A, which the job uses.
    let a = &font.glyphs[1];
    let at = other.windows(a.len()).position(|w| w == &a[..]).expect("glyph A in the file");
    other[at + a.len() - 2] ^= 0x55;
    let opts = pdf_ps::Options { fonts: Some(Arc::new(OneFont(other))), ..Default::default() };
    let out = pdf_ps::convert(&synth::fonts_job(&font), &opts).unwrap();
    assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
}

#[test]
fn glyphs_only_layout_makes_have_text() {
    // A ligature and an alternate glyph: the installed original has no
    // cmap entry for them, only GSUB substitutions that lead to them.
    let font = synth::test_font();
    let out = pdf_ps::convert(&synth::ligatures_job(&font), &options()).unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let cov = common::text_coverage(&out.pdf);
    assert_eq!(cov.used, 4);
    assert!(cov.unmapped.is_empty(), "{:?}", cov.unmapped);
    let e = common::engine();
    let info = common::inspect(&e, &out.pdf, 600.0);
    assert_eq!(common::squash(&info.text[0]), "ABCA", "{:?}", info.text[0]);
}

#[test]
fn every_used_glyph_of_an_installed_font_has_text() {
    for (name, ps) in jobs() {
        let out = pdf_ps::convert(&ps, &options()).unwrap();
        let cov = common::text_coverage(&out.pdf);
        assert!(cov.unmapped.is_empty(), "{name}: glyphs without text: {:?}", cov.unmapped);
    }
}

#[test]
fn identical_images_are_written_once() {
    let out = pdf_ps::convert(&synth::images_job(), &options()).unwrap();
    let doc = lopdf::Document::load_mem(&out.pdf).unwrap();
    let images = doc.objects.values().filter(|o| matches!(o, lopdf::Object::Stream(s) if s.dict.get(b"Subtype").and_then(|v| v.as_name()).ok() == Some(&b"Image"[..]))).count();
    // 18 images are painted; the stencil appears three times (twice as a
    // mask, once as the mask of an image) and the last image twice, and the
    // gray and RGB data are shared by several.
    assert!(images <= 14, "{images} image objects");
    // The JPEG went through unchanged.
    assert!(doc.objects.values().any(|o| matches!(o, lopdf::Object::Stream(s) if s.dict.get(b"Filter").and_then(|v| v.as_name()).ok() == Some(&b"DCTDecode"[..]))));
}
