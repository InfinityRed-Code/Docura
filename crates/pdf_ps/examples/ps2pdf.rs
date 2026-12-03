//! Convert PostScript files to PDF:
//!
//! ```text
//! ps2pdf <in.ps> [out.pdf]
//! ps2pdf --dir <in-dir> <out-dir>      every .ps file of a directory
//! ps2pdf --bench <n> <in.ps> <out.pdf> convert n times, print the times
//! ```
//!
//! `--no-fonts`: do not look up installed fonts (text is then not
//! searchable where the job carries no character codes).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

fn one(input: &Path, output: &Path, opts: &pdf_ps::Options) -> bool {
    let data = match std::fs::read(input) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{}: {e}", input.display());
            return false;
        }
    };
    let t = Instant::now();
    match pdf_ps::convert(&data, opts) {
        Ok(out) => {
            let ms = t.elapsed().as_millis();
            println!("{}: {} page(s), {} -> {} bytes, {} ms", input.display(), out.pages, data.len(), out.pdf.len(), ms);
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
            println!("{}: FAILED after {} ms: {e}", input.display(), t.elapsed().as_millis());
            false
        }
    }
}

/// Convert `runs` times in this process. Prints one line for scripts:
/// `pages bytes first_ms median_ms`, where the first run includes reading
/// the font directories (once per process, as in the app) and the median is
/// over the runs after it.
fn bench(runs: usize, input: &Path, output: &Path, opts: &pdf_ps::Options) -> bool {
    let Ok(data) = std::fs::read(input) else {
        eprintln!("{}: cannot read", input.display());
        return false;
    };
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..runs.max(2) {
        let t = Instant::now();
        match pdf_ps::convert(&data, opts) {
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
    let Some(out) = last else { return false };
    let first = times[0];
    let mut warm = times[1..].to_vec();
    warm.sort_by(|a, b| a.total_cmp(b));
    println!("{} {} {:.1} {:.1}", out.pages, out.pdf.len(), first, warm[warm.len() / 2]);
    std::fs::write(output, &out.pdf).is_ok()
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let no_fonts = args.iter().any(|a| a == "--no-fonts");
    args.retain(|a| a != "--no-fonts");
    let mut opts = pdf_ps::Options::default();
    if !no_fonts {
        opts.fonts = Some(Arc::new(pdf_ps::DirFonts::system()));
    }
    let ok = match args.as_slice() {
        [flag, dir, out] if flag == "--dir" => {
            let _ = std::fs::create_dir_all(out);
            let mut files: Vec<PathBuf> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "ps")).collect()).unwrap_or_default();
            files.sort();
            let mut all = true;
            for f in files {
                let target = Path::new(out).join(f.file_stem().unwrap_or_default()).with_extension("pdf");
                all &= one(&f, &target, &opts);
            }
            all
        }
        [flag, n, input, output] if flag == "--bench" => bench(n.parse().unwrap_or(5), Path::new(input), Path::new(output), &opts),
        [input] => one(Path::new(input), &Path::new(input).with_extension("pdf"), &opts),
        [input, output] => one(Path::new(input), Path::new(output), &opts),
        _ => {
            eprintln!("usage: ps2pdf <in.ps> [out.pdf] | ps2pdf --dir <in-dir> <out-dir> | ps2pdf --bench <n> <in.ps> <out.pdf>  [--no-fonts]");
            false
        }
    };
    std::process::exit(if ok { 0 } else { 1 });
}
