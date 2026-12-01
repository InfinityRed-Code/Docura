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

thread_local! { static DEVH: std::cell::RefCell<[usize; 5]> = const { std::cell::RefCell::new([0; 5]) }; }
thread_local! { static ORTHO_BY_CLEAN: std::cell::RefCell<[(usize, usize, usize); 2]> = const { std::cell::RefCell::new([(0, 0, 0); 2]) }; }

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
    pdf_3d::prc::debug_f32pos(std::env::var_os("F32POS").is_some());
    pdf_3d::prc::debug_xmode(std::env::var("XMODE").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
    pdf_3d::prc::debug_pos32(std::env::var_os("POS32").is_some());
    pdf_3d::prc::debug_planev(std::env::var_os("PLANEV").is_some());
    pdf_3d::prc::debug_ortho2(std::env::var_os("ORTHO2").is_some());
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
                let trace = std::env::var("TRACE").ok().and_then(|v| { let (m, r) = v.split_once(':')?; let (lo, hi) = r.split_once('-')?; (m.parse::<usize>().ok()? == k - 1).then_some((lo.parse().ok()?, hi.parse().ok()?)) });
                pdf_3d::prc::debug_trace_compressed(trace);
                let force: Vec<usize> = std::env::var("FORCE").ok().and_then(|v| { let (m, r) = v.split_once(':')?; (m.parse::<usize>().ok()? == k - 1).then(|| r.split(',').filter_map(|x| x.parse().ok()).collect()) }).unwrap_or_default();
                pdf_3d::prc::debug_force_compressed(force);
                pdf_3d::prc::debug_ortho_count();
                let (pos, tris, score, bits, decided) = match pdf_3d::prc::debug_decode_compressed(c) {
                    Ok(r) => r,
                    Err(e) => {
                        sum.failed += 1;
                        println!("{name} #{} ERR {e}", k - 1);
                        continue;
                    }
                };
                if std::env::var("DUMPM").ok().and_then(|v| v.parse::<usize>().ok()) == Some(k - 1) {
                    for (i, q) in pos.iter().enumerate() { eprintln!("p{i} {:.6} {:.6} {:.6}", q[0], q[1], q[2]); }
                    for (i, t) in tris.iter().enumerate() { eprintln!("t{i} {} {} {} f{}", t[0], t[1], t[2], c.triangle_face_array.a[i]); }
                }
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
                    // Area-weighted normal of the face (robust against slivers),
                    // measured through the centroid of its points.
                    let mut nsum = [0.0f64; 3];
                    let mut cen = [0.0f64; 3];
                    let mut cnt = 0.0;
                    for &i in list {
                        let [a, b, d] = tris[i].map(|v| pos[v as usize]);
                        let n = cross(sub(b, a), sub(d, a));
                        for k in 0..3 { nsum[k] += n[k]; cen[k] += a[k] + b[k] + d[k]; }
                        cnt += 3.0;
                    }
                    let l = dot(nsum, nsum).sqrt();
                    if l <= 0.0 {
                        continue;
                    }
                    let best = (l, [nsum[0] / l, nsum[1] / l, nsum[2] / l], [cen[0] / cnt, cen[1] / cnt, cen[2] / cnt]);
                    let dev = list.iter().flat_map(|&i| tris[i]).map(|v| dot(sub(pos[v as usize], best.2), best.1).abs()).fold(0.0, f64::max) / c.tolerance.value;
                    pl += 1;
                    DEVH.with(|h| { let b = if dev <= 2.0 { 0 } else if dev <= 5.0 { 1 } else if dev <= 20.0 { 2 } else if dev <= 100.0 { 3 } else { 4 }; h.borrow_mut()[b] += 1; });
                    if dev > 20.0 {
                        off += 1;
                        if std::env::var_os("OFFV").is_some() {
                            let worst: Vec<(usize, f64)> = list.iter().map(|&i| (i, tris[i].iter().map(|&v| dot(sub(pos[v as usize], best.2), best.1).abs()).fold(0.0, f64::max) / c.tolerance.value)).filter(|x| x.1 > 20.0).take(6).collect();
                            println!("  OFF #{} face tris {} first {:?} dev {dev:.0} worst {worst:?}", k - 1, list.len(), &list[..list.len().min(4)]);
                        }
                    }
                }
                let clean = over == 0 && off == 0 && bits.0 == bits.1;
                let oc = pdf_3d::prc::debug_ortho_count();
                ORTHO_BY_CLEAN.with(|o| { let mut o = o.borrow_mut(); o[clean as usize].0 += oc; o[clean as usize].1 += 1; o[clean as usize].2 += (oc > 0) as usize; });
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
    DEVH.with(|h| println!("planar face deviation (tol) <=2, <=5, <=20, <=100, >100: {:?}", h.borrow()));
    ORTHO_BY_CLEAN.with(|o| println!("ortho frames (count, meshes, meshes with any) [unclean, clean]: {:?}", o.borrow()));
    println!("same-planar-face children |z| histogram by frame sine bucket (<.05, <.2, <.5, rest) x |z| 0,1,2,3,4+: {:?}", pdf_3d::prc::debug_zstat());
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
