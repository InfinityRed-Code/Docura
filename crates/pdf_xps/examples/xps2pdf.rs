//! Convert XPS files to PDF:
//!
//! ```text
//! xps2pdf <in.xps> [out.pdf]
//! xps2pdf --dir <in-dir> <out-dir>       every .xps file of a directory
//! xps2pdf --bench <n> <in.xps> <out.pdf> convert n times, print the times
//! ```

use std::path::{Path, PathBuf};
use std::time::Instant;

fn one(input: &Path, output: &Path, opts: &pdf_xps::Options) -> bool {
    let data = match std::fs::read(input) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{}: {e}", input.display());
            return false;
        }
    };
    let t = Instant::now();
    match pdf_xps::convert(&data, opts) {
        Ok(out) => {
            let ms = t.elapsed().as_millis();
            println!(
                "{}: {} page(s), {} -> {} bytes, {} ms",
                input.display(),
                out.pages,
                data.len(),
                out.pdf.len(),
                ms
            );
            for w in &out.warnings {
                println!("  warning: {w}");
            }
            if let Err(e) = std::fs::write(output, &out.pdf) {
                eprintln!("{}: {e}", output.display());
                return false;
            }
            true
        }
        Err(e) => {
            println!(
                "{}: FAILED after {} ms: {e}",
                input.display(),
                t.elapsed().as_millis()
            );
            false
        }
    }
}

/// Convert `runs` times; prints `pages bytes first_ms median_ms`.
fn bench(runs: usize, input: &Path, output: &Path, opts: &pdf_xps::Options) -> bool {
    let Ok(data) = std::fs::read(input) else {
        eprintln!("{}: cannot read", input.display());
        return false;
    };
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..runs.max(2) {
        let t = Instant::now();
        match pdf_xps::convert(&data, opts) {
            Ok(out) => {
                times.push(t.elapsed().as_secs_f64() * 1000.0);
                last = Some(out);
            }
            Err(e) => {
                println!("FAILED {e}");
                return false;
            }
        }
    }
    let out = last.unwrap();
    let first = times[0];
    let mut rest = times[1..].to_vec();
    rest.sort_by(|a, b| a.total_cmp(b));
    let median = rest[rest.len() / 2];
    let _ = std::fs::write(output, &out.pdf);
    println!("{} {} {:.1} {:.1}", out.pages, out.pdf.len(), first, median);
    true
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = pdf_xps::Options::default();
    let ok = match args.as_slice() {
        [flag, n, input, output] if flag == "--bench" => bench(
            n.parse().unwrap_or(5),
            Path::new(input),
            Path::new(output),
            &opts,
        ),
        [flag, dir, out] if flag == "--dir" => {
            let _ = std::fs::create_dir_all(out);
            let mut all = true;
            let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
                .map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).collect())
                .unwrap_or_default();
            files.sort();
            for f in files
                .iter()
                .filter(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("xps")))
            {
                let o = Path::new(out)
                    .join(f.file_stem().unwrap())
                    .with_extension("pdf");
                all &= one(f, &o, &opts);
            }
            all
        }
        [input] => one(
            Path::new(input),
            &Path::new(input).with_extension("pdf"),
            &opts,
        ),
        [input, output] => one(Path::new(input), Path::new(output), &opts),
        _ => {
            eprintln!(
                "usage: xps2pdf <in.xps> [out.pdf] | --dir <in> <out> | --bench <n> <in> <out>"
            );
            false
        }
    };
    std::process::exit(if ok { 0 } else { 1 });
}
