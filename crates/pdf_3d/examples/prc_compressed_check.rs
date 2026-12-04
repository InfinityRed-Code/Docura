//! Dev probe: decodes every highly compressed tessellation of the given
//! .prc files (or of a list file with one path per line, `@list.txt`) and
//! reports the decoder's self-check.
//!
//!     cargo run --release -p pdf_3d --example prc_compressed_check -- [-v] <file.prc|@list.txt>...
//!
//! Per mesh (all with `-v`, else only those that fail): triangles, the
//! reason the check failed (if it did), the decoder's statistics, and an
//! independent measure: how far the points of each planar face lie from the
//! face's plane (in tolerances).

use std::collections::{BTreeMap, HashMap};

use prc::prc_gen::PRC_TYPE_TESS_idConcrete as Tess;

type P = [f64; 3];
fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Largest distance (in tolerances) of a point of a planar face from the
/// face's plane (area-weighted normal through the centroid).
fn worst_plane(c: &prc::prc_gen::PRC_TYPE_TESS_3D_Compressed, pos: &[P], tris: &[[u32; 3]]) -> f64 {
    let planar = c.is_face_planar.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]);
    let mut by_face: HashMap<i32, Vec<usize>> = HashMap::new();
    for (i, f) in c.triangle_face_array.a.iter().enumerate() {
        if usize::try_from(*f).ok().and_then(|f| planar.get(f)).copied().unwrap_or(false) {
            by_face.entry(*f).or_default().push(i);
        }
    }
    let mut worst = 0.0f64;
    for list in by_face.values() {
        let (mut n, mut cen, mut cnt) = ([0.0f64; 3], [0.0f64; 3], 0.0);
        for &i in list {
            let [a, b, d] = tris[i].map(|v| pos[v as usize]);
            let m = cross(sub(b, a), sub(d, a));
            for k in 0..3 {
                n[k] += m[k];
                cen[k] += a[k] + b[k] + d[k];
            }
            cnt += 3.0;
        }
        let l = dot(n, n).sqrt();
        if l <= 0.0 {
            continue;
        }
        let n = [n[0] / l, n[1] / l, n[2] / l];
        let cen = [cen[0] / cnt, cen[1] / cnt, cen[2] / cnt];
        for &i in list {
            for v in tris[i] {
                worst = worst.max(dot(sub(pos[v as usize], cen), n).abs() / c.tolerance.value);
            }
        }
    }
    worst
}

fn main() {
    let mut verbose = false;
    let mut files = Vec::new();
    for a in std::env::args().skip(1) {
        if a == "-v" {
            verbose = true;
        } else if let Some(list) = a.strip_prefix('@') {
            files.extend(std::fs::read_to_string(list).expect("list").lines().filter(|l| !l.trim().is_empty()).map(|l| l.trim().to_string()));
        } else {
            files.push(a);
        }
    }
    let start = std::time::Instant::now();
    let (mut meshes, mut tris_total, mut passed, mut errors) = (0usize, 0usize, 0usize, 0usize);
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    // Independent check of the meshes that pass: planar faces within 2 tol.
    let (mut passed_planar, mut passed_planar_bad) = (0usize, 0usize);
    let mut files_all_pass = 0usize;
    for path in &files {
        let Ok(bytes) = std::fs::read(path) else { continue };
        let opts = prc::common::ParsingOptions { verbose: false, all: false, globals: true, tree: true, tess: true, geom: false, extgeom: false, schema: true, modelfile: true, dump_attachments: false };
        let Ok(p) = prc::common::prc_describe(&bytes, "x.prc", &opts) else { continue };
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let mut k = 0usize;
        let mut all = true;
        for f in &p.fsi {
            for t in &f.tess.tess {
                let Tess::tess_3d_compressed(c) = &t.id_concrete else { continue };
                k += 1;
                meshes += 1;
                let (pos, tris, stats, bits, check) = match pdf_3d::prc::debug_decode_compressed(c) {
                    Ok(r) => r,
                    Err(e) => {
                        errors += 1;
                        all = false;
                        *reasons.entry("decode error".into()).or_default() += 1;
                        println!("{name} #{} ERR {e}", k - 1);
                        continue;
                    }
                };
                tris_total += tris.len();
                let worst = worst_plane(c, &pos, &tris);
                match &check {
                    None => {
                        passed += 1;
                        if c.is_face_planar.as_ref().is_some_and(|a| a.a.iter().any(|b| *b)) {
                            passed_planar += 1;
                            if worst > 2.0 {
                                passed_planar_bad += 1;
                            }
                        }
                    }
                    Some(r) => {
                        all = false;
                        *reasons.entry(r.clone()).or_default() += 1;
                    }
                }
                if verbose || check.is_some() {
                    println!(
                        "{name} #{} tris {} check {} plane-dev {:.1} bits {}/{}{} {stats}",
                        k - 1,
                        tris.len(),
                        check.as_deref().unwrap_or("ok"),
                        worst,
                        bits.0,
                        bits.1,
                        if c.must_recalculate_normals.value { " recalc" } else { "" }
                    );
                }
            }
        }
        if k > 0 && all {
            files_all_pass += 1;
        }
    }
    println!(
        "files {} (all meshes pass: {files_all_pass}) | meshes {meshes} ({tris_total} triangles): pass {passed}, decode errors {errors} | failed by reason {reasons:?} | passing meshes with planar faces {passed_planar}, of them with a face off its plane by > 2 tol: {passed_planar_bad} | {:.1}s",
        files.len(),
        start.elapsed().as_secs_f64()
    );
}
