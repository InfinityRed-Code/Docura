//! PRC models.
//!
//! Always: damaged and synthetic input never panics and never shows
//! anything. With `DOCURA_PRC_SAMPLES` pointing at a directory of `.prc`
//! streams (the local sample corpus, see `docs/prc-viewing.md`; it is not
//! in the repository because the files carry no license), selected files
//! are decoded and compared with reference counts, and truncated and
//! corrupted copies of them are fed to the decoder. `DOCURA_PRC_SAMPLES_ALL`
//! additionally loads every file of the directory (slow in debug builds).

use std::path::PathBuf;

use pdf_3d::prc::{load, load_with, LoadOptions, PrcError};

/// Deterministic pseudo random bytes.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[test]
fn not_prc_is_rejected() {
    assert!(matches!(load(b"%PDF-1.7"), Err(PrcError::NotPrc)));
    assert!(matches!(load(b""), Err(PrcError::NotPrc)));
}

#[test]
fn garbage_after_the_magic_is_damaged_not_a_panic() {
    let mut rng = Lcg(7);
    for len in [3usize, 4, 8, 16, 64, 300, 4096, 70_000] {
        for _ in 0..4 {
            let mut b = b"PRC".to_vec();
            b.extend((3..len).map(|_| rng.next() as u8));
            match load(&b) {
                Err(PrcError::Damaged(_) | PrcError::TooLarge(_) | PrcError::NoMesh(_)) => {}
                Err(e) => panic!("{len} bytes: unexpected {e:?}"),
                Ok(m) => panic!("{len} random bytes gave a model with {} triangles", m.scene.triangle_count()),
            }
        }
    }
}

fn samples() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("DOCURA_PRC_SAMPLES")?);
    dir.is_dir().then_some(dir)
}

/// (file, expected outcome): `Ok((triangles, instances))` or the error code.
const REFERENCE: &[(&str, Result<(usize, usize), &str>)] = &[
    // Plain tessellation.
    ("Part1 ([Primary]).stream-79.prc", Ok((12, 1))),
    ("A700000010750874.stream-8.prc", Ok((1908, 5))),
    ("KA1686-3D.stream-77.prc", Ok((7572, 5))),
    ("PHA9030R2-LLK_3D.stream-48.prc", Ok((22494, 3))),
    // Highly compressed tessellation that passes the check.
    ("a3drtemplate_01.stream-26.prc", Ok((12, 1))),
    ("davidgbarnes-submitted-version.stream-66.prc", Ok((10, 5))),
    ("davidgbarnes-submitted-version.stream-139.prc", Ok((192, 96))),
    // Highly compressed tessellation that does not pass: not shown.
    ("3D-PDF-Sample-Gear-Box.stream-48.prc", Err("compressed-unverified")),
    // Only exact CAD geometry.
    ("301-105-pro-i.prc", Err("exact-geometry-only")),
    // No bodies.
    ("Voxler-Vortex-VectorPlot.stream-17.prc", Err("empty")),
];

#[test]
fn sample_files_match_the_reference() {
    let Some(dir) = samples() else {
        eprintln!("DOCURA_PRC_SAMPLES not set; skipped");
        return;
    };
    for (name, expected) in REFERENCE {
        let path = dir.join(name);
        let Ok(bytes) = std::fs::read(&path) else {
            panic!("{} missing in the sample directory", path.display());
        };
        let got = load(&bytes).map(|m| (m.scene.triangle_count(), m.scene.instances.len())).map_err(|e| e.code());
        assert_eq!(&got, expected, "{name}");
    }
}

#[test]
fn partial_loading_leaves_out_failed_bodies() {
    let Some(dir) = samples() else { return };
    let bytes = std::fs::read(dir.join("3D-PDF-Sample-Gear-Box.stream-48.prc")).expect("sample");
    let m = load_with(&bytes, &LoadOptions { partial: true }).expect("partial model");
    assert!(m.scene.missing_bodies > 0);
    assert!(m.scene.triangle_count() > 0);
    assert_eq!(m.scene.missing_bodies, m.summary.bodies_compressed_failed);
}

#[test]
fn truncated_and_corrupted_samples_do_not_panic() {
    let Some(dir) = samples() else { return };
    let mut rng = Lcg(23);
    for name in ["KA1686-3D.stream-77.prc", "a3drtemplate_01.stream-26.prc", "davidgbarnes-submitted-version.stream-139.prc", "3D-PDF-Sample-Gear-Box.stream-48.prc"] {
        let Ok(bytes) = std::fs::read(dir.join(name)) else { continue };
        for frac in [0.1, 0.33, 0.5, 0.9, 0.999] {
            let cut = ((bytes.len() as f64) * frac) as usize;
            let _ = load(&bytes[..cut]);
        }
        for _ in 0..12 {
            let mut b = bytes.clone();
            for _ in 0..1 + rng.next() % 8 {
                let at = (rng.next() as usize) % b.len();
                b[at] ^= 1 << (rng.next() % 8);
            }
            let _ = load(&b);
        }
    }
}

#[test]
fn every_sample_loads_without_panic() {
    let Some(dir) = samples() else { return };
    if std::env::var_os("DOCURA_PRC_SAMPLES_ALL").is_none() {
        return;
    }
    let mut ok = 0;
    let mut total = 0;
    for e in std::fs::read_dir(&dir).expect("dir").flatten() {
        let p = e.path();
        if p.extension().is_none_or(|x| x != "prc") {
            continue;
        }
        total += 1;
        if load(&std::fs::read(&p).expect("read")).is_ok() {
            ok += 1;
        }
    }
    eprintln!("{ok} of {total} PRC samples load");
    assert!(ok >= 400, "{ok} of {total}");
}
