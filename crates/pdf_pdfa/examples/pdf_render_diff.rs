//! Render two PDFs with PDFium and compare them page by page: number of
//! differing pixels, largest channel difference, SSIM (luminance) and PSNR
//! (RGB). For checking that a conversion shows what its source shows.
//!
//! ```text
//! cargo run --release -p pdf_pdfa --example pdf_render_diff -- <a.pdf> <b.pdf> [zoom]
//! ```
//!
//! Exit code 1 when a page differs in size or the page counts differ.

use pdf_core::{PdfEngine, RenderRequest};
use pdf_pdfa::{psnr, ssim};
use pdf_types::{PageIndex, Rotation, ZoomLevel};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: pdf_render_diff <a.pdf> <b.pdf> [zoom]");
        std::process::exit(2);
    }
    let zoom: f32 = args.get(2).and_then(|z| z.parse().ok()).unwrap_or(1.5);
    let engine = pdf_pdfium::PdfiumEngine::new().expect("pdfium");
    let open = |p: &String| {
        engine
            .open_bytes(std::fs::read(p).expect("read"))
            .expect("open")
    };
    let (a, b) = (open(&args[0]), open(&args[1]));
    let (na, nb) = (engine.page_count(a).unwrap(), engine.page_count(b).unwrap());
    if na != nb {
        println!("page counts differ: {na} and {nb}");
        std::process::exit(1);
    }
    let (mut worst_ssim, mut worst_psnr, mut changed, mut bad) =
        (1.0f64, f64::INFINITY, 0u32, false);
    for i in 0..na {
        let render = |d| {
            engine
                .render(RenderRequest {
                    document: d,
                    page: PageIndex(i),
                    zoom: ZoomLevel(zoom),
                    rotation: Rotation::R0,
                })
                .expect("render")
        };
        let (ra, rb) = (render(a), render(b));
        if (ra.width_px, ra.height_px) != (rb.width_px, rb.height_px) {
            println!(
                "page {}: {}x{} and {}x{}",
                i + 1,
                ra.width_px,
                ra.height_px,
                rb.width_px,
                rb.height_px
            );
            bad = true;
            continue;
        }
        if ra.rgba == rb.rgba {
            continue;
        }
        changed += 1;
        let (mut pixels, mut largest) = (0usize, 0u8);
        let (mut rgb_a, mut rgb_b, mut luma_a, mut luma_b) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (pa, pb) in ra.rgba.as_chunks::<4>().0.iter().zip(rb.rgba.as_chunks::<4>().0) {
            let d = (0..3).map(|k| pa[k].abs_diff(pb[k])).max().unwrap_or(0);
            pixels += (d > 0) as usize;
            largest = largest.max(d);
            rgb_a.extend_from_slice(&pa[..3]);
            rgb_b.extend_from_slice(&pb[..3]);
            let luma = |p: &[u8]| {
                ((299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32 + 500) / 1000) as u8
            };
            luma_a.push(luma(pa));
            luma_b.push(luma(pb));
        }
        let s = ssim(
            &luma_a,
            &luma_b,
            ra.width_px as usize,
            ra.height_px as usize,
        )
        .unwrap_or(1.0);
        let p = psnr(&rgb_a, &rgb_b);
        worst_ssim = worst_ssim.min(s);
        worst_psnr = worst_psnr.min(p);
        println!("page {}: {pixels} pixels differ ({:.3} %), largest difference {largest}, SSIM {s:.4}, PSNR {p:.1} dB", i + 1, pixels as f64 * 100.0 / luma_a.len() as f64);
    }
    println!(
        "{na} pages, {changed} differ; worst SSIM {worst_ssim:.4}, worst PSNR {worst_psnr:.1} dB"
    );
    if bad {
        std::process::exit(1);
    }
}
