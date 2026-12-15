//! The PDF being written: pages, and the fonts, images, transparency states
//! and shadings they share. Fonts are written last, as subsets of the
//! glyphs all pages used.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write as _;

use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};

use crate::font::{deobfuscate, Font};
use crate::image::{Image, Pixels};
use crate::package::Package;
use crate::{Output, XpsError};

pub fn name(s: &str) -> Object {
    Object::Name(s.as_bytes().to_vec())
}

pub fn real(v: f64) -> Object {
    if v.fract() == 0.0 && v.abs() < 1e9 {
        Object::Integer(v as i64)
    } else {
        Object::Real(v as f32)
    }
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(
        Vec::with_capacity(data.len() / 2 + 64),
        flate2::Compression::new(6),
    );
    let _ = e.write_all(data);
    e.finish().unwrap_or_default()
}

pub fn flate_stream(doc: &mut Document, mut dict: Dictionary, data: &[u8]) -> ObjectId {
    dict.set("Filter", name("FlateDecode"));
    let mut s = Stream::new(dict, deflate(data));
    s.allows_compression = false;
    doc.add_object(s)
}

fn text_string(s: &str) -> Object {
    if s.is_ascii() {
        Object::String(s.as_bytes().to_vec(), StringFormat::Literal)
    } else {
        let mut b = vec![0xFE, 0xFF];
        for u in s.encode_utf16() {
            b.extend_from_slice(&u.to_be_bytes());
        }
        Object::String(b, StringFormat::Hexadecimal)
    }
}

/// Resources one page uses, by the names its content stream gives them.
#[derive(Default)]
pub struct PageRes {
    pub fonts: BTreeMap<String, ObjectId>,
    pub xobjects: BTreeMap<String, ObjectId>,
    pub gstates: BTreeMap<String, ObjectId>,
    pub shadings: BTreeMap<String, ObjectId>,
    pub patterns: BTreeMap<String, ObjectId>,
}

impl PageRes {
    fn dict(&self) -> Dictionary {
        let mut d = Dictionary::new();
        let mut put = |k: &str, m: &BTreeMap<String, ObjectId>| {
            if !m.is_empty() {
                let mut sub = Dictionary::new();
                for (n, id) in m {
                    sub.set(n.as_bytes().to_vec(), Object::Reference(*id));
                }
                d.set(k, sub);
            }
        };
        put("Font", &self.fonts);
        put("XObject", &self.xobjects);
        put("ExtGState", &self.gstates);
        put("Shading", &self.shadings);
        put("Pattern", &self.patterns);
        d
    }
}

/// An image XObject and its size in XPS units.
pub type ImageRef = (ObjectId, (f64, f64));

pub struct FontSlot {
    pub id: ObjectId,
    pub font: Font,
    used: BTreeSet<u16>,
    text: BTreeMap<u16, String>,
    pub res_name: String,
}

pub struct Writer<'a> {
    pub pkg: &'a Package,
    pub doc: Document,
    pages_id: ObjectId,
    kids: Vec<Object>,
    /// Font part key and face → slot (`None`: the font cannot be read).
    fonts: HashMap<(String, u32), Option<usize>>,
    /// Same font file under another part name (the spooler embeds a font
    /// once per page, each time with a new GUID) → the same slot.
    by_content: HashMap<(u64, usize, u32), usize>,
    pub slots: Vec<FontSlot>,
    images: HashMap<String, Option<ImageRef>>,
    gstates: HashMap<(u16, u16), ObjectId>,
    pub warnings: BTreeSet<String>,
}

impl<'a> Writer<'a> {
    pub fn new(pkg: &'a Package) -> Self {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        Writer {
            pkg,
            doc,
            pages_id,
            kids: Vec::new(),
            fonts: HashMap::new(),
            by_content: HashMap::new(),
            slots: Vec::new(),
            images: HashMap::new(),
            gstates: HashMap::new(),
            warnings: BTreeSet::new(),
        }
    }

    pub fn warn(&mut self, w: impl Into<String>) {
        self.warnings.insert(w.into());
    }

    /// Slot of the font in part `key`, face `index`.
    pub fn font(&mut self, key: &str, index: u32) -> Option<usize> {
        let k = (key.to_string(), index);
        if let Some(s) = self.fonts.get(&k) {
            return *s;
        }
        let slot = match self.pkg.part(key) {
            Some(data) => {
                let plain = deobfuscate(key, data);
                let digest = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    crate::font::identity(&plain).hash(&mut h);
                    (h.finish(), plain.len(), index)
                };
                if let Some(s) = self.by_content.get(&digest) {
                    let s = *s;
                    self.fonts.insert(k, Some(s));
                    return Some(s);
                }
                match Font::parse(&plain, index) {
                    Some(font) => {
                        let id = self.doc.new_object_id();
                        let res_name = format!("F{}", self.slots.len() + 1);
                        self.slots.push(FontSlot {
                            id,
                            font,
                            used: BTreeSet::new(),
                            text: BTreeMap::new(),
                            res_name,
                        });
                        self.by_content.insert(digest, self.slots.len() - 1);
                        Some(self.slots.len() - 1)
                    }
                    None => {
                        self.warn(format!(
                            "A font of the document cannot be read (/{key}); its text is missing"
                        ));
                        None
                    }
                }
            }
            None => {
                self.warn(format!(
                    "A font of the document is missing (/{key}); its text is missing"
                ));
                None
            }
        };
        self.fonts.insert(k, slot);
        slot
    }

    /// Record that glyph `gid` of font `slot` is used, standing for `text`.
    pub fn use_glyph(&mut self, slot: usize, gid: u16, text: Option<&str>) {
        let s = &mut self.slots[slot];
        s.used.insert(gid);
        if let Some(t) = text {
            if !t.is_empty() {
                s.text.entry(gid).or_insert_with(|| t.to_string());
            }
        }
    }

    /// The image in part `key`: XObject and its size in XPS units.
    pub fn image(&mut self, key: &str) -> Option<(ObjectId, (f64, f64))> {
        if let Some(i) = self.images.get(key) {
            return *i;
        }
        let r = match self.pkg.part(key).and_then(crate::image::decode) {
            Some(img) => Some((self.add_image(&img), img.size_units())),
            None => {
                let what = if self.pkg.part(key).is_some() {
                    "is in a format this converter does not read (TIFF, JPEG XR)"
                } else {
                    "is missing"
                };
                self.warn(format!(
                    "An image of the document {what} (/{key}); it is not shown"
                ));
                None
            }
        };
        self.images.insert(key.to_string(), r);
        r
    }

    fn add_image(&mut self, img: &Image) -> ObjectId {
        let mut d = dictionary! {
            "Type" => name("XObject"),
            "Subtype" => name("Image"),
            "Width" => img.width as i64,
            "Height" => img.height as i64,
            "BitsPerComponent" => 8,
        };
        match &img.pixels {
            Pixels::Jpeg {
                data,
                components,
                adobe_cmyk,
            } => {
                d.set(
                    "ColorSpace",
                    name(match components {
                        1 => "DeviceGray",
                        4 => "DeviceCMYK",
                        _ => "DeviceRGB",
                    }),
                );
                if *adobe_cmyk {
                    d.set(
                        "Decode",
                        Object::Array(
                            [1, 0, 1, 0, 1, 0, 1, 0]
                                .iter()
                                .map(|v| Object::Integer(*v))
                                .collect(),
                        ),
                    );
                }
                d.set("Filter", name("DCTDecode"));
                let mut s = Stream::new(d, data.clone());
                s.allows_compression = false;
                self.doc.add_object(s)
            }
            Pixels::Raw {
                data,
                components,
                alpha,
            } => {
                d.set(
                    "ColorSpace",
                    name(if *components == 1 {
                        "DeviceGray"
                    } else {
                        "DeviceRGB"
                    }),
                );
                if let Some(a) = alpha {
                    let sm = flate_stream(
                        &mut self.doc,
                        dictionary! { "Type" => name("XObject"), "Subtype" => name("Image"), "Width" => img.width as i64, "Height" => img.height as i64, "BitsPerComponent" => 8, "ColorSpace" => name("DeviceGray") },
                        a,
                    );
                    d.set("SMask", sm);
                }
                flate_stream(&mut self.doc, d, data)
            }
        }
    }

    /// Graphics state with fill and stroke alpha (0…1000).
    pub fn gstate(&mut self, fill: u16, stroke: u16) -> ObjectId {
        if let Some(id) = self.gstates.get(&(fill, stroke)) {
            return *id;
        }
        let id = self.doc.add_object(dictionary! { "Type" => name("ExtGState"), "ca" => real(fill as f64 / 1000.0), "CA" => real(stroke as f64 / 1000.0) });
        self.gstates.insert((fill, stroke), id);
        id
    }

    /// Add a page of `w` × `h` points.
    pub fn add_page(&mut self, w: f64, h: f64, content: &str, res: &PageRes) {
        let content = flate_stream(&mut self.doc, Dictionary::new(), content.as_bytes());
        let page = self.doc.add_object(dictionary! {
            "Type" => name("Page"),
            "Parent" => self.pages_id,
            "MediaBox" => Object::Array(vec![real(0.0), real(0.0), real(w), real(h)]),
            "Resources" => res.dict(),
            "Contents" => content,
        });
        self.kids.push(Object::Reference(page));
    }

    fn write_font(&mut self, i: usize) {
        let s = &self.slots[i];
        let font = &s.font;
        let used: Vec<u16> = s.used.iter().copied().collect();
        let base = format!("{}+{}", tag(i), pdf_name(&font.name));
        let k = 1000.0;
        let file_id = if font.cff {
            let mut st = Stream::new(
                dictionary! { "Subtype" => name("OpenType"), "Filter" => name("FlateDecode") },
                deflate(&font.file),
            );
            st.allows_compression = false;
            self.doc.add_object(st)
        } else {
            let file = font.subset(&used);
            let mut st = Stream::new(
                dictionary! { "Length1" => file.len() as i64, "Filter" => name("FlateDecode") },
                deflate(&file),
            );
            st.allows_compression = false;
            self.doc.add_object(st)
        };
        let s = &self.slots[i];
        let font = &s.font;
        let mut desc = dictionary! {
            "Type" => name("FontDescriptor"),
            "FontName" => name(&base),
            "Flags" => 4,
            "FontBBox" => Object::Array(font.bbox.iter().map(|v| real(v.round())).collect()),
            "ItalicAngle" => 0,
            "Ascent" => real(font.ascent.round()),
            "Descent" => real(font.descent.round()),
            "CapHeight" => real(font.ascent.round()),
            "StemV" => 80,
        };
        desc.set(if font.cff { "FontFile3" } else { "FontFile2" }, file_id);
        // W: runs of consecutive glyph indices.
        let mut w: Vec<Object> = Vec::new();
        let mut j = 0;
        while j < used.len() {
            let mut end = j + 1;
            while end < used.len() && used[end] == used[end - 1] + 1 {
                end += 1;
            }
            w.push(Object::Integer(used[j] as i64));
            w.push(Object::Array(
                used[j..end]
                    .iter()
                    .map(|g| real((font.advance(*g) * k).round()))
                    .collect(),
            ));
            j = end;
        }
        let mut cid = dictionary! {
            "Type" => name("Font"),
            "Subtype" => name(if font.cff { "CIDFontType0" } else { "CIDFontType2" }),
            "BaseFont" => name(&base),
            "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
            "DW" => 1000,
            "W" => Object::Array(w),
        };
        if !font.cff {
            cid.set("CIDToGIDMap", name("Identity"));
        }
        let text = s.text.clone();
        let fid = s.id;
        let desc = self.doc.add_object(desc);
        cid.set("FontDescriptor", desc);
        let cid = self.doc.add_object(cid);
        let mut f = dictionary! {
            "Type" => name("Font"),
            "Subtype" => name("Type0"),
            "BaseFont" => name(&base),
            "Encoding" => name("Identity-H"),
            "DescendantFonts" => Object::Array(vec![Object::Reference(cid)]),
        };
        if !text.is_empty() {
            let tu = flate_stream(&mut self.doc, Dictionary::new(), &to_unicode(&text));
            f.set("ToUnicode", tu);
        }
        self.doc.objects.insert(fid, Object::Dictionary(f));
    }

    pub fn finish(mut self, title: Option<String>) -> Result<Output, XpsError> {
        for i in 0..self.slots.len() {
            if !self.slots[i].used.is_empty() {
                self.write_font(i);
            }
        }
        let count = self.kids.len();
        let kids = std::mem::take(&mut self.kids);
        self.doc.objects.insert(self.pages_id, Object::Dictionary(dictionary! { "Type" => name("Pages"), "Kids" => Object::Array(kids), "Count" => count as i64 }));
        let catalog = self
            .doc
            .add_object(dictionary! { "Type" => name("Catalog"), "Pages" => self.pages_id });
        let mut info = dictionary! { "Producer" => Object::string_literal("Docura PDF (pdf_xps)") };
        if let Some(t) = &title {
            info.set("Title", text_string(t));
        }
        let info = self.doc.add_object(info);
        self.doc.trailer.set("Root", catalog);
        self.doc.trailer.set("Info", info);
        let mut pdf = Vec::new();
        self.doc
            .save_to(&mut pdf)
            .map_err(|e| XpsError::Output(e.to_string()))?;
        Ok(Output {
            pdf,
            pages: count,
            title,
            warnings: self.warnings.into_iter().collect(),
        })
    }
}

fn pdf_name(s: &str) -> String {
    let n: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    if n.is_empty() {
        "Font".into()
    } else {
        n
    }
}

fn tag(i: usize) -> String {
    let mut n = i as u32 * 7919 + 4_567_891;
    (0..6)
        .map(|_| {
            let c = (b'A' + (n % 26) as u8) as char;
            n /= 26;
            c
        })
        .collect()
}

fn to_unicode(map: &BTreeMap<u16, String>) -> Vec<u8> {
    let mut s = String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n");
    let entries: Vec<(&u16, &String)> = map.iter().collect();
    for chunk in entries.chunks(100) {
        s.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for (g, t) in chunk {
            let hex: String = t.encode_utf16().map(|u| format!("{u:04X}")).collect();
            s.push_str(&format!("<{:04X}> <{}>\n", g, hex));
        }
        s.push_str("endbfchar\n");
    }
    s.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    s.into_bytes()
}
