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
    // ... since the walk follows the stored normals (and without normals).
    ("sheldonian-theater-PDF3D.stream-58.prc", Ok((2160, 32))),
    ("GoldenCap_Example_Animated.stream-18.prc", Ok((24000, 13))),
    ("Fronema-I-XPro4D-StirlingMotorWN2-3pgs.stream-212.prc", Ok((52073, 91))),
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

/// The same model with plain and with highly compressed tessellation: a
/// compressed mesh that passes the check has every point within the
/// tolerance of a point of the plain mesh at the same position in the
/// file, and most meshes pass. The ones that do not pass are the ones the
/// check is for: several of them are decoded wrong.
#[cfg(feature = "prc-compressed-tess")]
#[test]
fn checked_compressed_meshes_match_the_plain_copy_of_the_model() {
    use prc::prc_gen::PRC_TYPE_TESS_idConcrete as Tess;
    let Some(dir) = samples() else { return };
    let parse = |name: &str| {
        let bytes = std::fs::read(dir.join(name)).expect("sample");
        let opts = prc::common::ParsingOptions { verbose: false, all: false, globals: true, tree: true, tess: true, geom: false, extgeom: false, schema: true, modelfile: true, dump_attachments: false };
        prc::common::prc_describe(&bytes, "x.prc", &opts).expect("parses")
    };
    let (plain, compressed) = (parse("3D_PDF_PROSTEP-Auto_Carburetor.stream-78.prc"), parse("3D-PDF-Sample-Carburetor.stream-48.prc"));
    let originals: Vec<Vec<[f64; 3]>> = plain
        .fsi
        .iter()
        .flat_map(|f| &f.tess.tess)
        .filter_map(|t| match &t.id_concrete {
            Tess::tess_3d(t) => Some(t.tessellation_coordinates.coordinates.chunks_exact(3).map(|c| [c[0].value, c[1].value, c[2].value]).collect()),
            _ => None,
        })
        .collect();
    let meshes: Vec<_> = compressed
        .fsi
        .iter()
        .flat_map(|f| &f.tess.tess)
        .filter_map(|t| match &t.id_concrete {
            Tess::tess_3d_compressed(c) => Some(c),
            _ => None,
        })
        .collect();
    assert_eq!((originals.len(), meshes.len()), (51, 51));
    let (mut passed, mut wrong_rejected) = (0, 0);
    for (i, (c, original)) in meshes.iter().zip(&originals).enumerate() {
        let (pos, _tris, _stats, _bits, check) = pdf_3d::prc::debug_decode_compressed(c).expect("decodes");
        let o = c.origin_array.as_ref().map_or([0.0; 3], |o| [o[0].value as f64, o[1].value as f64, o[2].value as f64]);
        let tol = c.tolerance.value;
        let far = pos
            .iter()
            .filter(|p| {
                let p = [p[0] + o[0], p[1] + o[1], p[2] + o[2]];
                !original.iter().any(|q| (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f64>().sqrt() <= tol)
            })
            .count();
        match check {
            None => {
                passed += 1;
                assert_eq!(far, 0, "mesh {i} passes the check with {far} of {} points off", pos.len());
            }
            Some(_) if far > 0 => wrong_rejected += 1,
            Some(_) => {}
        }
    }
    assert!(passed >= 35, "{passed} of 51 meshes pass");
    assert!(wrong_rejected >= 10, "{wrong_rejected}");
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
