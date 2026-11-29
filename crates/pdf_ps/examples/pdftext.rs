//! Print the text PDFium extracts from a PDF, page by page (for checking
//! conversions by hand).

use pdf_core::PdfEngine;
use pdf_types::PageIndex;

fn main() {
    let path = std::env::args().nth(1).expect("usage: pdftext <file.pdf>");
    let e = pdf_pdfium::PdfiumEngine::new().expect("pdfium");
    let doc = e.open_bytes(std::fs::read(path).expect("read")).expect("open");
    for p in 0..e.page_count(doc).unwrap_or(0) {
        let runs = e.page_text_layout(doc, PageIndex(p)).unwrap_or_default();
        println!("--- page {} ---", p + 1);
        println!("{}", runs.into_iter().map(|t| t.text).collect::<Vec<_>>().join(" "));
    }
}
