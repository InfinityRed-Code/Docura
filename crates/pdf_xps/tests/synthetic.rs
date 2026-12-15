//! XPS documents built in the test: page sizes, text (an OFL font of the
//! repository, obfuscated as the spooler does it), parts in pieces,
//! transparency, gradients, images, broken input.

use std::io::{Cursor, Write};

use lopdf::{Document, Object};

const NS: &str = "http://schemas.microsoft.com/xps/2005/06";
const FONT_GUID: &str = "B2D0F9A3-A929-4807-85B2-0289C10324B1";

fn lato() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../pdf_fonts/fonts/lato/Lato-Regular.ttf"
    ))
    .expect("Lato in pdf_fonts")
}

/// The font as the spooler stores it: first 32 bytes XORed with the GUID.
fn obfuscate(font: &[u8]) -> Vec<u8> {
    const AT: [usize; 16] = [0, 2, 4, 6, 9, 11, 14, 16, 19, 21, 24, 26, 28, 30, 32, 34];
    let k: Vec<u8> = AT
        .iter()
        .map(|a| u8::from_str_radix(&FONT_GUID[*a..*a + 2], 16).unwrap())
        .collect();
    let mut out = font.to_vec();
    for i in 0..32 {
        out[i] ^= k[15 - i % 16];
    }
    out
}

fn png_rgba(w: u32, h: u32) -> Vec<u8> {
    let mut buf = Vec::new();
    {
        let mut e = png::Encoder::new(&mut buf, w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        let mut wr = e.write_header().unwrap();
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                data.extend_from_slice(&[
                    (x * 255 / w) as u8,
                    (y * 255 / h) as u8,
                    128,
                    if x < w / 2 { 255 } else { 64 },
                ]);
            }
        }
        wr.write_image_data(&data).unwrap();
    }
    buf
}

/// A package with these pages; `pieces`: write every part as two pieces,
/// interleaved, as the spooler streams them.
fn package(pages: &[String], pieces: bool) -> Vec<u8> {
    let mut parts: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".into(), br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="fdseq" ContentType="application/vnd.ms-package.xps-fixeddocumentsequence+xml"/><Default Extension="fdoc" ContentType="application/vnd.ms-package.xps-fixeddocument+xml"/><Default Extension="fpage" ContentType="application/vnd.ms-package.xps-fixedpage+xml"/><Default Extension="odttf" ContentType="application/vnd.ms-package.obfuscated-opentype"/><Default Extension="png" ContentType="image/png"/></Types>"#.to_vec()),
        ("_rels/.rels".into(), br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Type="http://schemas.microsoft.com/xps/2005/06/fixedrepresentation" Target="/FixedDocumentSequence.fdseq" Id="R0"/></Relationships>"#.to_vec()),
        ("FixedDocumentSequence.fdseq".into(), format!(r#"<FixedDocumentSequence xmlns="{NS}"><DocumentReference Source="/Documents/1/FixedDocument.fdoc"/></FixedDocumentSequence>"#).into_bytes()),
    ];
    let refs: String = (1..=pages.len())
        .map(|i| format!(r#"<PageContent Source="Pages/{i}.fpage"/>"#))
        .collect();
    parts.push((
        "Documents/1/FixedDocument.fdoc".into(),
        format!(r#"<FixedDocument xmlns="{NS}">{refs}</FixedDocument>"#).into_bytes(),
    ));
    for (i, p) in pages.iter().enumerate() {
        parts.push((
            format!("Documents/1/Pages/{}.fpage", i + 1),
            p.clone().into_bytes(),
        ));
    }
    parts.push((
        format!("Documents/1/Resources/Fonts/{FONT_GUID}.odttf"),
        obfuscate(&lato()),
    ));
    parts.push((
        "Documents/1/Resources/Images/1.png".into(),
        png_rgba(40, 20),
    ));

    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    if pieces {
        // First halves of all parts, then the second halves.
        for (n, d) in &parts {
            z.start_file(format!("{n}/[0].piece"), opt).unwrap();
            z.write_all(&d[..d.len() / 2]).unwrap();
        }
        for (n, d) in &parts {
            z.start_file(format!("{n}/[1].last.piece"), opt).unwrap();
            z.write_all(&d[d.len() / 2..]).unwrap();
        }
    } else {
        for (n, d) in &parts {
            z.start_file(n.as_str(), opt).unwrap();
            z.write_all(d).unwrap();
        }
    }
    z.finish().unwrap().into_inner()
}

fn page(w_mm: f64, h_mm: f64, body: &str) -> String {
    let u = |mm: f64| mm / 25.4 * 96.0;
    format!(
        r#"<FixedPage Width="{}" Height="{}" xmlns="{NS}" xml:lang="de">{body}</FixedPage>"#,
        u(w_mm),
        u(h_mm)
    )
}

/// `Glyphs` for `text` in Lato, glyph indices left to the font's cmap.
fn glyphs(text: &str, x: f64, y: f64) -> String {
    format!(
        r##"<Glyphs Fill="#ff000000" FontUri="/Documents/1/Resources/Fonts/{FONT_GUID}.odttf" FontRenderingEmSize="16" OriginX="{x}" OriginY="{y}" UnicodeString="{text}" />"##
    )
}

fn convert(data: &[u8]) -> pdf_xps::Output {
    pdf_xps::convert(data, &pdf_xps::Options::default()).expect("converts")
}

fn media_boxes(pdf: &[u8]) -> Vec<(i64, i64)> {
    let doc = Document::load_mem(pdf).unwrap();
    doc.page_iter()
        .map(|id| {
            let d = doc.get_dictionary(id).unwrap();
            let mb = d.get(b"MediaBox").unwrap().as_array().unwrap();
            let f = |o: &Object| {
                o.as_float()
                    .map(|v| v as f64)
                    .or_else(|_| o.as_i64().map(|v| v as f64))
                    .unwrap()
            };
            (
                (f(&mb[2]) / 72.0 * 25.4).round() as i64,
                (f(&mb[3]) / 72.0 * 25.4).round() as i64,
            )
        })
        .collect()
}

#[test]
fn free_page_sizes_come_out_exactly() {
    let pages = vec![
        page(500.0, 300.0, ""),
        page(123.0, 456.0, ""),
        page(841.0, 1189.0, ""),
        page(1000.0, 700.0, ""),
    ];
    let out = convert(&package(&pages, false));
    assert_eq!(out.pages, 4);
    assert_eq!(
        media_boxes(&out.pdf),
        vec![(500, 300), (123, 456), (841, 1189), (1000, 700)]
    );
}

#[test]
fn text_is_searchable_and_the_font_a_subset() {
    let body = glyphs("Docura Größe Übermut Straße €", 40.0, 60.0);
    let out = convert(&package(&[page(210.0, 297.0, &body)], false));
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let doc = Document::load_mem(&out.pdf).unwrap();
    let text = doc.extract_text(&[1]).unwrap();
    assert!(text.contains("Docura Größe Übermut Straße €"), "{text}");
    // The embedded font holds only the glyphs used: far smaller than Lato.
    assert!(out.pdf.len() < lato().len() / 3, "{} bytes", out.pdf.len());
}

#[test]
fn parts_in_interleaved_pieces() {
    let body = glyphs("Stücke", 40.0, 60.0);
    let out = convert(&package(
        &[page(210.0, 297.0, &body), page(148.0, 210.0, "")],
        true,
    ));
    assert_eq!(media_boxes(&out.pdf), vec![(210, 297), (148, 210)]);
    assert!(Document::load_mem(&out.pdf)
        .unwrap()
        .extract_text(&[1])
        .unwrap()
        .contains("Stücke"));
}

#[test]
fn paths_transparency_gradients_and_images() {
    let body = r##"
        <Path Data="F1 M 10,10 L 200,10 200,100 10,100 z" Fill="#80ff0000" />
        <Canvas Opacity="0.5" RenderTransform="1,0,0,1,20,20">
            <Path Data="M 0,0 A 50,50 0 1 1 100,0 z" Stroke="#ff0000ff" StrokeThickness="3" StrokeDashArray="2 1" />
        </Canvas>
        <Path Data="M 10,200 h 300 v 100 h -300 z">
            <Path.Fill>
                <LinearGradientBrush StartPoint="10,200" EndPoint="310,200" MappingMode="Absolute">
                    <LinearGradientBrush.GradientStops>
                        <GradientStop Offset="0" Color="#ffffff00" />
                        <GradientStop Offset="0.5" Color="#ff00ff00" />
                        <GradientStop Offset="1" Color="#ff0000ff" />
                    </LinearGradientBrush.GradientStops>
                </LinearGradientBrush>
            </Path.Fill>
        </Path>
        <Path Data="M 10,320 h 200 v 100 h -200 z">
            <Path.Fill>
                <ImageBrush ImageSource="../Resources/Images/1.png" Viewbox="0,0,40,20" ViewboxUnits="Absolute" Viewport="10,320,200,100" ViewportUnits="Absolute" TileMode="None" />
            </Path.Fill>
        </Path>"##;
    let out = convert(&package(&[page(210.0, 297.0, body)], false));
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let doc = Document::load_mem(&out.pdf).unwrap();
    let mut alphas = Vec::new();
    let (mut shading, mut smask) = (false, false);
    for o in doc.objects.values() {
        let d = match o {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => continue,
        };
        if let Ok(a) = d.get(b"ca").and_then(|v| v.as_float()) {
            alphas.push((a * 100.0).round() as i64);
        }
        if d.get(b"ShadingType").and_then(|v| v.as_i64()).ok() == Some(2) {
            shading = true;
            assert_eq!(
                d.get(b"Function")
                    .unwrap()
                    .as_dict()
                    .unwrap()
                    .get(b"FunctionType")
                    .unwrap()
                    .as_i64()
                    .unwrap(),
                3
            );
        }
        if d.get(b"SMask").is_ok() {
            smask = true;
        }
    }
    alphas.sort();
    // Fill #80 (50 %), the canvas at 50 % (its stroke alpha comes with it).
    assert!(alphas.contains(&50), "{alphas:?}");
    assert!(shading, "axial shading for the gradient");
    assert!(smask, "the PNG keeps its alpha as soft mask");
    let content = String::from_utf8(
        doc.get_page_content(doc.page_iter().next().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert!(content.contains("f\n"), "nonzero fill (F1)");
    assert!(
        content.contains("[6 3] 0 d"),
        "dashes in multiples of the line width: {content}"
    );
    assert!(content.contains(" Do"), "image drawn");
}

#[test]
fn broken_input_is_an_error_not_a_panic() {
    let opts = pdf_xps::Options::default();
    assert!(matches!(
        pdf_xps::convert(b"%!PS-Adobe-3.0", &opts),
        Err(pdf_xps::XpsError::Package(_))
    ));
    assert!(!pdf_xps::is_xps(b"%!PS"));
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    z.start_file("hello.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    z.write_all(b"x").unwrap();
    let not_xps = z.finish().unwrap().into_inner();
    assert!(pdf_xps::is_xps(&not_xps));
    assert!(matches!(
        pdf_xps::convert(&not_xps, &opts),
        Err(pdf_xps::XpsError::Package(_))
    ));
    // Truncated package.
    let good = package(&[page(210.0, 297.0, "")], false);
    assert!(pdf_xps::convert(&good[..good.len() / 2], &opts).is_err());
}
