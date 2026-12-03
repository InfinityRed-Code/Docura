//! Reduce the fonts of a PDF and set its document information without
//! converting it, as the virtual printer does with the PDF of a print job.
//!
//! ```text
//! cargo run --release -p pdf_pdfa --example pdf_reduce -- <in.pdf> <out.pdf>
//! ```

use pdf_pdfa::{reduce, ReduceOptions};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output] = args.as_slice() else {
        eprintln!("usage: pdf_reduce <in.pdf> <out.pdf>");
        std::process::exit(2);
    };
    let bytes = std::fs::read(input).unwrap_or_else(|e| {
        eprintln!("{input}: {e}");
        std::process::exit(1);
    });
    let t = std::time::Instant::now();
    match reduce(&bytes, &ReduceOptions { producer: Some("Docura PDF".into()), ..Default::default() }) {
        Ok(out) => {
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            std::fs::write(output, &out.bytes).unwrap_or_else(|e| {
                eprintln!("{output}: {e}");
                std::process::exit(1);
            });
            println!("{ms:.0} ms, {} → {} bytes, {} fonts reduced ({} bytes), title: {:?}", bytes.len(), out.bytes.len(), out.fonts_reduced, out.font_bytes_saved, out.title);
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
