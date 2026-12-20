//! Dev probe: the same model stored once with plain and once with highly
//! compressed tessellation. Compares the decoded points of every
//! compressed mesh with the points of the plain mesh at the same position
//! in the file: how far each decoded point is from the nearest original
//! point, in tolerances.
//!
//!     cargo run --release -p pdf_3d --example prc_compare -- <plain.prc> <compressed.prc> [-v]
use std::collections::HashMap;

use prc::prc_gen::PRC_TYPE_TESS_idConcrete as Tess;

type P = [f64; 3];

fn parse(path: &str) -> prc::common::ParsedPrc {
    let bytes = std::fs::read(path).unwrap();
    let opts = prc::common::ParsingOptions { verbose: false, all: false, globals: true, tree: true, tess: true, geom: false, extgeom: false, schema: true, modelfile: true, dump_attachments: false };
    prc::common::prc_describe(&bytes, "x.prc", &opts).unwrap()
}

fn bbox(p: &[P]) -> (P, P) {
    let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
    for q in p {
        for k in 0..3 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    (lo, hi)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.iter().any(|a| a == "-v");
    let (a, b) = (parse(&args[0]), parse(&args[1]));
    let mut plain: Vec<Vec<P>> = Vec::new();
    for f in &a.fsi {
        for t in &f.tess.tess {
            if let Tess::tess_3d(t) = &t.id_concrete {
                plain.push(t.tessellation_coordinates.coordinates.as_chunks::<3>().0.iter().map(|c| [c[0].value, c[1].value, c[2].value]).collect());
            }
        }
    }
    let (mut k, mut total, mut within1, mut within3, mut far) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut bad_meshes = 0usize;
    for f in &b.fsi {
        for t in &f.tess.tess {
            let Tess::tess_3d_compressed(c) = &t.id_concrete else { continue };
            let i = k;
            k += 1;
            let Some(orig) = plain.get(i) else { continue };
            let Ok((pos, tris, _stats, bits, check)) = pdf_3d::prc::debug_decode_compressed(c) else {
                println!("#{i} decode error");
                continue;
            };
            let o: P = match &c.origin_array {
                Some(o) => [o[0].value as f64, o[1].value as f64, o[2].value as f64],
                None => [0.0; 3],
            };
            let pos: Vec<P> = pos.iter().map(|p| [p[0] + o[0], p[1] + o[1], p[2] + o[2]]).collect();
            let tol = c.tolerance.value;
            // Grid of the original points, cell = 4 tolerances.
            let cell = tol * 4.0;
            let key = |p: &P| [(p[0] / cell).floor() as i64, (p[1] / cell).floor() as i64, (p[2] / cell).floor() as i64];
            let mut grid: HashMap<[i64; 3], Vec<P>> = HashMap::new();
            for p in orig {
                grid.entry(key(p)).or_default().push(*p);
            }
            let (mut w1, mut w3, mut fr) = (0usize, 0usize, 0usize);
            for p in &pos {
                let kk = key(p);
                let mut best = f64::MAX;
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        for dz in -1..=1 {
                            if let Some(l) = grid.get(&[kk[0] + dx, kk[1] + dy, kk[2] + dz]) {
                                for q in l {
                                    let d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt();
                                    best = best.min(d);
                                }
                            }
                        }
                    }
                }
                if best <= 1.0 * tol {
                    w1 += 1;
                } else if best <= 3.0 * tol {
                    w3 += 1;
                } else {
                    fr += 1;
                }
            }
            total += pos.len();
            within1 += w1;
            within3 += w3;
            far += fr;
            if fr > 0 {
                bad_meshes += 1;
            }
            if verbose || fr > 0 {
                let (ba, bb) = (bbox(orig), bbox(&pos));
                println!(
                    "#{i} tris {} points {} (plain {}) tol {tol} within 1 tol {w1}, 1-3 tol {w3}, far {fr} | bits {}/{} check {} | bbox plain [{:.2} {:.2} {:.2}]..[{:.2} {:.2} {:.2}] decoded [{:.2} {:.2} {:.2}]..[{:.2} {:.2} {:.2}]",
                    tris.len(), pos.len(), orig.len(), bits.0, bits.1, check.as_deref().unwrap_or("ok"),
                    ba.0[0], ba.0[1], ba.0[2], ba.1[0], ba.1[1], ba.1[2], bb.0[0], bb.0[1], bb.0[2], bb.1[0], bb.1[1], bb.1[2]
                );
            }
        }
    }
    println!("meshes {k} (plain {}), with far points {bad_meshes} | points {total}: within 1 tol {within1}, 1-3 tol {within3}, far {far}", plain.len());
}
