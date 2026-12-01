//! Dev probe: decodes every highly compressed tessellation of the given
//! .prc files (or of a list file with one path per line, `@list.txt`) and
//! checks how regular the rebuilt meshes are.
//!
//!     cargo run --release -p pdf_3d --example prc_compressed_check -- [-v] <file.prc|@list.txt>...
//!
//! Per mesh: triangles, the decoder's irregularity score (0 = clean), edges
//! used twice in the same direction (winding breaks), edges with more than
//! two triangles, share of edges with exactly two triangles, planar faces
//! and those with a point off their plane (> 20 tolerances), normal bits
//! read/present, triangles without area that were tried both ways.

use std::collections::HashMap;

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

#[derive(Default)]
struct Sum {
    meshes: usize,
    failed: usize,
    tris: usize,
    clean: usize,
    score: usize,
    dups: usize,
    over: usize,
    edges: usize,
    two: usize,
    planar: usize,
    off: usize,
    bits_exact: usize,
    with_bits: usize,
    decided: usize,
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
    let mut sum = Sum::default();
    let start = std::time::Instant::now();
    for path in &files {
        let Ok(bytes) = std::fs::read(path) else { continue };
        let opts = prc::common::ParsingOptions { verbose: false, all: false, globals: true, tree: true, tess: true, geom: false, extgeom: false, schema: true, modelfile: true, dump_attachments: false };
        let Ok(p) = prc::common::prc_describe(&bytes, "x.prc", &opts) else { continue };
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let mut k = 0usize;
        for f in &p.fsi {
            for t in &f.tess.tess {
                let Tess::tess_3d_compressed(c) = &t.id_concrete else { continue };
                k += 1;
                sum.meshes += 1;
                let (pos, tris, score, bits, decided) = match pdf_3d::prc::debug_decode_compressed(c) {
                    Ok(r) => r,
                    Err(e) => {
                        sum.failed += 1;
                        println!("{name} #{} ERR {e}", k - 1);
                        continue;
                    }
                };
                let mut dir: HashMap<(u32, u32), u32> = HashMap::new();
                let mut und: HashMap<(u32, u32), u32> = HashMap::new();
                for t in &tris {
                    if t[0] == t[1] || t[1] == t[2] || t[0] == t[2] {
                        continue;
                    }
                    for k in 0..3 {
                        let (x, y) = (t[k], t[(k + 1) % 3]);
                        *dir.entry((x, y)).or_default() += 1;
                        *und.entry((x.min(y), x.max(y))).or_default() += 1;
                    }
                }
                let dups: usize = dir.values().filter(|v| **v > 1).map(|v| *v as usize - 1).sum();
                let over = und.values().filter(|v| **v > 2).count();
                let two = und.values().filter(|v| **v == 2).count();
                let planar = c.is_face_planar.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]);
                let mut by_face: HashMap<i32, Vec<usize>> = HashMap::new();
                for (i, f) in c.triangle_face_array.a.iter().enumerate() {
                    if usize::try_from(*f).ok().and_then(|f| planar.get(f)).copied().unwrap_or(false) {
                        by_face.entry(*f).or_default().push(i);
                    }
                }
                let (mut pl, mut off) = (0, 0);
                for list in by_face.values() {
                    let mut best = (0.0, [0.0; 3], [0.0; 3]);
                    for &i in list {
                        let [a, b, d] = tris[i].map(|v| pos[v as usize]);
                        let n = cross(sub(b, a), sub(d, a));
                        let l = dot(n, n).sqrt();
                        if l > best.0 {
                            best = (l, [n[0] / l, n[1] / l, n[2] / l], a);
                        }
                    }
                    if best.0 <= 0.0 {
                        continue;
                    }
                    let dev = list.iter().flat_map(|&i| tris[i]).map(|v| dot(sub(pos[v as usize], best.2), best.1).abs()).fold(0.0, f64::max) / c.tolerance.value;
                    pl += 1;
                    if dev > 20.0 {
                        off += 1;
                    }
                }
                let clean = score == 0 && over == 0 && off == 0;
                sum.tris += tris.len();
                sum.clean += clean as usize;
                sum.score += score;
                sum.dups += dups;
                sum.over += over;
                sum.edges += und.len();
                sum.two += two;
                sum.planar += pl;
                sum.off += off;
                if bits.1 > 0 {
                    sum.with_bits += 1;
                    sum.bits_exact += (bits.0 == bits.1) as usize;
                }
                sum.decided += decided;
                if verbose || !clean {
                    println!(
                        "{name} #{} tris {} score {score} dups {dups} over {over} two {:.3} planar {pl} off {off} bits {}/{} decided {decided}{}",
                        k - 1,
                        tris.len(),
                        two as f64 / und.len().max(1) as f64,
                        bits.0,
                        bits.1,
                        if c.must_recalculate_normals.value { " recalc" } else { "" }
                    );
                }
            }
        }
    }
    println!(
        "meshes {} failed {} clean {} | tris {} score {} dups {} ({:.4}) over {} two {:.4} | planar {} off {} | bits exact {}/{} | decided {} | {:.1}s",
        sum.meshes,
        sum.failed,
        sum.clean,
        sum.tris,
        sum.score,
        sum.dups,
        sum.dups as f64 / sum.tris.max(1) as f64,
        sum.over,
        sum.two as f64 / sum.edges.max(1) as f64,
        sum.planar,
        sum.off,
        sum.bits_exact,
        sum.with_bits,
        sum.decided,
        start.elapsed().as_secs_f64()
    );
}
