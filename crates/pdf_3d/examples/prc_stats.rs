//! Dev probe: decodes every .prc file of a directory and prints one line per
//! file: outcome, counts, and for highly compressed tessellation how
//! regular the rebuilt meshes are.
//!
//!     cargo run --release -p pdf_3d --example prc_stats -- <dir> [name-filter]
//!
//! Columns of a compressed mesh check: triangles, irregular edges met while
//! decoding, share of edges with exactly two triangles, share of edges with
//! more than two, and the largest distance (in tolerances) of a point of a
//! planar face from that face's plane.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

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
struct Check {
    meshes: usize,
    failed: usize,
    tris: usize,
    faults: usize,
    edges: usize,
    two: usize,
    over: usize,
    /// Planar faces checked and those with a point off the plane.
    planar: usize,
    off_plane: usize,
    worst: String,
}

fn check(bytes: &[u8]) -> Option<Check> {
    let opts = prc::common::ParsingOptions { verbose: false, all: false, globals: true, tree: true, tess: true, geom: false, extgeom: false, schema: true, modelfile: true, dump_attachments: false };
    let p = prc::common::prc_describe(bytes, "x.prc", &opts).ok()?;
    let mut c = Check::default();
    let mut nth = 0usize;
    let mut worst = 0.0f64;
    for f in &p.fsi {
        for t in &f.tess.tess {
            let Tess::tess_3d_compressed(t) = &t.id_concrete else { continue };
            nth += 1;
            c.meshes += 1;
            let Ok((pos, tris, faults, _, _)) = pdf_3d::prc::debug_decode_compressed(t) else {
                c.failed += 1;
                continue;
            };
            c.tris += tris.len();
            c.faults += faults;
            let mut und: HashMap<(u32, u32), u32> = HashMap::new();
            for t in &tris {
                if t[0] == t[1] || t[1] == t[2] || t[0] == t[2] {
                    continue;
                }
                for k in 0..3 {
                    let (x, y) = (t[k], t[(k + 1) % 3]);
                    *und.entry((x.min(y), x.max(y))).or_default() += 1;
                }
            }
            c.edges += und.len();
            c.two += und.values().filter(|v| **v == 2).count();
            c.over += und.values().filter(|v| **v > 2).count();
            // Planar faces: all points in the plane of the largest triangle.
            let planar = t.is_face_planar.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]);
            let mut by_face: HashMap<i32, Vec<usize>> = HashMap::new();
            for (i, f) in t.triangle_face_array.a.iter().enumerate() {
                if usize::try_from(*f).ok().and_then(|f| planar.get(f)).copied().unwrap_or(false) {
                    by_face.entry(*f).or_default().push(i);
                }
            }
            let tol = t.tolerance.value;
            let mut bad_here = 0;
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
                let dev = list.iter().flat_map(|&i| tris[i]).map(|v| dot(sub(pos[v as usize], best.2), best.1).abs()).fold(0.0, f64::max) / tol;
                c.planar += 1;
                if dev > 50.0 {
                    c.off_plane += 1;
                    bad_here += 1;
                }
            }
            let score = faults as f64 / tris.len().max(1) as f64 + bad_here as f64;
            if score > worst {
                worst = score;
                c.worst = format!("mesh#{} tris {} faults {faults} off-plane {bad_here}", nth - 1, tris.len());
            }
        }
    }
    Some(c)
}

fn main() {
    let dir = std::env::args().nth(1).expect("directory");
    let filter = std::env::args().nth(2).unwrap_or_default();
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "prc") && p.to_string_lossy().contains(&filter)).collect();
    files.sort();
    let next = AtomicUsize::new(0);
    let lines = Mutex::new(Vec::new());
    let raw = std::env::var_os("PRC_RAW").is_some();
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map(|n| n.get().min(6)).unwrap_or(4) {
            std::thread::Builder::new()
                .stack_size(64 << 20)
                .spawn_scoped(s, || loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = files.get(i) else { break };
                    let name = path.file_name().unwrap().to_string_lossy().to_string();
                    let Ok(bytes) = std::fs::read(path) else { continue };
                    let start = std::time::Instant::now();
                    let mut line = match pdf_3d::prc::load(&bytes) {
                        Ok(m) => format!(
                            "{name}\tok\ttris={}\tinst={}\tnodes={}\tplain={}\tcomp={}\tcomp_failed={}\texact_only={}\twarn={:?}",
                            m.scene.triangle_count(),
                            m.scene.instances.len(),
                            m.scene.tree.len(),
                            m.summary.tess_plain,
                            m.summary.tess_compressed,
                            m.summary.bodies_compressed_failed,
                            m.summary.bodies_exact_only,
                            m.scene.warnings
                        ),
                        Err(e) => format!("{name}\t{}\t{e}", e.code()),
                    };
                    line.push_str(&format!("\t{}ms", start.elapsed().as_millis()));
                    if raw {
                        if let Ok(Some(c)) = std::panic::catch_unwind(|| check(&bytes)) {
                            if c.meshes > 0 {
                                line.push_str(&format!(
                                    "\tCOMP meshes={} failed={} tris={} faults={} two={:.4} over={:.4} planar={} off_plane={} worst=[{}]",
                                    c.meshes,
                                    c.failed,
                                    c.tris,
                                    c.faults,
                                    c.two as f64 / c.edges.max(1) as f64,
                                    c.over as f64 / c.edges.max(1) as f64,
                                    c.planar,
                                    c.off_plane,
                                    c.worst
                                ));
                            }
                        }
                    }
                    println!("{line}");
                    lines.lock().unwrap().push(line);
                })
                .unwrap();
        }
    });
}
