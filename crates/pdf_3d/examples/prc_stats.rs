//! Dev probe: decodes every .prc file of a directory and prints one line per
//! file: outcome, counts, and for highly compressed tessellation how
//! regular the rebuilt meshes are.
//!
//!     cargo run --release -p pdf_3d --example prc_stats -- <dir> [name-filter]
//!
//! With `--partial`, models are loaded with `LoadOptions { partial: true }`
//! (bodies whose compressed mesh fails the check are left out).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;


fn main() {
    let partial = std::env::args().any(|a| a == "--partial");
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--partial").collect();
    let dir = args.first().expect("directory").clone();
    let filter = args.get(1).cloned().unwrap_or_default();
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "prc") && p.to_string_lossy().contains(&filter)).collect();
    files.sort();
    let next = AtomicUsize::new(0);
    let lines = Mutex::new(Vec::new());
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
                    let mut line = match pdf_3d::prc::load_with(&bytes, &pdf_3d::prc::LoadOptions { partial }) {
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
                    println!("{line}");
                    lines.lock().unwrap().push(line);
                })
                .unwrap();
        }
    });
}
