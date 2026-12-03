//! Writing the PDF: pages, fonts, images, patterns.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;

use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};

use crate::fontsrc::FontFile;
use crate::gfx::Cs;
use crate::image::{ImageRec, ImgMask};
use crate::interp::Interp;
use crate::obj::*;
use crate::text::{glyph_unicode, FontKind, FontRec, GlyphSrc, T1Font, TtFont};
use crate::{Output, PsError};

fn name(s: &str) -> Object {
    Object::Name(s.as_bytes().to_vec())
}

fn real(v: f64) -> Object {
    if v.fract() == 0.0 && v.abs() < 1e9 {
        Object::Integer(v as i64)
    } else {
        Object::Real(v as f32)
    }
}

fn reals(v: &[f64]) -> Object {
    Object::Array(v.iter().map(|x| real(*x)).collect())
}

fn deflate(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::with_capacity(data.len() / 2 + 64), flate2::Compression::new(6));
    // Writing to a Vec cannot fail.
    let _ = e.write_all(data);
    e.finish().unwrap_or_default()
}

fn flate_stream(doc: &mut Document, mut dict: Dictionary, data: &[u8]) -> ObjectId {
    let z = deflate(data);
    dict.set("Filter", name("FlateDecode"));
    let mut s = Stream::new(dict, z);
    s.allows_compression = false;
    doc.add_object(s)
}

/// A PDF name from a font name: no spaces or delimiters.
fn font_name(s: &str) -> String {
    let n: String = s.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
    if n.is_empty() {
        "Font".into()
    } else {
        n
    }
}

fn subset_tag(id: usize) -> String {
    let mut n = id as u32 * 7919 + 1234567;
    (0..6)
        .map(|_| {
            let c = (b'A' + (n % 26) as u8) as char;
            n /= 26;
            c
        })
        .collect()
}

fn to_unicode_cmap(map: &BTreeMap<u32, String>, wide: bool) -> Vec<u8> {
    let mut s = String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n");
    s.push_str(if wide { "<0000> <FFFF>\n" } else { "<00> <FF>\n" });
    s.push_str("endcodespacerange\n");
    let items: Vec<(&u32, &String)> = map.iter().collect();
    for chunk in items.chunks(100) {
        s.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for (code, text) in chunk {
            if wide {
                s.push_str(&format!("<{:04X}> <", code));
            } else {
                s.push_str(&format!("<{:02X}> <", code));
            }
            for u in text.encode_utf16() {
                s.push_str(&format!("{u:04X}"));
            }
            s.push_str(">\n");
        }
        s.push_str("endbfchar\n");
    }
    s.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    s.into_bytes()
}

/// Glyph outlines the job delivered through `GlyphDirectory`.
fn directory_glyphs(t: &TtFont) -> Option<HashMap<u32, Vec<u8>>> {
    if t.sources.is_empty() {
        return None;
    }
    let mut map = HashMap::new();
    let mut put = |gid: i64, s: &Str| {
        if gid >= 0 && (gid as usize) < t.num_glyphs && s.len >= t.metrics_bytes {
            map.insert(gid as u32, s.with(|b| b[t.metrics_bytes..].to_vec()));
        }
    };
    for src in &t.sources {
        match src {
            GlyphSrc::Dir(d) => {
                for (k, v) in d.entries() {
                    if let (Val::Int(g), Val::Str(s)) = (&k.v, &v.v) {
                        put(*g as i64, s);
                    }
                }
            }
            GlyphSrc::DirArr(a) => {
                for (g, v) in a.to_vec().iter().enumerate() {
                    if let Val::Str(s) = &v.v {
                        put(g as i64, s);
                    }
                }
            }
        }
    }
    Some(map)
}

struct Writer<'a> {
    doc: Document,
    it: &'a mut Interp,
    font_ids: HashMap<usize, ObjectId>,
    image_ids: HashMap<usize, ObjectId>,
    pattern_ids: HashMap<usize, ObjectId>,
    lookups: HashMap<String, Vec<FontFile>>,
    unsearchable: BTreeSet<String>,
}

impl Writer<'_> {
    fn candidates(&mut self, real_name: &str) -> Vec<FontFile> {
        if let Some(v) = self.lookups.get(real_name) {
            return v.clone();
        }
        let v = match &self.it.opts.fonts {
            Some(src) => src.find(real_name),
            None => Vec::new(),
        };
        self.lookups.insert(real_name.to_string(), v.clone());
        v
    }

    fn tt_font(&mut self, id: usize) -> Result<ObjectId, PsError> {
        let rec: &FontRec = &self.it.g.fonts.recs[id];
        let FontKind::Tt(t) = &rec.kind else { unreachable!() };
        let glyphs = directory_glyphs(t);
        if glyphs.is_none() && !(t.tables.contains_key(b"glyf") && t.tables.contains_key(b"loca")) {
            return Err(PsError::Unsupported(format!("TrueType font {} without glyph outlines", rec.ps_name)));
        }
        let file = crate::ttf::build(&t.tables, glyphs.as_ref(), t.num_glyphs);
        let (upem, num_glyphs) = (t.upem, t.num_glyphs);
        let used: Vec<u32> = rec.used.iter().copied().collect();
        let widths: Vec<f64> = used.iter().map(|g| (t.width(*g) * 1000.0).round()).collect();
        let i16at = |tag: &[u8; 4], at: usize| -> f64 { t.tables.get(tag).and_then(|b| b.get(at..at + 2)).map_or(0.0, |b| i16::from_be_bytes([b[0], b[1]]) as f64 * 1000.0 / upem) };
        let bbox = [i16at(b"head", 36), i16at(b"head", 38), i16at(b"head", 40), i16at(b"head", 42)];
        let (ascent, descent) = (i16at(b"hhea", 4), i16at(b"hhea", 6));
        let real_name = rec.real_name.clone();
        let ps_name = rec.ps_name.clone();
        let glyph_names = rec.glyph_names.clone();

        // Text of the glyphs: from the installed original when the glyphs
        // prove it is the font, else from the font's own cmap, else from
        // glyph names; each source fills what the ones before left open.
        let mut uni: BTreeMap<u32, String> = BTreeMap::new();
        if let (Some(real), Some(g)) = (&real_name, &glyphs) {
            for cand in self.candidates(real) {
                if crate::ttf::is_original(&cand, upem, num_glyphs, g) {
                    let by_glyph = crate::ttf::text_by_glyph(&cand);
                    for gid in &used {
                        if let Some(t) = by_glyph.get(gid) {
                            uni.insert(*gid, t.clone());
                        }
                    }
                    break;
                }
            }
        }
        if uni.len() < used.len() && t_has_cmap(&file) {
            let own = crate::ttf::text_by_glyph(&FontFile { data: std::sync::Arc::new(file.clone()), index: 0 });
            for gid in &used {
                if let Some(t) = own.get(gid) {
                    uni.entry(*gid).or_insert_with(|| t.clone());
                }
            }
        }
        if uni.len() < used.len() {
            for gid in &used {
                if let Some(u) = glyph_names.get(gid).and_then(|n| glyph_unicode(n)) {
                    uni.entry(*gid).or_insert(u);
                }
            }
        }
        let display = real_name.clone().unwrap_or_else(|| ps_name.clone());
        if uni.is_empty() && !used.is_empty() {
            self.unsearchable.insert(display.clone());
        }

        let base = format!("{}+{}", subset_tag(id), font_name(&display));
        let file_id = self.doc.add_object({
            let mut s = Stream::new(dictionary! { "Length1" => file.len() as i64, "Filter" => name("FlateDecode") }, deflate(&file));
            s.allows_compression = false;
            s
        });
        let desc = self.doc.add_object(dictionary! {
            "Type" => name("FontDescriptor"),
            "FontName" => name(&base),
            "Flags" => 4,
            "FontBBox" => reals(&bbox),
            "ItalicAngle" => 0,
            "Ascent" => real(ascent),
            "Descent" => real(descent),
            "CapHeight" => real(ascent),
            "StemV" => 80,
            "FontFile2" => file_id,
        });
        // W: runs of consecutive glyph indices.
        let mut w: Vec<Object> = Vec::new();
        let mut k = 0;
        while k < used.len() {
            let mut end = k + 1;
            while end < used.len() && used[end] == used[end - 1] + 1 {
                end += 1;
            }
            w.push(Object::Integer(used[k] as i64));
            w.push(Object::Array(widths[k..end].iter().map(|x| real(*x)).collect()));
            k = end;
        }
        let cid = self.doc.add_object(dictionary! {
            "Type" => name("Font"),
            "Subtype" => name("CIDFontType2"),
            "BaseFont" => name(&base),
            "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
            "FontDescriptor" => desc,
            "DW" => 1000,
            "W" => Object::Array(w),
            "CIDToGIDMap" => name("Identity"),
        });
        let mut font = dictionary! {
            "Type" => name("Font"),
            "Subtype" => name("Type0"),
            "BaseFont" => name(&base),
            "Encoding" => name("Identity-H"),
            "DescendantFonts" => Object::Array(vec![Object::Reference(cid)]),
        };
        if !uni.is_empty() {
            let cmap = to_unicode_cmap(&uni, true);
            let tu = flate_stream(&mut self.doc, Dictionary::new(), &cmap);
            font.set("ToUnicode", tu);
        }
        Ok(self.doc.add_object(font))
    }

    fn t1_font(&mut self, id: usize) -> Result<ObjectId, PsError> {
        let rec: &FontRec = &self.it.g.fonts.recs[id];
        let FontKind::T1(t) = &rec.kind else { unreachable!() };
        let display = rec.real_name.clone().unwrap_or_else(|| rec.ps_name.clone());
        let base = format!("{}+{}", subset_tag(id), font_name(&display));
        let (program, l1, l2, l3) = type1_program(self.it, t, &base)?;
        let fm = match self.it.names.lookup(b".basematrix").and_then(|s| t.dict.name(s)) {
            Some(Obj { v: Val::Arr(a), .. }) => a.nums().filter(|v| v.len() == 6 && v[0].abs() > 1e-9).map_or(0.001, |v| v[0]),
            _ => 0.001,
        };
        let (Some(&first), Some(&last)) = (t.codes.keys().next(), t.codes.keys().next_back()) else {
            return Err(PsError::Output("font without glyphs".into()));
        };
        let mut widths = Vec::new();
        let mut diffs: Vec<Object> = Vec::new();
        let mut uni: BTreeMap<u32, String> = BTreeMap::new();
        let mut prev: Option<u8> = None;
        for code in first..=last {
            match t.codes.get(&code) {
                Some(sym) => {
                    widths.push(real((t.widths.get(sym).copied().unwrap_or(0.0) * fm * 1000.0).round()));
                    if prev != code.checked_sub(1) || prev.is_none() {
                        diffs.push(Object::Integer(code as i64));
                    }
                    diffs.push(Object::Name(self.it.names.get(*sym).to_vec()));
                    prev = Some(code);
                    if let Some(u) = glyph_unicode(&self.it.names.text(*sym)) {
                        uni.insert(code as u32, u);
                    }
                }
                None => widths.push(Object::Integer(0)),
            }
        }
        // Names like /1, /2 carry no meaning.
        let meaningful = t.codes.values().any(|s| self.it.names.get(*s).iter().any(|c| c.is_ascii_alphabetic()));
        if !meaningful {
            uni.clear();
        }
        if uni.is_empty() {
            self.unsearchable.insert(display.clone());
        }
        let bbox = match self.it.names.lookup(b"FontBBox").and_then(|s| t.dict.name(s)) {
            Some(Obj { v: Val::Arr(a), .. }) => a.nums().filter(|v| v.len() == 4 && v.iter().all(|x| x.abs() <= 30000.0) && v[0] < v[2] && v[1] < v[3]),
            _ => None,
        }
        .unwrap_or_else(|| vec![-1000.0, -1000.0, 2000.0, 2000.0]);
        let bbox: Vec<f64> = bbox.iter().map(|v| v * fm * 1000.0).collect();
        let file_id = self.doc.add_object({
            let mut s = Stream::new(dictionary! { "Length1" => l1 as i64, "Length2" => l2 as i64, "Length3" => l3 as i64, "Filter" => name("FlateDecode") }, deflate(&program));
            s.allows_compression = false;
            s
        });
        let desc = self.doc.add_object(dictionary! {
            "Type" => name("FontDescriptor"),
            "FontName" => name(&base),
            "Flags" => 4,
            "FontBBox" => reals(&bbox),
            "ItalicAngle" => 0,
            "Ascent" => real(bbox[3]),
            "Descent" => real(bbox[1]),
            "CapHeight" => real(bbox[3]),
            "StemV" => 80,
            "FontFile" => file_id,
        });
        let mut font = dictionary! {
            "Type" => name("Font"),
            "Subtype" => name("Type1"),
            "BaseFont" => name(&base),
            "FirstChar" => first as i64,
            "LastChar" => last as i64,
            "Widths" => Object::Array(widths),
            "FontDescriptor" => desc,
            "Encoding" => dictionary! { "Type" => name("Encoding"), "Differences" => Object::Array(diffs) },
        };
        if !uni.is_empty() {
            let cmap = to_unicode_cmap(&uni, false);
            let tu = flate_stream(&mut self.doc, Dictionary::new(), &cmap);
            font.set("ToUnicode", tu);
        }
        Ok(self.doc.add_object(font))
    }

    fn font(&mut self, id: usize) -> Result<ObjectId, PsError> {
        if let Some(o) = self.font_ids.get(&id) {
            return Ok(*o);
        }
        let o = match self.it.g.fonts.recs[id].kind {
            FontKind::Tt(_) => self.tt_font(id)?,
            FontKind::T1(_) => self.t1_font(id)?,
        };
        self.font_ids.insert(id, o);
        Ok(o)
    }

    fn color_space(cs: &Cs) -> Object {
        match cs {
            Cs::Gray => name("DeviceGray"),
            Cs::Rgb => name("DeviceRGB"),
            Cs::Cmyk => name("DeviceCMYK"),
            Cs::Indexed { base, hival, lookup } => Object::Array(vec![name("Indexed"), Self::color_space(base), Object::Integer(*hival as i64), Object::String(lookup.to_vec(), StringFormat::Hexadecimal)]),
            Cs::Pattern => name("Pattern"),
        }
    }

    fn image(&mut self, id: usize) -> ObjectId {
        if let Some(o) = self.image_ids.get(&id) {
            return *o;
        }
        let rec: ImageRec = self.it.g.images.recs[id].clone();
        let mut d = dictionary! {
            "Type" => name("XObject"),
            "Subtype" => name("Image"),
            "Width" => rec.width as i64,
            "Height" => rec.height as i64,
            "BitsPerComponent" => rec.bpc as i64,
        };
        match &rec.cs {
            Some(cs) => d.set("ColorSpace", Self::color_space(cs)),
            None => d.set("ImageMask", true),
        }
        if let Some(dec) = &rec.decode {
            d.set("Decode", reals(dec));
        }
        if rec.interpolate {
            d.set("Interpolate", true);
        }
        match &rec.mask {
            Some(ImgMask::Stencil(m)) => {
                let m = self.image(*m);
                d.set("Mask", m);
            }
            Some(ImgMask::ColorKey(k)) => d.set("Mask", Object::Array(k.iter().map(|v| Object::Integer(*v)).collect())),
            None => {}
        }
        let o = if rec.dct {
            d.set("Filter", name("DCTDecode"));
            let mut s = Stream::new(d, rec.data);
            s.allows_compression = false;
            self.doc.add_object(s)
        } else {
            // Photographs and gradients compress better with the rows
            // predicted from their neighbours; drawings do not. Take the
            // smaller of the two, both are lossless.
            let comps = match &rec.cs {
                Some(Cs::Gray) => 1,
                Some(Cs::Rgb) => 3,
                Some(Cs::Cmyk) => 4,
                _ => 0,
            };
            // Decided on a strip from the middle of the image, so that a
            // large image is compressed once.
            let stride = rec.width * comps;
            let fits = comps > 0 && rec.bpc == 8 && rec.data.len() >= 4096 && rec.data.len() == stride * rec.height;
            let predict = fits && {
                let rows = (65536 / stride).clamp(4, rec.height.max(4)).min(rec.height);
                let start = (rec.height - rows) / 2 * stride;
                let strip = &rec.data[start..start + rows * stride];
                let predicted = deflate(&png_predict(strip, stride, comps));
                predicted.len() * 100 < deflate(strip).len() * 95
            };
            let data = if predict {
                d.set("DecodeParms", dictionary! { "Predictor" => 15, "Colors" => comps as i64, "BitsPerComponent" => 8, "Columns" => rec.width as i64 });
                deflate(&png_predict(&rec.data, stride, comps))
            } else {
                deflate(&rec.data)
            };
            d.set("Filter", name("FlateDecode"));
            let mut s = Stream::new(d, data);
            s.allows_compression = false;
            self.doc.add_object(s)
        };
        self.image_ids.insert(id, o);
        o
    }

    fn pattern(&mut self, id: usize) -> Result<ObjectId, PsError> {
        if let Some(o) = self.pattern_ids.get(&id) {
            return Ok(*o);
        }
        let p = &self.it.g.patterns[id];
        let (fonts, xobjs, patterns) = (p.fonts.clone(), p.xobjs.clone(), p.patterns.clone());
        let mut d = dictionary! {
            "Type" => name("Pattern"),
            "PatternType" => 1,
            "PaintType" => 1,
            "TilingType" => p.tiling as i64,
            "BBox" => reals(&p.bbox),
            "XStep" => real(p.xstep),
            "YStep" => real(p.ystep),
            "Matrix" => Object::Array(p.matrix.iter().map(|v| Object::Real(*v as f32)).collect()),
        };
        let content = p.content.clone();
        // A pattern cannot paint with itself.
        let patterns: BTreeSet<usize> = patterns.into_iter().filter(|q| *q < id).collect();
        let res = self.resources(&fonts, &xobjs, &patterns)?;
        d.set("Resources", res);
        let o = flate_stream(&mut self.doc, d, &content);
        self.pattern_ids.insert(id, o);
        Ok(o)
    }

    fn resources(&mut self, fonts: &BTreeSet<usize>, xobjs: &BTreeSet<usize>, patterns: &BTreeSet<usize>) -> Result<Dictionary, PsError> {
        let mut res = Dictionary::new();
        if !fonts.is_empty() {
            let mut d = Dictionary::new();
            for f in fonts {
                let o = self.font(*f)?;
                d.set(format!("F{f}"), o);
            }
            res.set("Font", d);
        }
        if !xobjs.is_empty() {
            let mut d = Dictionary::new();
            for x in xobjs {
                let o = self.image(*x);
                d.set(format!("Im{x}"), o);
            }
            res.set("XObject", d);
        }
        if !patterns.is_empty() {
            let mut d = Dictionary::new();
            for p in patterns {
                let o = self.pattern(*p)?;
                d.set(format!("P{p}"), o);
            }
            res.set("Pattern", d);
        }
        Ok(res)
    }
}

/// PNG prediction of image rows of `stride` bytes with pixels of `bpp`
/// bytes: each row gets the filter (none, left, up, average, Paeth) that
/// leaves the smallest residue.
fn png_predict(data: &[u8], stride: usize, bpp: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / stride + 1);
    let zero = vec![0u8; stride];
    let mut prev: &[u8] = &zero;
    let mut best = vec![0u8; stride];
    let mut cand = vec![0u8; stride];
    for row in data.chunks_exact(stride) {
        let mut best_cost = u64::MAX;
        let mut best_type = 0u8;
        for t in 0u8..5 {
            let mut cost = 0u64;
            for k in 0..stride {
                let a = if k >= bpp { row[k - bpp] } else { 0 } as i32;
                let b = prev[k] as i32;
                let c = if k >= bpp { prev[k - bpp] } else { 0 } as i32;
                let pred = match t {
                    0 => 0,
                    1 => a,
                    2 => b,
                    3 => (a + b) / 2,
                    _ => {
                        let p = a + b - c;
                        let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                        if pa <= pb && pa <= pc {
                            a
                        } else if pb <= pc {
                            b
                        } else {
                            c
                        }
                    }
                };
                let v = (row[k] as i32 - pred) as u8;
                cand[k] = v;
                cost += (v as i8).unsigned_abs() as u64;
            }
            if cost < best_cost {
                best_cost = cost;
                best_type = t;
                std::mem::swap(&mut best, &mut cand);
            }
        }
        out.push(best_type);
        out.extend_from_slice(&best);
        prev = row;
    }
    out
}

fn t_has_cmap(file: &[u8]) -> bool {
    let n = file.get(4..6).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]) as usize);
    (0..n).any(|k| file.get(12 + 16 * k..16 + 16 * k) == Some(b"cmap"))
}

fn eexec(plain: &[u8]) -> Vec<u8> {
    let mut r: u16 = 55665;
    let mut out = Vec::with_capacity(plain.len() + 4);
    for &p in [0u8; 4].iter().chain(plain) {
        let c = p ^ (r >> 8) as u8;
        r = (c as u16).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
        out.push(c);
    }
    out
}

fn ps_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e9 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// A Type 1 font program (PFA layout with binary eexec part) from a font
/// dictionary. Returns the program and the lengths of its three parts.
fn type1_program(it: &Interp, t: &T1Font, font_name: &str) -> Result<(Vec<u8>, usize, usize, usize), PsError> {
    let get = |d: &Dict, k: &str| it.names.lookup(k.as_bytes()).and_then(|s| d.name(s));
    let bad = |w: &str| PsError::Unsupported(format!("Type 1 font {font_name}: {w}"));
    let Some(Obj { v: Val::Dict(private), .. }) = get(&t.dict, "Private") else { return Err(bad("no Private dictionary")) };
    let Some(Obj { v: Val::Dict(chars), .. }) = get(&t.dict, "CharStrings") else { return Err(bad("no CharStrings")) };
    let fm = match get(&t.dict, ".basematrix") {
        Some(Obj { v: Val::Arr(a), .. }) => a.nums().filter(|v| v.len() == 6).unwrap_or_else(|| vec![0.001, 0.0, 0.0, 0.001, 0.0, 0.0]),
        _ => vec![0.001, 0.0, 0.0, 0.001, 0.0, 0.0],
    };
    // A box that cannot be right (the Microsoft driver writes overflowed
    // numbers) is replaced by a generous one; rasterisers clip to it.
    let bbox = match get(&t.dict, "FontBBox") {
        Some(Obj { v: Val::Arr(a), .. }) => a.nums().filter(|v| v.len() == 4 && v.iter().all(|x| x.abs() <= 30000.0) && v[0] < v[2] && v[1] < v[3]),
        _ => None,
    }
    .unwrap_or_else(|| vec![-1000.0, -1000.0, 2000.0, 2000.0]);
    let list = |v: &[f64]| v.iter().map(|x| ps_num(*x)).collect::<Vec<_>>().join(" ");

    let mut clear = String::new();
    clear.push_str(&format!("%!PS-AdobeFont-1.0: {font_name} 001.000\n"));
    clear.push_str("10 dict begin\n");
    clear.push_str(&format!("/FontName /{font_name} def\n/PaintType 0 def\n/FontType 1 def\n"));
    clear.push_str(&format!("/FontMatrix [{}] readonly def\n", list(&fm)));
    clear.push_str("/Encoding 256 array\n0 1 255 {1 index exch /.notdef put} for\n");
    for (code, sym) in &t.codes {
        clear.push_str(&format!("dup {} /{} put\n", code, it.names.text(*sym)));
    }
    clear.push_str("readonly def\n");
    clear.push_str(&format!("/FontBBox {{{}}} readonly def\n", list(&bbox)));
    clear.push_str("currentdict end\ncurrentfile eexec\n");

    let len_iv = get(&private, "lenIV").and_then(|o| o.num()).unwrap_or(4.0) as i64;
    let mut p: Vec<u8> = Vec::new();
    let subrs = match get(&private, "Subrs") {
        Some(Obj { v: Val::Arr(a), .. }) => Some(a.to_vec()),
        _ => None,
    };
    p.extend_from_slice(b"dup /Private 24 dict dup begin\n");
    p.extend_from_slice(b"/RD {string currentfile exch readstring pop} executeonly def\n/ND {noaccess def} executeonly def\n/NP {noaccess put} executeonly def\n");
    for (k, v) in private.entries() {
        let Val::Name(k) = k.v else { continue };
        let key = it.names.text(k);
        if matches!(key.as_str(), "-|" | "|-" | "|" | "RD" | "ND" | "NP" | "Subrs" | "OtherSubrs" | "password" | "MinFeature" | "lenIV") {
            continue;
        }
        let text = match &v.v {
            Val::Int(_) | Val::Real(_) => {
                let n = v.num().unwrap_or(0.0);
                // An impossible blue scale (the Microsoft driver writes its
                // blue shift under this name) makes rasterisers reject the
                // font; the default serves.
                if key == "BlueScale" && !(0.0..=0.5).contains(&n) {
                    continue;
                }
                ps_num(n)
            }
            Val::Bool(b) => b.to_string(),
            Val::Arr(a) if !v.x => match a.nums() {
                Some(n) => format!("[{}]", list(&n)),
                None => continue,
            },
            _ => continue,
        };
        p.extend_from_slice(format!("/{key} {text} def\n").as_bytes());
    }
    p.extend_from_slice(format!("/MinFeature {{16 16}} def\n/password 5839 def\n/lenIV {len_iv} def\n").as_bytes());
    if let Some(subrs) = subrs {
        p.extend_from_slice(format!("/Subrs {} array\n", subrs.len()).as_bytes());
        for (n, s) in subrs.iter().enumerate() {
            if let Val::Str(s) = &s.v {
                p.extend_from_slice(format!("dup {} {} RD ", n, s.len).as_bytes());
                s.with(|b| p.extend_from_slice(b));
                p.extend_from_slice(b" NP\n");
            }
        }
        p.extend_from_slice(b"ND\n");
    }
    let glyphs: Vec<(Obj, Obj)> = chars.entries().into_iter().filter(|(k, v)| matches!(k.v, Val::Name(_)) && matches!(v.v, Val::Str(_))).collect();
    p.extend_from_slice(format!("2 index /CharStrings {} dict dup begin\n", glyphs.len()).as_bytes());
    for (k, v) in &glyphs {
        let (Val::Name(k), Val::Str(s)) = (&k.v, &v.v) else { continue };
        p.extend_from_slice(format!("/{} {} RD ", it.names.text(*k), s.len).as_bytes());
        s.with(|b| p.extend_from_slice(b));
        p.extend_from_slice(b" ND\n");
    }
    p.extend_from_slice(b"end\nend\nreadonly put\nnoaccess put\ndup /FontName get exch definefont pop\nmark currentfile closefile\n");
    let enc = eexec(&p);
    let mut trailer = String::new();
    for _ in 0..8 {
        trailer.push_str(&"0".repeat(64));
        trailer.push('\n');
    }
    trailer.push_str("cleartomark\n");
    let mut out = clear.into_bytes();
    let l1 = out.len();
    out.extend_from_slice(&enc);
    out.extend_from_slice(trailer.as_bytes());
    Ok((out, l1, enc.len(), trailer.len()))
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

pub fn write(it: &mut Interp) -> Result<Output, PsError> {
    let pages = std::mem::take(&mut it.g.pages);
    let title = it.title.clone().or_else(|| it.opts.title.clone());
    let mut w = Writer { doc: Document::with_version("1.7"), it, font_ids: HashMap::new(), image_ids: HashMap::new(), pattern_ids: HashMap::new(), lookups: HashMap::new(), unsearchable: BTreeSet::new() };
    let pages_id = w.doc.new_object_id();
    let mut kids = Vec::with_capacity(pages.len());
    for p in &pages {
        let res = w.resources(&p.fonts, &p.xobjs, &p.patterns)?;
        let content = flate_stream(&mut w.doc, Dictionary::new(), &p.content);
        let mut page = dictionary! {
            "Type" => name("Page"),
            "Parent" => pages_id,
            "MediaBox" => reals(&[0.0, 0.0, p.width, p.height]),
            "Resources" => res,
            "Contents" => content,
        };
        if p.rotate != 0 {
            page.set("Rotate", p.rotate as i64);
        }
        let page = w.doc.add_object(page);
        kids.push(Object::Reference(page));
    }
    let count = kids.len();
    w.doc.objects.insert(pages_id, Object::Dictionary(dictionary! { "Type" => name("Pages"), "Kids" => Object::Array(kids), "Count" => count as i64 }));
    let catalog = w.doc.add_object(dictionary! { "Type" => name("Catalog"), "Pages" => pages_id });
    let mut info = dictionary! { "Producer" => Object::string_literal("Docura PDF (pdf_ps)") };
    if let Some(t) = &title {
        info.set("Title", text_string(t));
    }
    let info = w.doc.add_object(info);
    w.doc.trailer.set("Root", catalog);
    w.doc.trailer.set("Info", info);
    let mut pdf = Vec::new();
    w.doc.save_to(&mut pdf).map_err(|e| PsError::Output(e.to_string()))?;
    let unsearchable = std::mem::take(&mut w.unsearchable);
    let it = w.it;
    if !unsearchable.is_empty() {
        let names: Vec<String> = unsearchable.into_iter().collect();
        it.warn(format!("Text in these fonts is visible but cannot be searched or copied (the original font was not found): {}", names.join(", ")));
    }
    Ok(Output { pdf, pages: count, title: it.title.clone(), warnings: std::mem::take(&mut it.warnings) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_prediction_can_be_undone() {
        // A gradient with noise, 7 x 5 RGB.
        let (w, h, bpp) = (7usize, 5usize, 3usize);
        let data: Vec<u8> = (0..w * h * bpp).map(|k| ((k * 37) % 251) as u8 ^ (k / 9) as u8).collect();
        let pred = png_predict(&data, w * bpp, bpp);
        assert_eq!(pred.len(), data.len() + h);
        let stride = w * bpp;
        let mut back: Vec<u8> = Vec::new();
        for (n, row) in pred.chunks(stride + 1).enumerate() {
            for k in 0..stride {
                let a = if k >= bpp { back[n * stride + k - bpp] } else { 0 } as i32;
                let b = if n > 0 { back[(n - 1) * stride + k] } else { 0 } as i32;
                let c = if n > 0 && k >= bpp { back[(n - 1) * stride + k - bpp] } else { 0 } as i32;
                let p = match row[0] {
                    0 => 0,
                    1 => a,
                    2 => b,
                    3 => (a + b) / 2,
                    _ => {
                        let p = a + b - c;
                        let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                        if pa <= pb && pa <= pc {
                            a
                        } else if pb <= pc {
                            b
                        } else {
                            c
                        }
                    }
                };
                back.push((row[1 + k] as i32 + p) as u8);
            }
        }
        assert_eq!(back, data);
    }

    #[test]
    fn eexec_round_trip() {
        let enc = eexec(b"dup /Private");
        let mut r: u16 = 55665;
        let dec: Vec<u8> = enc
            .iter()
            .map(|&c| {
                let p = c ^ (r >> 8) as u8;
                r = (c as u16).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
                p
            })
            .collect();
        assert_eq!(&dec[4..], b"dup /Private");
        // Must not look like hexadecimal text.
        assert!(!enc[..4].iter().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn to_unicode_lists_codes_as_utf16() {
        let m = BTreeMap::from([(36u32, "A".to_string()), (1000, "\u{1F600}".to_string())]);
        let s = String::from_utf8(to_unicode_cmap(&m, true)).unwrap();
        assert!(s.contains("<0024> <0041>"));
        assert!(s.contains("<03E8> <D83DDE00>"));
        assert!(s.contains("2 beginbfchar"));
    }
}
