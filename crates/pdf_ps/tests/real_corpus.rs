//! Comparison against Ghostscript on real spool files. They are not part of
//! the repository (they may come from private documents): set
//! `DOCURA_PS_CORPUS` to a directory of `.ps` files, for example ones
//! captured with `scripts/ps-capture.ps1`. Without it, or without
//! Ghostscript, the test passes without doing anything.
//!
//! Next to `name.ps` there may be `name.expect.txt`: every line of it must
//! occur in the text extracted from our PDF (white space ignored). That is
//! how searchable text is checked for documents whose content is known.
//!
//! Every glyph the text uses from a font whose original was found (the font
//! has `ToUnicode`) must have text: a ligature, alternate or figure style
//! without an entry fails the file.

mod common;

use std::sync::Arc;

#[test]
fn real_spool_files_match_ghostscript() {
    let Some(dir) = std::env::var_os("DOCURA_PS_CORPUS") else {
        eprintln!("DOCURA_PS_CORPUS not set: skipped");
        return;
    };
    let Some(gs) = common::ghostscript() else {
        eprintln!("Ghostscript not installed: skipped");
        return;
    };
    let e = common::engine();
    let opts = pdf_ps::Options { fonts: Some(Arc::new(pdf_ps::DirFonts::system())), ..Default::default() };
    let mut files: Vec<_> = std::fs::read_dir(&dir).expect("corpus directory").flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|x| x == "ps")).collect();
    files.sort();
    assert!(!files.is_empty(), "no .ps files in the corpus directory");
    let mut failed = Vec::new();
    let (mut used, mut unmapped) = (0, 0);
    for f in files {
        let name = f.file_stem().unwrap().to_string_lossy().to_string();
        let ps = std::fs::read(&f).unwrap();
        let (mut v, infos) = common::compare(&e, &gs, &name, &ps, &opts, 1.5, 0.004);
        let mut phrases = (0, 0);
        if let (Some((ours, _)), Ok(expect)) = (&infos, std::fs::read_to_string(f.with_extension("expect.txt"))) {
            let text = common::squash(&ours.text.join(" "));
            for line in expect.lines().map(common::squash).filter(|l| !l.is_empty()) {
                phrases.1 += 1;
                if text.contains(&line) {
                    phrases.0 += 1;
                } else {
                    v.problems.push(format!("text not found: {line:?}"));
                }
            }
        }
        let mut glyphs = (0, 0);
        if let Ok(pdf) = std::fs::read(common::out_dir("ours").join(format!("{name}.pdf"))) {
            if infos.is_some() {
                let cov = common::text_coverage(&pdf);
                glyphs = (cov.used - cov.unmapped.len(), cov.used);
                used += cov.used;
                unmapped += cov.unmapped.len();
                if !cov.unmapped.is_empty() {
                    v.problems.push(format!("{} used glyphs of installed fonts without text: {:?}", cov.unmapped.len(), cov.unmapped.iter().take(12).collect::<Vec<_>>()));
                }
            }
        }
        println!("{:<34} pages {:>2}  mean {:>5.2}  bad {:>6.3} %  expected text {}/{}  glyphs with text {}/{}  {}", v.name, v.pages, v.worst_mean, v.worst_bad * 100.0, phrases.0, phrases.1, glyphs.0, glyphs.1, if v.problems.is_empty() { "ok" } else { "FAIL" });
        for p in &v.problems {
            println!("    {p}");
        }
        if !v.problems.is_empty() {
            failed.push(v.name);
        }
    }
    println!("used glyphs of installed fonts: {used}, without text: {unmapped}");
    assert!(failed.is_empty(), "differences: {failed:?}");
}
