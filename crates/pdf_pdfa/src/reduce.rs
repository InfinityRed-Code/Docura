//! Make a PDF smaller without converting it.
//!
//! For PDFs that come out of a printer driver ("Microsoft Print To PDF"):
//! they embed font programs with every layout table and many glyphs the
//! pages never show. [`reduce`] runs the same font pass as the PDF/A
//! conversion (see `fonts::shrink`), updates the document information and
//! writes the file with object streams. Page content, images, colours and
//! the text a reader can search or copy stay exactly as they are.

use lopdf::{Dictionary, Document, Object};

use crate::util::{self, deref};
use crate::{fonts, prepare, write, Result};

/// Document information [`reduce`] writes. `None` leaves an entry alone.
#[derive(Clone, Debug, Default)]
pub struct ReduceOptions {
    /// `Producer`, replacing the one of the input.
    pub producer: Option<String>,
    /// `Creator`, only when the input names none.
    pub creator: Option<String>,
    /// `Title`, replacing the one of the input.
    pub title: Option<String>,
    /// Without `title`: derive the title from the one of the input (a
    /// printer driver stores the name of the print job there). `None` from
    /// the function leaves the title as it is.
    pub retitle: Option<fn(&str) -> Option<String>>,
}

/// Result of [`reduce`].
#[derive(Clone, Debug)]
pub struct Reduced {
    pub bytes: Vec<u8>,
    /// Font programs that got smaller.
    pub fonts_reduced: usize,
    /// Bytes saved in those programs (compressed size).
    pub font_bytes_saved: usize,
    /// `Title` of the output.
    pub title: Option<String>,
}

/// Reduce the embedded fonts of `input` and set the document information
/// in `opts`. The result is a PDF 1.7 file with the same pages.
pub fn reduce(input: &[u8], opts: &ReduceOptions) -> Result<Reduced> {
    let mut doc = prepare::load(input)?;
    let (fonts_reduced, font_bytes_saved) = fonts::reduce_programs(&mut doc);
    let title = set_info(&mut doc, opts);
    let bytes = write::save_plain(&mut doc, input)?;
    Ok(Reduced { bytes, fonts_reduced, font_bytes_saved, title })
}

fn text(doc: &Document, info: &Dictionary, key: &[u8]) -> Option<String> {
    let s = util::decode_text(deref(doc, info.get(key).ok()?))?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Rewrite the information dictionary; returns the title it ends up with.
fn set_info(doc: &mut Document, opts: &ReduceOptions) -> Option<String> {
    let old = doc.trailer.get(b"Info").ok().and_then(|o| util::dict_of(doc, o)).cloned().unwrap_or_default();
    let mut info = Dictionary::new();
    for (k, v) in old.iter() {
        let v = deref(doc, v);
        // Entries without a value ("/Author ()") say nothing.
        let empty = matches!(v, Object::String(s, _) if s.is_empty());
        if !empty {
            info.set(k.clone(), v.clone());
        }
    }
    let given = |v: &Option<String>| v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    if let Some(p) = given(&opts.producer) {
        info.set("Producer", util::text_string(&p));
    }
    if let (Some(c), None) = (given(&opts.creator), text(doc, &info, b"Creator")) {
        info.set("Creator", util::text_string(&c));
    }
    let derived = || text(doc, &info, b"Title").and_then(|old| opts.retitle.and_then(|f| f(&old)));
    if let Some(t) = given(&opts.title).or_else(derived) {
        info.set("Title", util::text_string(&t));
    }
    let title = text(doc, &info, b"Title");
    if info.is_empty() {
        doc.trailer.remove(b"Info");
    } else {
        let id = doc.add_object(Object::Dictionary(info));
        doc.trailer.set("Info", Object::Reference(id));
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{self, B};
    use lopdf::{dictionary, Stream};

    /// A page with the text "Größe" in the complete Roboto, written the way
    /// "Microsoft Print To PDF" writes fonts: CIDFont and font descriptor
    /// directly inside the Type0 dictionary, Identity-H, ToUnicode map.
    /// `indirect_array` puts the DescendantFonts array into its own object.
    fn printed(indirect_array: bool, info: Dictionary) -> Vec<u8> {
        let font = pdf_fonts::family("Roboto").unwrap().face(false, false).to_vec();
        let face = ttf_parser::Face::parse(&font, 0).unwrap();
        let mut b = B::new();
        let file = b.doc.add_object(Stream::new(dictionary! { "Length1" => font.len() as i64 }, font.clone()));
        let (mut shown, mut w, mut bf) = (String::new(), Vec::new(), String::new());
        for c in "Größe".chars() {
            let g = face.glyph_index(c).unwrap();
            let advance = face.glyph_hor_advance(g).unwrap() as f64 * 1000.0 / face.units_per_em() as f64;
            shown.push_str(&format!("{:04X}", g.0));
            w.extend([Object::Integer(g.0 as i64), Object::Array(vec![Object::Integer(advance.round() as i64)])]);
            bf.push_str(&format!("<{:04X}> <{:04X}>\n", g.0, c as u32));
        }
        let cmap = format!("/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Adobe-Identity-UCS def /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange 5 beginbfchar\n{bf}endbfchar endcmap CMapName currentdict /CMap defineresource pop end end");
        let to_unicode = b.doc.add_object(Stream::new(Dictionary::new(), cmap.into_bytes()));
        let descriptor = dictionary! { "Type" => "FontDescriptor", "FontName" => "CIDFont+F1", "Flags" => 6, "FontBBox" => vec![0.into(), (-200).into(), 1000.into(), 900.into()], "ItalicAngle" => 0, "Ascent" => 900, "Descent" => -200, "CapHeight" => 700, "StemV" => 80, "FontFile2" => file };
        let cid = dictionary! { "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "CIDFont+F1", "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 }, "CIDToGIDMap" => "Identity", "W" => w, "FontDescriptor" => descriptor };
        let descendants = Object::Array(vec![Object::Dictionary(cid)]);
        let descendants = if indirect_array { Object::Reference(b.doc.add_object(descendants)) } else { descendants };
        let f = b.doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "CIDFont+F1", "Encoding" => "Identity-H", "DescendantFonts" => descendants, "ToUnicode" => to_unicode });
        let content = format!("BT /F1 12 Tf 72 700 Td <{shown}> Tj ET");
        b.page(content.as_bytes(), dictionary! { "Font" => dictionary! { "F1" => f } }, Dictionary::new());
        // The builder writes its own information dictionary: replace it.
        let mut doc = Document::load_mem(&b.finish()).unwrap();
        doc.trailer.remove(b"Info");
        if !info.is_empty() {
            let id = doc.add_object(info);
            doc.trailer.set("Info", id);
        }
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    fn info_of(doc: &Document) -> Dictionary {
        doc.trailer.get(b"Info").ok().and_then(|o| util::dict_of(doc, o)).cloned().unwrap_or_default()
    }

    fn page_text(bytes: &[u8]) -> String {
        Document::load_mem(bytes).unwrap().extract_text(&[1]).unwrap()
    }

    #[test]
    fn inline_font_dictionaries_are_reduced() {
        for indirect_array in [false, true] {
            let input = printed(indirect_array, Dictionary::new());
            assert_eq!(page_text(&input).trim(), "Größe");
            let out = reduce(&input, &ReduceOptions::default()).unwrap();
            assert_eq!(out.fonts_reduced, 1, "array as object: {indirect_array}");
            assert!(out.font_bytes_saved > 10_000);
            assert!(out.bytes.len() * 4 < input.len(), "{} of {}", out.bytes.len(), input.len());
            assert!(out.bytes.starts_with(b"%PDF-1.7"));
            assert_eq!(out.title, None);
            // The text can still be read, and it shows the same glyphs.
            assert_eq!(page_text(&out.bytes).trim(), "Größe");
            let doc = Document::load_mem(&out.bytes).unwrap();
            assert!(doc.trailer.get(b"Info").is_err());
            let before = Document::load_mem(&input).unwrap();
            let content = |d: &Document| d.get_page_content(d.page_iter().next().unwrap()).unwrap();
            assert_eq!(content(&doc), content(&before));
            // Descendant font and descriptor are objects now; the program
            // lost its layout tables and the outlines nobody shows.
            let type0 = doc.objects.values().filter_map(|o| o.as_dict().ok()).find(|d| util::get_name(&doc, d, b"Subtype") == Some(b"Type0".as_slice())).unwrap();
            let cid = util::get_array(&doc, type0, b"DescendantFonts").unwrap()[0].as_reference().unwrap();
            let cid = doc.get_dictionary(cid).unwrap();
            let descriptor = doc.get_dictionary(cid.get(b"FontDescriptor").unwrap().as_reference().unwrap()).unwrap();
            let name = String::from_utf8_lossy(descriptor.get(b"FontName").unwrap().as_name().unwrap()).to_string();
            // "CIDFont" is no subset tag (six capitals): the name gets one.
            assert!(name.len() == "ABCDEF+CIDFont+F1".len() && name.ends_with("+CIDFont+F1"), "{name}");
            let program = util::stream_data(doc.get_object(descriptor.get(b"FontFile2").unwrap().as_reference().unwrap()).unwrap().as_stream().unwrap()).unwrap();
            let face = ttf_parser::Face::parse(&program, 0).unwrap();
            assert!(face.raw_face().table(ttf_parser::Tag::from_bytes(b"GSUB")).is_none());
            let outlined = (0..face.number_of_glyphs()).filter(|g| face.glyph_bounding_box(ttf_parser::GlyphId(*g)).is_some()).count();
            // .notdef, the five letters and the parts "ö" is composed of.
            assert!((5..=10).contains(&outlined), "{outlined}");
        }
    }

    #[test]
    fn conversion_reduces_inline_fonts_too() {
        let input = printed(false, Dictionary::new());
        let out = crate::convert(&input, &crate::Options::new("2b".parse().unwrap())).unwrap();
        assert!(out.report.has("fonts_reduced"), "{:?}", out.report.notes);
        assert!(out.bytes.len() * 3 < input.len());
    }

    #[test]
    fn document_information() {
        let from_driver = dictionary! {
            "Author" => Object::string_literal(""),
            "Producer" => Object::string_literal("Microsoft: Print To PDF"),
            "Title" => util::text_string("Rechnung 4711 – Müller"),
            "CreationDate" => Object::string_literal("D:20261129110759+01'00'"),
        };
        let input = printed(false, from_driver.clone());
        let opts = ReduceOptions { producer: Some("Docura PDF".into()), creator: Some("Docura PDF printer".into()), ..Default::default() };
        let out = reduce(&input, &opts).unwrap();
        assert_eq!(out.title.as_deref(), Some("Rechnung 4711 – Müller"));
        let doc = Document::load_mem(&out.bytes).unwrap();
        let info = info_of(&doc);
        assert_eq!(text(&doc, &info, b"Producer").as_deref(), Some("Docura PDF"));
        assert_eq!(text(&doc, &info, b"Creator").as_deref(), Some("Docura PDF printer"));
        assert_eq!(text(&doc, &info, b"Title").as_deref(), Some("Rechnung 4711 – Müller"));
        assert_eq!(text(&doc, &info, b"CreationDate").as_deref(), Some("D:20261129110759+01'00'"));
        assert!(info.get(b"Author").is_err(), "empty entries are dropped");

        // A creator of the input stays, a given title replaces the old one,
        // blank options change nothing.
        let mut with_creator = from_driver.clone();
        with_creator.set("Creator", Object::string_literal("Writer"));
        let input = printed(false, with_creator);
        let opts = ReduceOptions { producer: Some("  ".into()), creator: Some("Docura PDF printer".into()), title: Some(" Angebot ".into()), retitle: Some(|_| Some("unused".into())) };
        let out = reduce(&input, &opts).unwrap();
        assert_eq!(out.title.as_deref(), Some("Angebot"));
        // The title derived from the old one; `None` keeps the old one.
        let first_word: fn(&str) -> Option<String> = |old| old.split(' ').next().map(str::to_string);
        let out = reduce(&input, &ReduceOptions { retitle: Some(first_word), ..Default::default() }).unwrap();
        assert_eq!(out.title.as_deref(), Some("Rechnung"));
        let out = reduce(&input, &ReduceOptions { retitle: Some(|_| None), ..Default::default() }).unwrap();
        assert_eq!(out.title.as_deref(), Some("Rechnung 4711 – Müller"));
        let doc = Document::load_mem(&out.bytes).unwrap();
        let info = info_of(&doc);
        assert_eq!(text(&doc, &info, b"Creator").as_deref(), Some("Writer"));
        assert_eq!(text(&doc, &info, b"Producer").as_deref(), Some("Microsoft: Print To PDF"));

        // No information at all: a title can still be set.
        let out = reduce(&printed(false, Dictionary::new()), &ReduceOptions { title: Some("Neu".into()), ..Default::default() }).unwrap();
        assert_eq!(out.title.as_deref(), Some("Neu"));
    }

    #[test]
    fn other_inputs() {
        // Nothing to reduce: still a valid file with the same text.
        let plain = common::simple_pdf("Hallo");
        let out = reduce(&plain, &ReduceOptions::default()).unwrap();
        assert_eq!((out.fonts_reduced, out.font_bytes_saved), (0, 0));
        assert!(page_text(&out.bytes).contains("Hallo"));
        // Not a PDF, and one that needs a password.
        assert!(matches!(reduce(b"junk", &ReduceOptions::default()), Err(crate::PdfaError::Parse(_))));
        assert!(matches!(reduce(&common::encrypted("geheim"), &ReduceOptions::default()), Err(crate::PdfaError::PasswordRequired)));
    }
}
