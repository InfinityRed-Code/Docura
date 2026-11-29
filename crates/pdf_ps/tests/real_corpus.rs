//! Comparison against Ghostscript on real spool files. They are not part of
//! the repository (they may come from private documents): set
//! `DOCURA_PS_CORPUS` to a directory of `.ps` files. Without it, or without
//! Ghostscript, the test passes without doing anything.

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
    for f in files {
        let name = f.file_stem().unwrap().to_string_lossy().to_string();
        let ps = std::fs::read(&f).unwrap();
        let (v, infos) = common::compare(&e, &gs, &name, &ps, &opts, 1.5, 0.004);
        let (mut ours_chars, mut gs_chars) = (0, 0);
        if let Some((a, b)) = &infos {
            ours_chars = a.text.iter().map(|t| common::squash(t).chars().count()).sum();
            gs_chars = b.text.iter().map(|t| common::squash(t).chars().count()).sum();
        }
        println!("{:<24} pages {:>2}  mean {:>5.2}  bad {:>6.3} %  text chars ours {:>6} gs {:>6}  {}", v.name, v.pages, v.worst_mean, v.worst_bad * 100.0, ours_chars, gs_chars, if v.problems.is_empty() { "ok" } else { "FAIL" });
        for p in &v.problems {
            println!("    {p}");
        }
        if !v.problems.is_empty() {
            failed.push(v.name);
        }
    }
    assert!(failed.is_empty(), "differences: {failed:?}");
}
