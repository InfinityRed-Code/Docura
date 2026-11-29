//! Dev probe: decode .prc files (or every .prc of a directory) and print
//! what came out.
//!
//!     cargo run --release -p pdf_3d --example prc_stats -- file.prc|dir...

use pdf_3d::prc;

fn main() {
    let mut files = Vec::new();
    for arg in std::env::args().skip(1) {
        let p = std::path::PathBuf::from(&arg);
        if p.is_dir() {
            let mut inside: Vec<_> = std::fs::read_dir(&p)
                .expect("read dir")
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e == "prc"))
                .collect();
            inside.sort();
            files.extend(inside);
        } else {
            files.push(p);
        }
    }
    let mut tally: std::collections::BTreeMap<String, usize> = Default::default();
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let bytes = std::fs::read(&path).expect("read");
        let t = std::time::Instant::now();
        match prc::load(&bytes) {
            Ok(m) => {
                *tally.entry("ok".into()).or_default() += 1;
                let s = &m.summary;
                println!(
                    "OK\t{name}\t{}KB\t{:?}\tv{} tris={} inst={} nodes={} geo={} mat={} bodies={} exact-only={} compr-failed={} tess={}/{}c/{}w/{}m bounds={:?} {:?}",
                    bytes.len() / 1024,
                    t.elapsed(),
                    s.version,
                    m.scene.triangle_count(),
                    m.scene.instances.len(),
                    m.scene.tree.len(),
                    m.scene.geometries.len(),
                    m.scene.materials.len(),
                    s.bodies_with_mesh,
                    s.bodies_exact_only,
                    s.bodies_compressed_failed,
                    s.tess_plain,
                    s.tess_compressed,
                    s.tess_wire,
                    s.tess_markup,
                    m.scene.bounds,
                    m.scene.warnings
                );
            }
            Err(e) => {
                *tally.entry(e.code().into()).or_default() += 1;
                println!("ERR\t{name}\t{}KB\t{:?}\t{} ({e})", bytes.len() / 1024, t.elapsed(), e.code());
            }
        }
    }
    println!("{tally:?}");
}
