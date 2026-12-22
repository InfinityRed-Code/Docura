//! Rendering for the screen (issue #90): with `lcd` the text is
//! anti-aliased per colour stripe, in the order of an RGB panel; without it,
//! and in every render that is not for the screen, in grey. Whole page and
//! region.
//!
//! One test function only: PDFium tests of one binary must not run in
//! parallel.

use lopdf::{dictionary, Document, Object, Stream};
use pdf_core::{PdfEngine, RenderRequest, RenderedPage};
use pdf_pdfium::PdfiumEngine;
use pdf_types::{PageIndex, Rotation, ZoomLevel};

/// One page of black text on white.
fn text_page() -> Vec<u8> {
    let mut d = Document::with_version("1.5");
    let pages_id = d.new_object_id();
    let font = d.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let mut content = String::from("BT /F1 9 Tf 14 TL 40 360 Td ");
    for _ in 0..20 {
        content.push_str("(Hamburgefonstiv will mix quickly, 0123456789) Tj T* ");
    }
    content.push_str("ET");
    let content = d.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page = d.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 300.into(), 400.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } }, "Contents" => content,
    });
    d.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
    let catalog = d.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    d.trailer.set("Root", catalog);
    let mut out = Vec::new();
    d.save_to(&mut out).unwrap();
    out
}

/// (pixels that are not white, pixels with a colour cast, coloured pixels
/// left of a glyph edge that are warm, such pixels that are cold).
fn colours(r: &RenderedPage) -> (usize, usize, usize, usize) {
    let w = r.width_px as usize;
    let px = |x: usize, y: usize| &r.rgba[(y * w + x) * 4..(y * w + x) * 4 + 3];
    let light = |p: &[u8]| (p[0] as u32 + p[1] as u32 + p[2] as u32) / 3;
    let (mut ink, mut cast, mut warm, mut cold) = (0, 0, 0, 0);
    for y in 0..r.height_px as usize {
        for x in 1..w - 1 {
            let p = px(x, y);
            if light(p) < 250 {
                ink += 1;
            }
            if p[0].abs_diff(p[2]) <= 24 {
                continue;
            }
            cast += 1;
            // White on the left, ink on the right: the left edge of a stem.
            if light(px(x - 1, y)) > 235 && light(px(x + 1, y)) < 140 {
                if p[0] > p[2] {
                    warm += 1;
                } else {
                    cold += 1;
                }
            }
        }
    }
    (ink, cast, warm, cold)
}

#[test]
fn text_for_the_screen_is_antialiased_per_colour_stripe_on_request() {
    let engine = PdfiumEngine::new().expect("pdfium");
    let document = engine.open_bytes(text_page()).expect("open");
    let req = RenderRequest { document, page: PageIndex(0), zoom: ZoomLevel(1.0), rotation: Rotation::R0 };

    // Not for the screen (export, print, thumbnails): grey only.
    let plain = engine.render(req).unwrap();
    let (ink, cast, ..) = colours(&plain);
    assert!(ink > 2000 && cast == 0, "{ink} {cast}");
    // For the screen without sub-pixel text: the very same bitmap.
    let grey = engine.render_screen(req, false).unwrap();
    assert_eq!((grey.width_px, grey.height_px), (plain.width_px, plain.height_px));
    assert!(grey.rgba.as_chunks::<4>().0.iter().zip(plain.rgba.as_chunks::<4>().0).all(|(a, b)| a[..3] == b[..3]));
    // With it: colour fringes, red towards the left of a stem (RGB panel).
    let lcd = engine.render_screen(req, true).unwrap();
    assert_eq!((lcd.width_px, lcd.height_px), (plain.width_px, plain.height_px));
    let (ink, cast, warm, cold) = colours(&lcd);
    assert!(ink > 2000 && cast * 3 > ink && warm > 100 && cold == 0, "{ink} {cast} {warm} {cold}");

    // The region renderer: the same three cases.
    let (x, y, w, h) = (30, 30, 200, 150);
    let plain = engine.render_region(req, x, y, w, h).unwrap();
    assert_eq!(colours(&plain).1, 0);
    let grey = engine.render_region_screen(req, x, y, w, h, false).unwrap();
    assert!(grey.rgba.as_chunks::<4>().0.iter().zip(plain.rgba.as_chunks::<4>().0).all(|(a, b)| a[..3] == b[..3]));
    let lcd = engine.render_region_screen(req, x, y, w, h, true).unwrap();
    assert_eq!((lcd.width_px, lcd.height_px), (w, h));
    let (ink, cast, warm, cold) = colours(&lcd);
    assert!(ink > 500 && cast * 3 > ink && warm > 30 && cold == 0, "{ink} {cast} {warm} {cold}");
    // A region shows what the whole page shows there.
    let page = engine.render_screen(req, true).unwrap();
    let pw = page.width_px as usize;
    for row in 0..h as usize {
        let a = &lcd.rgba[row * w as usize * 4..(row + 1) * w as usize * 4];
        let start = ((row + y as usize) * pw + x as usize) * 4;
        let b = &page.rgba[start..start + w as usize * 4];
        assert!(a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).all(|(p, q)| p[..3] == q[..3]), "row {row}");
    }
}
