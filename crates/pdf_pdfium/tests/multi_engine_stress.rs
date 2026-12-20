//! Several engines, on several threads, calling PDFium at the same time.
//!
//! PDFium is one process-wide library and not thread-safe. Every engine
//! must therefore go through one lock for every call into it: open, page
//! load, render, text, editing, saving, close and drop. Before #34 the lock
//! was per engine (and opening a document took no lock at all), so these
//! tests crashed the whole test process (0xc0000409 / segfault) or produced
//! wrong pages.
//!
//! The stress counts can be raised for a soak run:
//! `DOCURA_STRESS_ROUNDS=200 cargo test -p pdf_pdfium --test multi_engine_stress --release`.

use std::sync::{Arc, Barrier};
use std::thread;

use lopdf::{Dictionary, Document, Object, Stream};
use pdf_core::{PdfEngine, RenderRequest};
use pdf_pdfium::PdfiumEngine;
use pdf_types::{PageIndex, Rotation, SearchQuery, TextReplace, ZoomLevel};

const PAGES: usize = 3;

fn rounds(default: usize) -> usize {
    std::env::var("DOCURA_STRESS_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn threads() -> usize {
    thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(4, 8)
}

/// A few pages with enough text, paths and a sticky note that PDFium has
/// real work per call (font loading, text pages, annotation handling).
/// `tag` ends up in the text of every page, so each thread can check that
/// it got its own document back.
fn sample_pdf(tag: &str) -> Vec<u8> {
    let mut d = Document::with_version("1.5");
    let pages_id = d.new_object_id();
    let helv = d.add_object(font("Helvetica"));
    let times = d.add_object(font("Times-Roman"));
    let mut kids = Vec::new();
    for p in 0..PAGES {
        let mut ops = String::new();
        // Paths: a grid of filled, stroked and semi-transparent shapes.
        ops.push_str("q /GS1 gs\n");
        for i in 0..40 {
            let (x, y) = (30 + (i % 8) * 70, 40 + (i / 8) * 60);
            ops.push_str(&format!(
                "{} {} {} rg {x} {y} 60 50 re f {} 0 0 RG 2 w {x} {y} m {} {} l S\n",
                (i % 3) as f32 / 2.0,
                (i % 5) as f32 / 4.0,
                (i % 7) as f32 / 6.0,
                (i % 2) as f32,
                x + 60,
                y + 50
            ));
        }
        ops.push_str("Q\n");
        // Text: many lines in two fonts.
        ops.push_str("BT 0 g\n");
        for line in 0..45 {
            let f = if line % 2 == 0 { "F1" } else { "F2" };
            ops.push_str(&format!(
                "/{f} 11 Tf 1 0 0 1 40 {} Tm (Seite {} Zeile {line} {tag} Lorem ipsum dolor sit amet) Tj\n",
                760 - line * 15,
                p + 1
            ));
        }
        ops.push_str("ET\n");
        let content = d.add_object(Stream::new(Dictionary::new(), ops.into_bytes()));

        let mut gs = Dictionary::new();
        gs.set("Type", Object::Name(b"ExtGState".to_vec()));
        gs.set("ca", Object::Real(0.6));
        gs.set("CA", Object::Real(0.8));
        let mut fonts = Dictionary::new();
        fonts.set("F1", Object::Reference(helv));
        fonts.set("F2", Object::Reference(times));
        let mut gss = Dictionary::new();
        gss.set("GS1", Object::Dictionary(gs));
        let mut res = Dictionary::new();
        res.set("Font", Object::Dictionary(fonts));
        res.set("ExtGState", Object::Dictionary(gss));

        // A sticky note without appearance: drawn by the engine's own icons.
        let mut note = Dictionary::new();
        note.set("Type", Object::Name(b"Annot".to_vec()));
        note.set("Subtype", Object::Name(b"Text".to_vec()));
        note.set(
            "Rect",
            Object::Array(vec![500.into(), 700.into(), 520.into(), 720.into()]),
        );
        note.set("Contents", Object::string_literal(format!("note {p}")));
        note.set(
            "C",
            Object::Array(vec![1.into(), Object::Real(0.8), 0.into()]),
        );
        let note = d.add_object(note);

        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set("Parent", Object::Reference(pages_id));
        page.set("Contents", Object::Reference(content));
        page.set("Resources", Object::Dictionary(res));
        page.set(
            "MediaBox",
            Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()]),
        );
        page.set("Annots", Object::Array(vec![Object::Reference(note)]));
        kids.push(Object::Reference(d.add_object(page)));
    }
    let mut pages = Dictionary::new();
    pages.set("Type", Object::Name(b"Pages".to_vec()));
    pages.set("Count", Object::Integer(kids.len() as i64));
    pages.set("Kids", Object::Array(kids));
    d.objects.insert(pages_id, Object::Dictionary(pages));
    let mut cat = Dictionary::new();
    cat.set("Type", Object::Name(b"Catalog".to_vec()));
    cat.set("Pages", Object::Reference(pages_id));
    let cat = d.add_object(cat);
    d.trailer.set("Root", Object::Reference(cat));
    let mut out = Vec::new();
    d.save_to(&mut out).unwrap();
    out
}

fn font(base: &str) -> Dictionary {
    let mut f = Dictionary::new();
    f.set("Type", Object::Name(b"Font".to_vec()));
    f.set("Subtype", Object::Name(b"Type1".to_vec()));
    f.set("BaseFont", Object::Name(base.as_bytes().to_vec()));
    f
}

fn req(doc: pdf_types::DocumentId, page: u32, zoom: f32) -> RenderRequest {
    RenderRequest {
        document: doc,
        page: PageIndex(page),
        zoom: ZoomLevel(zoom),
        rotation: Rotation::R0,
    }
}

/// Share of dark pixels: the page has text and shapes, so a correct
/// render is neither blank nor solid.
fn ink(rgba: &[u8]) -> f32 {
    let dark = rgba
        .as_chunks::<4>().0.iter()
        .filter(|p| p[0] < 128 && p[1] < 128 && p[2] < 128)
        .count();
    dark as f32 / (rgba.len() / 4) as f32
}

/// Everything a viewer and a background job do with a document, once.
fn work_through(engine: &PdfiumEngine, pdf: &[u8], tag: &str) {
    let doc = engine.open_bytes(pdf.to_vec()).expect("open");
    assert_eq!(engine.page_count(doc).unwrap(), PAGES as u32);
    for p in 0..PAGES as u32 {
        let size = engine.page_size(doc, PageIndex(p)).unwrap();
        assert_eq!((size.width_pt, size.height_pt), (612.0, 792.0));
        let r = engine.render(req(doc, p, 1.0)).expect("render");
        assert_eq!((r.width_px, r.height_px), (612, 792));
        let k = ink(&r.rgba);
        assert!(k > 0.01 && k < 0.9, "page {p} ink {k}");
        let tile = engine
            .render_region(req(doc, p, 2.0), 100, 100, 256, 256)
            .expect("region");
        assert_eq!(tile.rgba.len(), 256 * 256 * 4);
        let text = engine.extract_text(doc, PageIndex(p)).unwrap();
        assert!(
            text.contains(tag),
            "page {p} text lacks {tag}: {:?}",
            &text[..text.len().min(80)]
        );
        let runs = engine.page_text_layout(doc, PageIndex(p)).unwrap();
        assert!(runs.len() >= 45, "page {p}: {} runs", runs.len());
        let _ = engine.page_char_boxes(doc, PageIndex(p)).unwrap();
        let _ = engine.page_links(doc, PageIndex(p)).unwrap();
    }
    let hits = engine
        .search(
            doc,
            &SearchQuery {
                term: tag.into(),
                case_sensitive: true,
                whole_word: false,
            },
        )
        .unwrap();
    assert_eq!(hits.len(), PAGES * 45, "hits for {tag}");
    let _ = engine.outline(doc).unwrap();
    let _ = engine.list_form_fields(doc).unwrap();
    let _ = engine.document_metadata(doc).unwrap();
    let _ = engine.document_permissions(doc).unwrap();
    assert!(engine.save_copy_bytes(doc).unwrap().starts_with(b"%PDF"));

    // Editing: replace a line on a private copy, then load the result.
    let blocks = engine.page_text_blocks(doc, PageIndex(0)).unwrap();
    let line = blocks
        .iter()
        .find(|b| b.text.contains(tag))
        .expect("a line with the tag");
    let edit = TextReplace {
        objects: line.objects.clone(),
        text: format!("edited {tag}"),
        font_size: line.font_size,
        font_family: line.font_family.clone(),
        bold: false,
        italic: false,
        color: [0.0, 0.0, 0.0],
        font_file: None,
        cover: None,
    };
    let edited = engine
        .replace_page_text(doc, PageIndex(0), &edit)
        .expect("replace");
    engine.reload_bytes(doc, edited).expect("reload");
    assert!(engine
        .extract_text(doc, PageIndex(0))
        .unwrap()
        .contains(&format!("edited {tag}")));
    engine.close(doc).unwrap();
}

/// Run `f(thread_index)` on `n` threads that start together. Fails (instead
/// of hanging the test run) when they do not all finish in time, which
/// would mean a deadlock; a panic on a worker fails the test with it.
fn on_threads(n: usize, f: impl Fn(usize) + Send + Sync + 'static) {
    let f = Arc::new(f);
    let start = Arc::new(Barrier::new(n));
    let (tx, rx) = std::sync::mpsc::channel();
    for t in 0..n {
        let (f, start, tx) = (f.clone(), start.clone(), tx.clone());
        thread::spawn(move || {
            start.wait();
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(t)));
            let _ = tx.send(r);
        });
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
    for _ in 0..n {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match rx.recv_timeout(left) {
            Ok(Ok(())) => {}
            Ok(Err(panic)) => std::panic::resume_unwind(panic),
            Err(_) => panic!("worker threads did not finish within 10 minutes (deadlock?)"),
        }
    }
}

/// One engine per thread, as the viewer and the PDF/A rasterizer have in
/// the app; each thread also drops its engine and makes a new one now and
/// then (a conversion makes its rasterizer per run).
#[test]
fn engines_on_parallel_threads_do_not_race() {
    let rounds = rounds(12);
    on_threads(threads(), move |t| {
        let tag = format!("TAG{t:02}X");
        let pdf = sample_pdf(&tag);
        let mut engine = PdfiumEngine::new().expect("pdfium");
        for round in 0..rounds {
            work_through(&engine, &pdf, &tag);
            if round % 4 == 3 {
                // Leave a document open: dropping the engine must close it
                // safely while the others keep working.
                let _ = engine.open_bytes(pdf.clone()).unwrap();
                engine = PdfiumEngine::new().expect("pdfium");
            }
        }
    });
}

/// Several threads on one shared engine (the viewer's): documents opened,
/// edited, reloaded and closed while other documents render.
#[test]
fn one_engine_opens_while_it_renders() {
    let rounds = rounds(12);
    let engine = Arc::new(PdfiumEngine::new().expect("pdfium"));
    on_threads(threads(), move |t| {
        let tag = format!("ONE{t:02}Y");
        let pdf = sample_pdf(&tag);
        for _ in 0..rounds {
            work_through(&engine, &pdf, &tag);
        }
    });
}

/// Opening is where the viewer's own engine raced: documents were parsed
/// before the engine lock was taken, so two tabs opening at once (or one
/// opening while another renders) ran PDFium on two threads. Seen as
/// spurious "open: FormatError" and crashes.
#[test]
fn one_engine_opens_documents_on_parallel_threads() {
    let rounds = rounds(12) * 30;
    let engine = Arc::new(PdfiumEngine::new().expect("pdfium"));
    on_threads(threads(), move |t| {
        let pdf = sample_pdf(&format!("OPEN{t:02}Z"));
        for i in 0..rounds {
            let doc = engine.open_bytes(pdf.clone()).expect("open");
            if t % 2 == 0 && i % 4 == 0 {
                let r = engine.render(req(doc, 0, 0.5)).expect("render");
                assert_eq!((r.width_px, r.height_px), (306, 396));
            }
            engine.close(doc).unwrap();
        }
    });
}

/// A page that is expensive to draw: a few thousand semi-transparent,
/// overlapping shapes (like the transparency pages the PDF/A converter
/// renders as images) under the usual text.
fn heavy_pdf() -> Vec<u8> {
    let mut d = Document::with_version("1.5");
    let pages_id = d.new_object_id();
    let helv = d.add_object(font("Helvetica"));
    let mut ops = String::from("q /GS1 gs\n");
    for i in 0..3000u32 {
        let x = (i * 37) % 560;
        let y = (i * 53) % 740;
        let r = 20 + (i * 7) % 60;
        ops.push_str(&format!(
            "{} {} {} rg {x} {y} m {} {} {} {} {} {} c {} {} l h f\n",
            (i % 3) as f32 / 2.0,
            (i % 5) as f32 / 4.0,
            (i % 7) as f32 / 6.0,
            x + r,
            y + r / 2,
            x + r / 2,
            y + r,
            x,
            y + r,
            x + r / 3,
            y + r / 3
        ));
    }
    ops.push_str("Q BT 0 g\n");
    for line in 0..45 {
        ops.push_str(&format!(
            "/F1 11 Tf 1 0 0 1 40 {} Tm (Heavy line {line} Lorem ipsum dolor sit amet) Tj\n",
            760 - line * 15
        ));
    }
    ops.push_str("ET\n");
    let content = d.add_object(Stream::new(Dictionary::new(), ops.into_bytes()));
    let mut gs = Dictionary::new();
    gs.set("Type", Object::Name(b"ExtGState".to_vec()));
    gs.set("ca", Object::Real(0.4));
    let mut gss = Dictionary::new();
    gss.set("GS1", Object::Dictionary(gs));
    let mut fonts = Dictionary::new();
    fonts.set("F1", Object::Reference(helv));
    let mut res = Dictionary::new();
    res.set("Font", Object::Dictionary(fonts));
    res.set("ExtGState", Object::Dictionary(gss));
    let mut page = Dictionary::new();
    page.set("Type", Object::Name(b"Page".to_vec()));
    page.set("Parent", Object::Reference(pages_id));
    page.set("Contents", Object::Reference(content));
    page.set("Resources", Object::Dictionary(res));
    page.set(
        "MediaBox",
        Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()]),
    );
    let page = d.add_object(page);
    let mut pages = Dictionary::new();
    pages.set("Type", Object::Name(b"Pages".to_vec()));
    pages.set("Count", Object::Integer(1));
    pages.set("Kids", Object::Array(vec![Object::Reference(page)]));
    d.objects.insert(pages_id, Object::Dictionary(pages));
    let mut cat = Dictionary::new();
    cat.set("Type", Object::Name(b"Catalog".to_vec()));
    cat.set("Pages", Object::Reference(pages_id));
    let cat = d.add_object(cat);
    d.trailer.set("Root", Object::Reference(cat));
    let mut out = Vec::new();
    d.save_to(&mut out).unwrap();
    out
}

fn stats(label: &str, mut ms: Vec<f64>) {
    ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pick = |q: f64| ms[((ms.len() - 1) as f64 * q).round() as usize];
    let mean = ms.iter().sum::<f64>() / ms.len() as f64;
    println!(
        "{label}: n={} mean={mean:.2}ms median={:.2}ms p95={:.2}ms max={:.2}ms",
        ms.len(),
        pick(0.5),
        pick(0.95),
        ms[ms.len() - 1]
    );
}

/// The PDF/A rasterizer's work for one page at 300 DPI (open, render,
/// text, close), as one render call or (`band_rows` > 0) in strips with
/// `render_in_bands`. Returns (whole page ms, render ms).
fn background_page(e: &PdfiumEngine, pdf: &[u8], band_rows: u32) -> (f64, f64) {
    let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
    let t = std::time::Instant::now();
    let d = e.open_bytes(pdf.to_vec()).unwrap();
    let r = req(d, 0, 300.0 / 72.0);
    let tr = std::time::Instant::now();
    let page = if band_rows == 0 {
        e.render(r)
    } else {
        e.render_in_bands(r, band_rows)
    }
    .unwrap();
    let render_ms = ms(tr);
    assert_eq!((page.width_px, page.height_px), (2550, 3300));
    let _ = e.page_text_layout(d, PageIndex(0)).unwrap();
    e.close(d).unwrap();
    (ms(t), render_ms)
}

/// Timing, not a pass/fail test:
/// `cargo test -p pdf_pdfium --test multi_engine_stress -- --ignored --nocapture timing`
///
/// 1. Single-engine rendering (the viewer alone): the lock is uncontended.
/// 2. Viewer renders while a second engine works through pages at 300 DPI
///    in a loop (the PDF/A fallback): how long the viewer waits.
///    `DOCURA_TIMING_SINGLE_ONLY` skips this part (for builds without the
///    global lock, where it would crash).
#[test]
#[ignore]
fn timing_viewer_render_with_and_without_background_engine() {
    let viewer_pdf = sample_pdf("VIEW");
    let light = sample_pdf("BACK");
    let heavy = heavy_pdf();
    let viewer = PdfiumEngine::new().unwrap();
    let doc = viewer.open_bytes(viewer_pdf).unwrap();
    let render_viewer = |p: u32| {
        let t = std::time::Instant::now();
        let r = viewer.render(req(doc, p % PAGES as u32, 1.5)).unwrap();
        assert!(r.width_px > 0);
        t.elapsed().as_secs_f64() * 1000.0
    };
    for p in 0..10 {
        render_viewer(p);
    }
    stats(
        "viewer alone: page at 150%",
        (0..300).map(render_viewer).collect(),
    );

    let bg = PdfiumEngine::new().unwrap();
    let jobs: [(&str, &[u8], u32); 4] = [
        ("light page, one render call", &light, 0),
        ("light page, strips of 384 rows", &light, 384),
        ("heavy page, one render call", &heavy, 0),
        ("heavy page, strips of 384 rows", &heavy, 384),
    ];
    for (name, pdf, bands) in jobs {
        let alone: Vec<(f64, f64)> = (0..8).map(|_| background_page(&bg, pdf, bands)).collect();
        stats(
            &format!("background alone, {name}: whole page"),
            alone.iter().map(|a| a.0).collect(),
        );
        stats(
            &format!("background alone, {name}: render"),
            alone.iter().map(|a| a.1).collect(),
        );
        if std::env::var("DOCURA_TIMING_SINGLE_ONLY").is_ok() {
            continue;
        }
        let stop = std::sync::atomic::AtomicBool::new(false);
        thread::scope(|s| {
            s.spawn(|| {
                let mut n = Vec::new();
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    n.push(background_page(&bg, pdf, bands).0);
                }
                stats(
                    &format!("  background {name} while the viewer renders: whole page"),
                    n,
                );
            });
            std::thread::sleep(std::time::Duration::from_millis(200));
            let mut lat = Vec::new();
            for p in 0..60 {
                lat.push(render_viewer(p));
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            stats(
                &format!("  viewer page at 150% while background renders {name}"),
                lat,
            );
        });
    }
}

/// The strips `render_in_bands` stitches are the page `render` draws:
/// same size and the same pixels (text, transparency, sticky-note icon),
/// also for rotated views and strip heights that do not divide the page.
/// At the PDF/A rasterizer's setting (300 DPI, upright) they are identical;
/// at odd zooms a few pixels where transparency is composited in an
/// intermediate bitmap may differ by a few levels, which is all this
/// tolerates.
#[test]
fn banded_render_matches_the_full_render() {
    let engine = PdfiumEngine::new().expect("pdfium");
    for pdf in [sample_pdf("BAND"), heavy_pdf()] {
        let doc = engine.open_bytes(pdf).unwrap();
        for (zoom, rotation, rows, exact) in [
            (300.0 / 72.0, Rotation::R0, 512, true),
            (300.0 / 72.0, Rotation::R0, 333, true),
            (1.37, Rotation::R90, 100, false),
            (2.0, Rotation::R180, 7, false),
            (2.0, Rotation::R270, 4096, true),
        ] {
            let r = RenderRequest {
                document: doc,
                page: PageIndex(0),
                zoom: ZoomLevel(zoom),
                rotation,
            };
            let full = engine.render(r).unwrap();
            let banded = engine.render_in_bands(r, rows).unwrap();
            assert_eq!(
                (banded.width_px, banded.height_px),
                (full.width_px, full.height_px),
                "{zoom} {rotation:?}"
            );
            let diffs: Vec<u8> = full
                .rgba
                .iter()
                .zip(&banded.rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .filter(|&d| d > 0)
                .collect();
            let worst = diffs.iter().copied().max().unwrap_or(0);
            let visible = diffs.iter().filter(|&&d| d > 2).count();
            let case = format!(
                "zoom {zoom} {rotation:?}, {rows} rows: {} of {} bytes differ, {visible} by more than 2, by up to {worst}",
                diffs.len(),
                full.rgba.len()
            );
            println!("{case}");
            if exact {
                // Rounding only.
                assert!(worst <= 1, "{case}");
            } else {
                assert!(worst <= 16 && visible * 10_000 <= full.rgba.len(), "{case}");
            }
        }
        engine.close(doc).unwrap();
    }
}
