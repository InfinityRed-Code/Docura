//! Fonts and text.
//!
//! Text stays text: a glyph shown by the program becomes a glyph of an
//! embedded font in the PDF, never a bitmap or (for fonts with a font
//! program) an outline. TrueType-flavoured fonts (Type 42, CIDFontType 2)
//! are collected in [`TtFont`] records and written as one TrueType program
//! per source font at the end, Type 1 fonts likewise. Type 3 fonts have no
//! font program; their glyph procedures are run and draw into the page.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::gfx::{inv, mul, td, tp, GlyphRun, M};
use crate::interp::{err, unsupported, Flow, Interp, R};
use crate::obj::*;
use crate::ops::pop_name;

pub enum GlyphSrc {
    /// `GlyphDirectory` as a dictionary (glyph index → string).
    Dir(Dict),
    /// `GlyphDirectory` as an array.
    DirArr(Arr),
}

pub struct TtFont {
    /// Bytes of metrics in front of each glyph of `GlyphDirectory`.
    pub metrics_bytes: usize,
    /// Tables of `sfnts` by tag.
    pub tables: BTreeMap<[u8; 4], Vec<u8>>,
    pub upem: f64,
    pub n_hmetrics: usize,
    pub num_glyphs: usize,
    pub sources: Vec<GlyphSrc>,
}

impl TtFont {
    /// Advance width of a glyph in em.
    pub fn width(&self, gid: u32) -> f64 {
        let Some(hmtx) = self.tables.get(b"hmtx") else { return 0.0 };
        if self.n_hmetrics == 0 {
            return 0.0;
        }
        let ix = (gid as usize).min(self.n_hmetrics - 1) * 4;
        match hmtx.get(ix..ix + 2) {
            Some(b) => u16::from_be_bytes([b[0], b[1]]) as f64 / self.upem,
            None => 0.0,
        }
    }
}

pub struct T1Font {
    pub dict: Dict,
    /// Advance widths by glyph name, in glyph units.
    pub widths: HashMap<Sym, f64>,
    /// Glyph name shown for each code.
    pub codes: BTreeMap<u8, Sym>,
}

pub enum FontKind {
    Tt(TtFont),
    T1(T1Font),
}

pub struct FontRec {
    pub kind: FontKind,
    pub used: BTreeSet<u32>,
    /// Name in the program (`F0`).
    pub ps_name: String,
    /// Name of the real font, when the program says it.
    pub real_name: Option<String>,
    /// Glyph names by glyph index, for fonts that have them.
    pub glyph_names: HashMap<u32, String>,
}

#[derive(Default)]
pub struct Fonts {
    pub recs: Vec<FontRec>,
    by_key: HashMap<usize, usize>,
    by_sig: HashMap<u64, usize>,
    /// Glyph selected by `cshow` for the procedure it is calling.
    cshow: Option<CShow>,
    /// Width set by a Type 3 glyph procedure.
    t3_width: Option<(f64, f64)>,
    /// Glyph outline stroke that may merge with the fill that follows.
    pub pending_stroke: Option<PendingStroke>,
}

pub struct PendingStroke {
    pub glyphs: Vec<GlyphRun>,
    pub paint: crate::gfx::Paint,
    pub lw: f64,
    pub clip: crate::gfx::Clip,
}

struct CShow {
    font: usize,
    low: u8,
    cid: u32,
}

impl Fonts {
    pub fn is_wide(&self, id: usize) -> bool {
        matches!(self.recs[id].kind, FontKind::Tt(_))
    }
}

fn fnv(h: &mut u64, b: &[u8]) {
    for &c in b {
        *h ^= c as u64;
        *h = h.wrapping_mul(0x100000001b3);
    }
}

fn font_matrix(i: &mut Interp, d: &Dict) -> M {
    match i.dget(d, "FontMatrix") {
        Some(Obj { v: Val::Arr(a), .. }) => match a.nums() {
            Some(v) if v.len() == 6 => [v[0], v[1], v[2], v[3], v[4], v[5]],
            _ => crate::gfx::IDENT,
        },
        _ => crate::gfx::IDENT,
    }
}

/// Horizontal scale of the font as it was defined, before `scalefont`.
pub fn base_scale(i: &mut Interp, d: &Dict) -> f64 {
    match i.dget(d, ".basematrix") {
        Some(Obj { v: Val::Arr(a), .. }) => a.nums().filter(|v| v.len() == 6 && v[0].abs() > 1e-9 && v[0].is_finite()).map_or(0.001, |v| v[0]),
        _ => 0.001,
    }
}

fn font_type(i: &mut Interp, d: &Dict) -> i32 {
    i.dget_num(d, "FontType").unwrap_or(-1.0) as i32
}

/// Join the strings of `sfnts` and split them into tables.
fn parse_sfnts(i: &mut Interp, sfnts: &Arr) -> R<BTreeMap<[u8; 4], Vec<u8>>> {
    let parts: Vec<Vec<u8>> = sfnts
        .to_vec()
        .iter()
        .map(|o| match &o.v {
            Val::Str(s) => Ok(s.to_vec()),
            _ => err("invalidfont", "sfnts must hold strings"),
        })
        .collect::<R<_>>()?;
    let total: usize = parts.iter().map(Vec::len).sum();
    i.charge(total)?;
    // Strings may carry one padding byte at the end (Type 42 specification);
    // try with and without it.
    let try_parse = |drop_pad: bool| -> Option<BTreeMap<[u8; 4], Vec<u8>>> {
        let mut data = Vec::with_capacity(total);
        for p in &parts {
            let n = if drop_pad && p.len() % 2 == 1 { p.len() - 1 } else { p.len() };
            data.extend_from_slice(&p[..n]);
        }
        if data.len() < 12 {
            return None;
        }
        let n = u16::from_be_bytes([data[4], data[5]]) as usize;
        let mut tables = BTreeMap::new();
        for k in 0..n {
            let e = data.get(12 + 16 * k..28 + 16 * k)?;
            let tag = [e[0], e[1], e[2], e[3]];
            let off = u32::from_be_bytes([e[8], e[9], e[10], e[11]]) as usize;
            let len = u32::from_be_bytes([e[12], e[13], e[14], e[15]]) as usize;
            if &tag == b"gdir" || len == 0 {
                continue;
            }
            tables.insert(tag, data.get(off..off.checked_add(len)?)?.to_vec());
        }
        let head = tables.get(b"head")?;
        (head.len() >= 54 && head[12..16] == [0x5F, 0x0F, 0x3C, 0xF5]).then_some(tables)
    };
    try_parse(false).or_else(|| try_parse(true)).ok_or(Flow::Err("invalidfont", "sfnts is not a TrueType font".into()))
}

/// The record for a TrueType-flavoured font dictionary.
fn tt_font(i: &mut Interp, d: &Dict) -> R<usize> {
    let Some(Obj { v: Val::Arr(sfnts), .. }) = i.dget(d, "sfnts") else { return err("invalidfont", "no sfnts") };
    let key = std::rc::Rc::as_ptr(&sfnts.data) as usize;
    let gdir = i.dget(d, "GlyphDirectory");
    let gkey = match &gdir {
        Some(Obj { v: Val::Dict(g), .. }) => g.ptr(),
        Some(Obj { v: Val::Arr(a), .. }) => std::rc::Rc::as_ptr(&a.data) as usize,
        _ => 0,
    };
    if let Some(&id) = i.g.fonts.by_key.get(&(key ^ gkey.rotate_left(17))) {
        return Ok(id);
    }
    let tables = parse_sfnts(i, &sfnts)?;
    let mut sig = 0xcbf29ce484222325u64;
    for t in [b"head", b"hhea", b"maxp", b"hmtx", b"glyf"] {
        if let Some(b) = tables.get(t) {
            // The checksum adjustment in head differs between subsets.
            if t == b"head" {
                fnv(&mut sig, &b[..8]);
                fnv(&mut sig, &b[12..]);
            } else {
                fnv(&mut sig, b);
            }
        }
    }
    let src = match gdir {
        Some(Obj { v: Val::Dict(g), .. }) => Some(GlyphSrc::Dir(g)),
        Some(Obj { v: Val::Arr(a), .. }) => Some(GlyphSrc::DirArr(a)),
        _ => None,
    };
    let id = match i.g.fonts.by_sig.get(&sig) {
        Some(&id) => {
            if let (FontKind::Tt(t), Some(s)) = (&mut i.g.fonts.recs[id].kind, src) {
                t.sources.push(s);
            }
            id
        }
        None => {
            if i.g.fonts.recs.len() >= i.limits.max_resources {
                return Err(Flow::Fatal(crate::PsError::Limit("too many fonts".into())));
            }
            let head = &tables[b"head"];
            let upem = u16::from_be_bytes([head[18], head[19]]) as f64;
            let n_hmetrics = tables.get(b"hhea").filter(|h| h.len() >= 36).map_or(0, |h| u16::from_be_bytes([h[34], h[35]]) as usize);
            let num_glyphs = tables.get(b"maxp").filter(|m| m.len() >= 6).map_or(0, |m| u16::from_be_bytes([m[4], m[5]]) as usize);
            if upem == 0.0 || num_glyphs == 0 {
                return err("invalidfont", "TrueType font without glyphs");
            }
            let metrics_bytes = match i.dget_num(d, "MetricsCount").unwrap_or(0.0) as i32 {
                2 => 4,
                4 => 8,
                _ => 0,
            };
            let ps_name = match i.dget(d, "CIDFontName").or_else(|| i.dget(d, "FontName")) {
                Some(o) => String::from_utf8_lossy(&crate::ops::to_text(i, &o)).into_owned(),
                None => String::new(),
            };
            let short = ps_name.strip_suffix("_CIDFont").unwrap_or(&ps_name).to_string();
            let real_name = i.font_hints.get(short.as_bytes()).cloned();
            let id = i.g.fonts.recs.len();
            i.g.fonts.recs.push(FontRec { kind: FontKind::Tt(TtFont { metrics_bytes, tables, upem, n_hmetrics, num_glyphs, sources: src.into_iter().collect() }), used: BTreeSet::new(), ps_name: short, real_name, glyph_names: HashMap::new() });
            i.g.fonts.by_sig.insert(sig, id);
            id
        }
    };
    i.g.fonts.by_key.insert(key ^ gkey.rotate_left(17), id);
    Ok(id)
}

/// Decrypt a Type 1 charstring and read its advance width (`hsbw`/`sbw`).
fn t1_width(cs: &[u8], len_iv: usize) -> Option<f64> {
    let mut r: u16 = 4330;
    let mut plain = Vec::with_capacity(cs.len());
    for &c in cs {
        plain.push(c ^ (r >> 8) as u8);
        r = (c as u16).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
    }
    let p = plain.get(len_iv..)?;
    let mut st: Vec<f64> = Vec::new();
    let mut k = 0;
    while k < p.len() {
        let v = p[k];
        k += 1;
        match v {
            13 => return st.get(1).copied(),
            12 => {
                let w = *p.get(k)?;
                k += 1;
                match w {
                    7 => return st.get(2).copied(),
                    12 => {
                        let b = st.pop()?;
                        let a = st.pop()?;
                        st.push(a / b);
                    }
                    _ => return None,
                }
            }
            32..=246 => st.push(v as f64 - 139.0),
            247..=250 => {
                let b = *p.get(k)? as f64;
                k += 1;
                st.push((v as f64 - 247.0) * 256.0 + b + 108.0);
            }
            251..=254 => {
                let b = *p.get(k)? as f64;
                k += 1;
                st.push(-(v as f64 - 251.0) * 256.0 - b - 108.0);
            }
            255 => {
                let b = p.get(k..k + 4)?;
                k += 4;
                st.push(i32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64);
            }
            _ => return None,
        }
    }
    None
}

fn t1_font(i: &mut Interp, d: &Dict) -> R<usize> {
    let Some(Obj { v: Val::Dict(cs), .. }) = i.dget(d, "CharStrings") else { return err("invalidfont", "no CharStrings") };
    let key = cs.ptr();
    if let Some(&id) = i.g.fonts.by_key.get(&key) {
        return Ok(id);
    }
    if !matches!(i.dget(d, "Private"), Some(Obj { v: Val::Dict(_), .. })) {
        return err("invalidfont", "Type 1 font without Private dictionary");
    }
    if i.g.fonts.recs.len() >= i.limits.max_resources {
        return Err(Flow::Fatal(crate::PsError::Limit("too many fonts".into())));
    }
    let ps_name = match i.dget(d, "FontName") {
        Some(o) => String::from_utf8_lossy(&crate::ops::to_text(i, &o)).into_owned(),
        None => String::new(),
    };
    let real_name = match i.dget(d, "FontInfo") {
        Some(Obj { v: Val::Dict(fi), .. }) => match i.dget(&fi, "FullName").or_else(|| i.dget(&fi, "FamilyName")) {
            Some(Obj { v: Val::Str(s), .. }) => Some(String::from_utf8_lossy(&s.to_vec()).into_owned()),
            _ => None,
        },
        _ => None,
    };
    let id = i.g.fonts.recs.len();
    i.g.fonts.recs.push(FontRec { kind: FontKind::T1(T1Font { dict: d.clone(), widths: HashMap::new(), codes: BTreeMap::new() }), used: BTreeSet::new(), ps_name, real_name, glyph_names: HashMap::new() });
    i.g.fonts.by_key.insert(key, id);
    Ok(id)
}

/// One glyph to show.
struct Glyph {
    /// Font record, or `None` for a Type 3 glyph.
    font: Option<usize>,
    /// Code written to the PDF.
    code: u32,
    /// Advance in text space (one unit = one em).
    width: f64,
    /// Text space to user space.
    mat: M,
    /// Code as the program sees it (for `widthshow`, `cshow`).
    char_code: u32,
    /// Type 3: the font dictionary and the glyph selector.
    t3: Option<(Dict, Obj)>,
}

fn encoding_name(i: &mut Interp, d: &Dict, code: u8) -> Option<Sym> {
    match i.dget(d, "Encoding") {
        Some(Obj { v: Val::Arr(a), .. }) if (code as usize) < a.len => match a.get(code as usize).v {
            Val::Name(s) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

/// Split a string shown with font `d` into glyphs.
fn glyphs_of(i: &mut Interp, d: &Dict, bytes: &[u8]) -> R<Vec<Glyph>> {
    let ft = font_type(i, d);
    let fm = font_matrix(i, d);
    let mut out = Vec::with_capacity(bytes.len());
    match ft {
        0 => {
            if i.dget_num(d, "FMapType").unwrap_or(0.0) as i32 != 9 {
                return unsupported("composite fonts without a CMap");
            }
            let Some(Obj { v: Val::Dict(cmap), .. }) = i.dget(d, "CMap") else { return err("invalidfont", "composite font without CMap") };
            if i.dget_num(&cmap, "WMode").unwrap_or(0.0) != 0.0 {
                return unsupported("vertical writing mode");
            }
            let Some(Obj { v: Val::Arr(deps), .. }) = i.dget(d, "FDepVector") else { return err("invalidfont", "no FDepVector") };
            let Some(Obj { v: Val::Dict(leaf), .. }) = deps.to_vec().first().cloned() else { return err("invalidfont", "empty FDepVector") };
            if i.dget(&leaf, "sfnts").is_none() {
                return unsupported("CID fonts with PostScript outlines (CIDFontType 0)");
            }
            let id = tt_font(i, &leaf)?;
            let mat = mul(&font_matrix(i, &leaf), &fm);
            let ranges = cmap_table(i, &cmap)?;
            let mut k = 0;
            while k < bytes.len() {
                let (code, len) = ranges.next_code(&bytes[k..]);
                k += len;
                let cid = ranges.cid(code);
                let gid = cid_to_gid(i, &leaf, cid);
                let FontKind::Tt(t) = &i.g.fonts.recs[id].kind else { unreachable!() };
                out.push(Glyph { font: Some(id), code: gid, width: t.width(gid), mat, char_code: code, t3: None });
            }
        }
        42 | 11 => {
            let id = tt_font(i, d)?;
            let is_cid = i.dget(d, "CIDFontType").is_some();
            for &b in bytes {
                let gid = if is_cid {
                    // A CIDFont as current font: inside `cshow`, the byte
                    // stands for the glyph cshow selected.
                    match &i.g.fonts.cshow {
                        Some(c) if c.font == id && c.low == b => c.cid,
                        _ => b as u32,
                    }
                } else {
                    let name = encoding_name(i, d, b);
                    let gid = match (name, i.dget(d, "CharStrings")) {
                        (Some(n), Some(Obj { v: Val::Dict(cs), .. })) => match cs.name(n).or_else(|| i.names.lookup(b".notdef").and_then(|nd| cs.name(nd))) {
                            Some(Obj { v: Val::Int(g), .. }) => g.max(0) as u32,
                            _ => 0,
                        },
                        _ => 0,
                    };
                    if let Some(n) = name {
                        let text = i.names.text(n);
                        i.g.fonts.recs[id].glyph_names.entry(gid).or_insert(text);
                    }
                    gid
                };
                let gid = if is_cid { cid_to_gid(i, d, gid) } else { gid };
                let FontKind::Tt(t) = &i.g.fonts.recs[id].kind else { unreachable!() };
                out.push(Glyph { font: Some(id), code: gid, width: t.width(gid), mat: fm, char_code: b as u32, t3: None });
            }
        }
        1 => {
            let id = t1_font(i, d)?;
            let Some(Obj { v: Val::Dict(cs), .. }) = i.dget(d, "CharStrings") else { unreachable!() };
            let len_iv = match i.dget(d, "Private") {
                Some(Obj { v: Val::Dict(p), .. }) => i.dget_num(&p, "lenIV").unwrap_or(4.0).max(0.0) as usize,
                _ => 4,
            };
            let notdef = i.n(".notdef");
            // Text space is the em: glyph units divided by the scale of the
            // font as defined (usually 1/1000).
            let unit = base_scale(i, d);
            let mat = mul(&[1.0 / unit, 0.0, 0.0, 1.0 / unit, 0.0, 0.0], &fm);
            for &b in bytes {
                let name = encoding_name(i, d, b).filter(|n| cs.name(*n).is_some()).unwrap_or(notdef);
                let known = match &i.g.fonts.recs[id].kind {
                    FontKind::T1(t) => t.widths.get(&name).copied(),
                    _ => None,
                };
                let w = match known {
                    Some(w) => w,
                    None => {
                        let w = match cs.name(name) {
                            Some(Obj { v: Val::Str(s), .. }) => s.with(|c| t1_width(c, len_iv)).unwrap_or(0.0),
                            _ => 0.0,
                        };
                        if let FontKind::T1(t) = &mut i.g.fonts.recs[id].kind {
                            t.widths.insert(name, w);
                        }
                        w
                    }
                };
                if let FontKind::T1(t) = &mut i.g.fonts.recs[id].kind {
                    match t.codes.get(&b) {
                        Some(old) if *old != name => return unsupported("a Type 1 font whose encoding changes between uses"),
                        _ => {
                            t.codes.insert(b, name);
                        }
                    }
                }
                out.push(Glyph { font: Some(id), code: b as u32, width: w * unit, mat, char_code: b as u32, t3: None });
            }
        }
        3 => {
            for &b in bytes {
                let sel = if i.dget(d, "BuildGlyph").is_some() {
                    let name = encoding_name(i, d, b).unwrap_or_else(|| i.n(".notdef"));
                    Obj::name(name)
                } else {
                    Obj::int(b as i32)
                };
                out.push(Glyph { font: None, code: b as u32, width: 0.0, mat: fm, char_code: b as u32, t3: Some((d.clone(), sel)) });
            }
        }
        -1 => return err("invalidfont", "no FontType"),
        other => return unsupported(format!("fonts of type {other}")),
    }
    Ok(out)
}

fn cid_to_gid(i: &mut Interp, leaf: &Dict, cid: u32) -> u32 {
    match i.dget(leaf, "CIDMap") {
        Some(Obj { v: Val::Str(s), .. }) => {
            let gd = i.dget_num(leaf, "GDBytes").unwrap_or(2.0) as usize;
            let at = cid as usize * gd;
            if at + gd <= s.len {
                (0..gd).fold(0u32, |a, k| a << 8 | s.get(at + k) as u32)
            } else {
                cid
            }
        }
        Some(Obj { v: Val::Arr(a), .. }) => {
            // Several strings, read as one.
            let gd = i.dget_num(leaf, "GDBytes").unwrap_or(2.0) as usize;
            let mut at = cid as usize * gd;
            for o in a.to_vec() {
                if let Val::Str(s) = &o.v {
                    if at + gd <= s.len {
                        return (0..gd).fold(0u32, |acc, k| acc << 8 | s.get(at + k) as u32);
                    }
                    at = at.saturating_sub(s.len);
                }
            }
            cid
        }
        Some(Obj { v: Val::Int(off), .. }) => cid.wrapping_add(off as u32),
        _ => cid,
    }
}

struct CMapTable {
    /// (byte length, low, high)
    spaces: Vec<(usize, u32, u32)>,
    /// (low, high, first cid)
    ranges: Vec<(u32, u32, u32)>,
}

impl CMapTable {
    fn next_code(&self, b: &[u8]) -> (u32, usize) {
        for &(len, lo, hi) in &self.spaces {
            if b.len() >= len {
                let code = b[..len].iter().fold(0u32, |a, c| a << 8 | *c as u32);
                if code >= lo && code <= hi {
                    return (code, len);
                }
            }
        }
        let len = self.spaces.first().map_or(1, |s| s.0).min(b.len()).max(1);
        (b[..len].iter().fold(0u32, |a, c| a << 8 | *c as u32), len)
    }
    fn cid(&self, code: u32) -> u32 {
        self.ranges.iter().find(|r| code >= r.0 && code <= r.1).map_or(0, |r| r.2 + (code - r.0))
    }
}

fn cmap_table(i: &mut Interp, cmap: &Dict) -> R<CMapTable> {
    let code = |o: &Obj| -> Option<(u32, usize)> {
        match &o.v {
            Val::Str(s) if s.len >= 1 && s.len <= 4 => Some((s.to_vec().iter().fold(0u32, |a, c| a << 8 | *c as u32), s.len)),
            _ => None,
        }
    };
    let list = |i: &mut Interp, key: &str| -> Vec<Obj> {
        match i.dget(cmap, key) {
            Some(Obj { v: Val::Arr(a), .. }) => a.to_vec(),
            _ => Vec::new(),
        }
    };
    let mut t = CMapTable { spaces: Vec::new(), ranges: Vec::new() };
    for c in list(i, ".codespace").chunks(2) {
        if let [lo, hi] = c {
            if let (Some((l, n)), Some((h, _))) = (code(lo), code(hi)) {
                t.spaces.push((n, l, h));
            }
        }
    }
    for c in list(i, ".cidrange").chunks(3) {
        if let [lo, hi, cid] = c {
            if let (Some((l, _)), Some((h, _)), Val::Int(cid)) = (code(lo), code(hi), &cid.v) {
                t.ranges.push((l, h, *cid as u32));
            }
        }
    }
    for c in list(i, ".cidchar").chunks(2) {
        if let [lo, cid] = c {
            if let (Some((l, _)), Val::Int(cid)) = (code(lo), &cid.v) {
                t.ranges.push((l, l, *cid as u32));
            }
        }
    }
    if t.spaces.is_empty() || t.ranges.is_empty() {
        if i.dget(cmap, ".bfrange").is_some() || i.dget(cmap, ".bfchar").is_some() {
            return unsupported("CMaps that select fonts by character name (bfrange)");
        }
        return err("invalidfont", "CMap without code space or CID ranges");
    }
    Ok(t)
}

#[derive(Clone, Copy)]
enum Extra<'a> {
    None,
    /// ashow / widthshow / awidthshow: (ax, ay, cx, cy, char)
    Adjust(f64, f64, f64, f64, i64),
    /// xshow / yshow / xyshow displacements, by glyph.
    Disp(&'a [(f64, f64)]),
}

/// Paint or measure glyphs, starting at the current point.
fn run_glyphs(i: &mut Interp, glyphs: Vec<Glyph>, extra: Extra, paint: bool, path: bool) -> R<(f64, f64)> {
    let ctm = i.g.gs.ctm;
    let Some(back) = inv(&ctm) else { return err("undefinedresult", "matrix not invertible") };
    let (mut x, mut y) = if paint || path { i.g.user_cur()? } else { (0.0, 0.0) };
    let (x0, y0) = (x, y);
    for (n, g) in glyphs.into_iter().enumerate() {
        let (mut dx, mut dy) = td(&g.mat, g.width, 0.0);
        if let Some((font, sel)) = &g.t3 {
            // Type 3: run the glyph procedure with the glyph's origin at
            // the current point.
            let proc = match i.dget(font, "BuildGlyph").or_else(|| i.dget(font, "BuildChar")) {
                Some(p) => p,
                None => return err("invalidfont", "Type 3 font without BuildGlyph or BuildChar"),
            };
            i.g.fonts.t3_width = None;
            if paint {
                let saved = i.g.gs.clone();
                let depth = i.g.stack_depth();
                i.g.gs.ctm = mul(&mul(&g.mat, &[1.0, 0.0, 0.0, 1.0, x, y]), &ctm);
                i.g.newpath();
                i.push(Obj::lit(Val::Dict(font.clone())))?;
                i.push(sel.clone())?;
                let r = i.call(&proc);
                i.g.truncate_stack(depth);
                i.g.gs = saved;
                r?;
            } else if path {
                return unsupported("charpath with a Type 3 font");
            } else {
                // Measuring needs the width the procedure sets; run it
                // with painting switched off.
                let saved = i.g.gs.clone();
                let depth = i.g.stack_depth();
                let canvas = i.g.swap_canvas(crate::gfx::Canvas::new());
                i.push(Obj::lit(Val::Dict(font.clone())))?;
                i.push(sel.clone())?;
                let r = i.call(&proc);
                i.g.canvas = canvas;
                i.g.truncate_stack(depth);
                i.g.gs = saved;
                r?;
            }
            let (wx, wy) = i.g.fonts.t3_width.take().unwrap_or((0.0, 0.0));
            (dx, dy) = td(&g.mat, wx, wy);
        } else if let Some(id) = g.font {
            i.g.fonts.recs[id].used.insert(g.code);
            if paint || path {
                // Text space → device space, with the glyph origin at (x, y).
                let t = mul(&mul(&g.mat, &[1.0, 0.0, 0.0, 1.0, x, y]), &ctm);
                if path {
                    i.g.gs.glyphs.push(GlyphRun { font: id, code: g.code, mat: t, width: g.width });
                } else {
                    i.g.flush_pending();
                    let paint = i.g.gs.paint()?;
                    let clip = i.g.gs.clip.clone();
                    let wide = i.g.fonts.is_wide(id);
                    i.g.canvas.glyph(&clip, &paint, id, wide, g.code, [t[0], t[1], t[2], t[3]], (t[4], t[5]), g.width, 0, None);
                }
            }
        }
        match extra {
            Extra::None => {}
            Extra::Adjust(ax, ay, cx, cy, ch) => {
                dx += ax;
                dy += ay;
                if g.char_code as i64 == ch {
                    dx += cx;
                    dy += cy;
                }
            }
            Extra::Disp(d) => match d.get(n) {
                Some(&(ddx, ddy)) => (dx, dy) = (ddx, ddy),
                None => return err("rangecheck", "too few displacements"),
            },
        }
        x += dx;
        y += dy;
    }
    if paint || path {
        let p = tp(&ctm, x, y);
        i.g.gs.cur = Some(p);
        if !path {
            // The path is only a current point now.
            i.g.gs.path.clear();
            i.g.gs.path.push(crate::gfx::Seg::M(p.0, p.1));
            i.g.gs.start = Some(p);
        }
    }
    let _ = back;
    Ok((x - x0, y - y0))
}

fn current_font(i: &mut Interp) -> R<Dict> {
    i.g.gs.font.clone().ok_or(Flow::Err("invalidfont", "no current font".into()))
}

fn show(i: &mut Interp, extra: Extra) -> R {
    let s = i.pop_str()?.to_vec();
    let f = current_font(i)?;
    let g = glyphs_of(i, &f, &s)?;
    run_glyphs(i, g, extra, true, false).map(|_| ())
}

fn disp_show(i: &mut Interp, mode: u8) -> R {
    let a = i.pop()?;
    let v = match &a.v {
        Val::Arr(a) => a.nums().ok_or(Flow::Err("typecheck", "displacements".into()))?,
        _ => return unsupported("displacements as encoded number string"),
    };
    let d: Vec<(f64, f64)> = match mode {
        0 => v.iter().map(|x| (*x, 0.0)).collect(),
        1 => v.iter().map(|y| (0.0, *y)).collect(),
        _ => v.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0], c[1])).collect(),
    };
    show(i, Extra::Disp(&d))
}

pub fn definefont(i: &mut Interp) -> R {
    let d = i.pop_dict()?;
    let key = i.pop()?;
    if i.dget(&d, "FontType").is_none() {
        return err("invalidfont", "no FontType");
    }
    if i.dget(&d, "FontMatrix").is_none() && font_type(i, &d) != 0 {
        return err("invalidfont", "no FontMatrix");
    }
    if i.dget(&d, "FontName").is_none() {
        i.dput(&d, "FontName", key.clone());
    }
    // The matrix of the font as defined: copies made by scalefont and
    // makefont carry it along, and the embedded font program needs it.
    if let Some(m) = i.dget(&d, "FontMatrix") {
        i.dput(&d, ".basematrix", m);
    }
    let fd = i.fontdir.clone();
    i.dict_put(&fd, key, Obj::lit(Val::Dict(d.clone())))?;
    i.push(Obj::lit(Val::Dict(d)))
}

pub fn findfont(i: &mut Interp) -> R {
    let key = i.pop()?;
    let k = i.key_of(&key)?;
    match i.fontdir.get(k) {
        Some(f) => i.push(f),
        None => {
            let t = crate::ops::to_text(i, &key);
            err("invalidfont", format!("font {} is not defined in the job (printer fonts are not supported)", String::from_utf8_lossy(&t)))
        }
    }
}

pub fn on_define_resource(_i: &mut Interp, _cat: Sym, _key: &Obj, _inst: &Dict) {}

fn copy_font(i: &mut Interp, d: &Dict, m: &M) -> R<Dict> {
    let n = Dict::new(d.len() + 1);
    i.charge(d.len() * 48 + 64)?;
    for (k, v) in d.entries() {
        let key = i.key_of(&k)?;
        n.put(key, k, v);
    }
    let fm = mul(&font_matrix(i, d), m);
    let a = i.new_arr(fm.iter().map(|v| Obj::real(*v)).collect())?;
    i.dput(&n, "FontMatrix", a);
    Ok(n)
}

fn make_type0(i: &mut Interp, name: Obj, cmap: Dict, leaves: Vec<Obj>) -> R<Dict> {
    let d = Dict::new(8);
    i.dput(&d, "FontType", Obj::int(0));
    i.dput(&d, "FMapType", Obj::int(9));
    i.dput(&d, "FontName", name);
    i.dput(&d, "CMap", Obj::lit(Val::Dict(cmap)));
    let m = i.new_arr(crate::gfx::IDENT.iter().map(|v| Obj::real(*v)).collect())?;
    i.dput(&d, "FontMatrix", m);
    let enc = i.new_arr((0..leaves.len() as i32).map(Obj::int).collect())?;
    i.dput(&d, "Encoding", enc);
    let deps = i.new_arr(leaves)?;
    i.dput(&d, "FDepVector", deps);
    Ok(d)
}

pub fn register(it: &mut Interp) {
    it.reg("definefont", definefont);
    it.reg("findfont", findfont);
    it.reg("undefinefont", |i| {
        let key = i.pop()?;
        let k = i.key_of(&key)?;
        i.fontdir.0.borrow_mut().map.remove(&k);
        Ok(())
    });
    it.reg("scalefont", |i| {
        let s = i.pop_num()?;
        let d = i.pop_dict()?;
        let n = copy_font(i, &d, &[s, 0.0, 0.0, s, 0.0, 0.0])?;
        i.push(Obj::lit(Val::Dict(n)))
    });
    it.reg("makefont", |i| {
        let a = i.pop_arr()?;
        let m = match a.nums() {
            Some(v) if v.len() == 6 => [v[0], v[1], v[2], v[3], v[4], v[5]],
            _ => return err("rangecheck", "makefont"),
        };
        let d = i.pop_dict()?;
        let n = copy_font(i, &d, &m)?;
        i.push(Obj::lit(Val::Dict(n)))
    });
    it.reg("setfont", |i| {
        let d = i.pop_dict()?;
        i.g.gs.font = Some(d);
        Ok(())
    });
    for n in ["currentfont", "rootfont"] {
        it.reg(n, |i| {
            let d = current_font(i)?;
            i.push(Obj::lit(Val::Dict(d)))
        });
    }
    it.reg("selectfont", |i| {
        let s = i.pop()?;
        findfont(i)?;
        let d = i.pop_dict()?;
        let m = match &s.v {
            Val::Arr(a) => match a.nums() {
                Some(v) if v.len() == 6 => [v[0], v[1], v[2], v[3], v[4], v[5]],
                _ => return err("rangecheck", "selectfont"),
            },
            _ => {
                let Some(k) = s.num() else { return err("typecheck", "selectfont") };
                [k, 0.0, 0.0, k, 0.0, 0.0]
            }
        };
        let n = copy_font(i, &d, &m)?;
        i.g.gs.font = Some(n);
        Ok(())
    });
    it.reg("composefont", |i| {
        let fonts = i.pop_arr()?;
        let cmap = i.pop()?;
        let name = i.pop()?;
        let cmap = match &cmap.v {
            Val::Dict(d) => d.clone(),
            _ => {
                let k = i.key_of(&cmap)?;
                let cat = i.n("CMap");
                match i.resources.get(&cat).and_then(|d| d.get(k)) {
                    Some(Obj { v: Val::Dict(d), .. }) => d,
                    _ => return err("undefinedresource", "CMap"),
                }
            }
        };
        let mut leaves = Vec::new();
        for f in fonts.to_vec() {
            match &f.v {
                Val::Dict(_) => leaves.push(f),
                _ => {
                    let k = i.key_of(&f)?;
                    let cat = i.n("CIDFont");
                    match i.resources.get(&cat).and_then(|d| d.get(k)).or_else(|| i.fontdir.get(k)) {
                        Some(d @ Obj { v: Val::Dict(_), .. }) => leaves.push(d),
                        _ => return err("undefinedresource", "CIDFont"),
                    }
                }
            }
        }
        let d = make_type0(i, name.clone(), cmap, leaves)?;
        i.push(name)?;
        i.push(Obj::lit(Val::Dict(d)))?;
        definefont(i)
    });
    it.reg("show", |i| show(i, Extra::None));
    it.reg("ashow", |i| {
        let s = i.pop()?;
        let v = i.pop_nums(2)?;
        i.push(s)?;
        show(i, Extra::Adjust(v[0], v[1], 0.0, 0.0, -1))
    });
    it.reg("widthshow", |i| {
        let s = i.pop()?;
        let c = i.pop_int()?;
        let v = i.pop_nums(2)?;
        i.push(s)?;
        show(i, Extra::Adjust(0.0, 0.0, v[0], v[1], c as i64))
    });
    it.reg("awidthshow", |i| {
        let s = i.pop()?;
        let a = i.pop_nums(2)?;
        let c = i.pop_int()?;
        let v = i.pop_nums(2)?;
        i.push(s)?;
        show(i, Extra::Adjust(a[0], a[1], v[0], v[1], c as i64))
    });
    it.reg("xshow", |i| disp_show(i, 0));
    it.reg("yshow", |i| disp_show(i, 1));
    it.reg("xyshow", |i| disp_show(i, 2));
    it.reg("stringwidth", |i| {
        let s = i.pop_str()?.to_vec();
        let f = current_font(i)?;
        let g = glyphs_of(i, &f, &s)?;
        let (w, h) = run_glyphs(i, g, Extra::None, false, false)?;
        i.push_num(w)?;
        i.push_num(h)
    });
    it.reg("charpath", |i| {
        let _stroke = i.pop_bool()?;
        let s = i.pop_str()?.to_vec();
        let f = current_font(i)?;
        let g = glyphs_of(i, &f, &s)?;
        if i.g.gs.path.iter().any(|s| !matches!(s, crate::gfx::Seg::M(..))) {
            return unsupported("charpath added to an existing path");
        }
        run_glyphs(i, g, Extra::None, false, true).map(|_| ())
    });
    it.reg("cshow", |i| {
        let s = i.pop_str()?.to_vec();
        let proc = i.pop_proc()?;
        let f = current_font(i)?;
        let glyphs = glyphs_of(i, &f, &s)?;
        let composite = font_type(i, &f) == 0;
        // In a composite font the procedure runs with the descendant font
        // as current font, scaled like the composite one.
        let leaf = if composite {
            let Some(Obj { v: Val::Arr(deps), .. }) = i.dget(&f, "FDepVector") else { unreachable!() };
            let Val::Dict(leaf) = deps.get(0).v else { unreachable!() };
            let fm = font_matrix(i, &f);
            Some(copy_font(i, &leaf, &fm)?)
        } else {
            None
        };
        for g in glyphs {
            let (wx, wy) = td(&g.mat, g.width, 0.0);
            let saved = i.g.fonts.cshow.take();
            if let (Some(leaf), Some(id)) = (&leaf, g.font) {
                i.g.gs.font = Some(leaf.clone());
                i.g.fonts.cshow = Some(CShow { font: id, low: (g.char_code & 0xff) as u8, cid: g.code });
            }
            i.push(Obj::int((g.char_code & 0xff) as i32))?;
            i.push_num(wx)?;
            i.push_num(wy)?;
            let r = i.call(&proc);
            i.g.fonts.cshow = saved;
            match r {
                Ok(()) => {}
                Err(Flow::Exit) => break,
                Err(e) => {
                    i.g.gs.font = Some(f);
                    return Err(e);
                }
            }
        }
        i.g.gs.font = Some(f);
        Ok(())
    });
    it.reg("kshow", |_| unsupported("kshow"));
    it.reg("glyphshow", |_| unsupported("glyphshow"));
    it.reg("setcachedevice", |i| {
        let v = i.pop_nums(6)?;
        i.g.fonts.t3_width = Some((v[0], v[1]));
        Ok(())
    });
    it.reg("setcachedevice2", |i| {
        let v = i.pop_nums(10)?;
        i.g.fonts.t3_width = Some((v[0], v[1]));
        Ok(())
    });
    it.reg("setcharwidth", |i| {
        let v = i.pop_nums(2)?;
        i.g.fonts.t3_width = Some((v[0], v[1]));
        Ok(())
    });
    it.reg("cachestatus", |i| {
        for _ in 0..7 {
            i.push(Obj::int(0))?;
        }
        Ok(())
    });

    // Encoding vectors.
    let std: Vec<Obj> = encoding_names(STANDARD).into_iter().map(|n| it.name_obj(n)).collect();
    let latin: Vec<Obj> = encoding_names(ISO_LATIN1).into_iter().map(|n| it.name_obj(n)).collect();
    let sd = it.systemdict.clone();
    let enc = it.n("Encoding");
    let res = it.resources.entry(enc).or_insert_with(|| Dict::new(4)).clone();
    for (name, v) in [("StandardEncoding", std), ("ISOLatin1Encoding", latin)] {
        let a = Obj::lit(Val::Arr(Arr::new(v)));
        it.dput(&sd, name, a.clone());
        it.dput(&res, name, a);
    }
    let _ = pop_name;
}

/// `code:name` pairs and `first-last:names…` runs; everything else `.notdef`.
const STANDARD: &str = "32:space exclam quotedbl numbersign dollar percent ampersand quoteright parenleft parenright asterisk plus comma hyphen period slash zero one two three four five six seven eight nine colon semicolon less equal greater question at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore quoteleft a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde 161:exclamdown cent sterling fraction yen florin section currency quotesingle quotedblleft guillemotleft guilsinglleft guilsinglright fi fl 177:endash dagger daggerdbl periodcentered 182:paragraph bullet quotesinglbase quotedblbase quotedblright guillemotright ellipsis perthousand 191:questiondown 193:grave acute circumflex tilde macron breve dotaccent dieresis 202:ring cedilla 205:hungarumlaut ogonek caron emdash 225:AE 227:ordfeminine 232:Lslash Oslash OE ordmasculine 241:ae 245:dotlessi 248:lslash oslash oe germandbls";

const ISO_LATIN1: &str = "32:space exclam quotedbl numbersign dollar percent ampersand quoteright parenleft parenright asterisk plus comma minus period slash zero one two three four five six seven eight nine colon semicolon less equal greater question at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore quoteleft a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde 144:dotlessi grave acute circumflex tilde macron breve dotaccent dieresis 154:ring cedilla 157:hungarumlaut ogonek caron space exclamdown cent sterling currency yen brokenbar section dieresis copyright ordfeminine guillemotleft logicalnot hyphen registered macron degree plusminus twosuperior threesuperior acute mu paragraph periodcentered cedilla onesuperior ordmasculine guillemotright onequarter onehalf threequarters questiondown Agrave Aacute Acircumflex Atilde Adieresis Aring AE Ccedilla Egrave Eacute Ecircumflex Edieresis Igrave Iacute Icircumflex Idieresis Eth Ntilde Ograve Oacute Ocircumflex Otilde Odieresis multiply Oslash Ugrave Uacute Ucircumflex Udieresis Yacute Thorn germandbls agrave aacute acircumflex atilde adieresis aring ae ccedilla egrave eacute ecircumflex edieresis igrave iacute icircumflex idieresis eth ntilde ograve oacute ocircumflex otilde odieresis divide oslash ugrave uacute ucircumflex udieresis yacute thorn ydieresis";

fn encoding_names(spec: &'static str) -> Vec<&'static str> {
    let mut v = vec![".notdef"; 256];
    let mut at = 0usize;
    for tok in spec.split(' ') {
        let name = match tok.split_once(':') {
            Some((code, name)) => {
                at = code.parse().unwrap();
                name
            }
            None => tok,
        };
        v[at] = name;
        at += 1;
    }
    v
}

/// Unicode of a glyph name (the common part of the Adobe Glyph List).
pub fn glyph_unicode(name: &str) -> Option<String> {
    let base = name.split('.').next().unwrap_or(name);
    if base.is_empty() {
        return None;
    }
    if let Some(hex) = base.strip_prefix("uni") {
        if hex.len() >= 4 && hex.len() % 4 == 0 && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return hex.as_bytes().chunks(4).map(|c| u32::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok().and_then(char::from_u32)).collect();
        }
    }
    if let Some(hex) = base.strip_prefix('u') {
        if (4..=6).contains(&hex.len()) && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return u32::from_str_radix(hex, 16).ok().and_then(char::from_u32).map(String::from);
        }
    }
    if base.len() == 1 && base.as_bytes()[0].is_ascii_alphabetic() {
        return Some(base.to_string());
    }
    if base.contains('_') {
        return base.split('_').map(glyph_unicode).collect();
    }
    let latin = encoding_names(ISO_LATIN1);
    if let Some(code) = (32..256).find(|c| latin[*c] == base && !(144..160).contains(c)) {
        let ch = match (code, base) {
            (39, _) => '\u{2019}',
            (96, _) => '\u{2018}',
            (45, _) => '\u{2212}',
            _ => char::from_u32(code as u32)?,
        };
        return Some(ch.to_string());
    }
    let other: &[(&str, u32)] = &[
        ("hyphen", 0x2D), ("quotesingle", 0x27), ("grave", 0x60), ("fraction", 0x2044), ("florin", 0x192), ("quotedblleft", 0x201C), ("quotedblright", 0x201D), ("guilsinglleft", 0x2039), ("guilsinglright", 0x203A),
        ("endash", 0x2013), ("emdash", 0x2014), ("dagger", 0x2020), ("daggerdbl", 0x2021), ("bullet", 0x2022), ("quotesinglbase", 0x201A), ("quotedblbase", 0x201E), ("ellipsis", 0x2026), ("perthousand", 0x2030),
        ("circumflex", 0x2C6), ("tilde", 0x2DC), ("breve", 0x2D8), ("dotaccent", 0x2D9), ("ring", 0x2DA), ("hungarumlaut", 0x2DD), ("ogonek", 0x2DB), ("caron", 0x2C7), ("Lslash", 0x141), ("lslash", 0x142), ("OE", 0x152), ("oe", 0x153),
        ("dotlessi", 0x131), ("Euro", 0x20AC), ("Scaron", 0x160), ("scaron", 0x161), ("Zcaron", 0x17D), ("zcaron", 0x17E), ("Ydieresis", 0x178), ("trademark", 0x2122), ("minus", 0x2212), ("nbspace", 0xA0), ("sfthyphen", 0xAD),
    ];
    if let Some((_, u)) = other.iter().find(|(n, _)| *n == base) {
        return char::from_u32(*u).map(String::from);
    }
    match base {
        "fi" => Some("fi".into()),
        "fl" => Some("fl".into()),
        "ff" => Some("ff".into()),
        "ffi" => Some("ffi".into()),
        "ffl" => Some("ffl".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_names_to_unicode() {
        assert_eq!(glyph_unicode("A").as_deref(), Some("A"));
        assert_eq!(glyph_unicode("adieresis").as_deref(), Some("ä"));
        assert_eq!(glyph_unicode("uni20AC").as_deref(), Some("€"));
        assert_eq!(glyph_unicode("uni00660069").as_deref(), Some("fi"));
        assert_eq!(glyph_unicode("u1F600").as_deref(), Some("\u{1F600}"));
        assert_eq!(glyph_unicode("f_i").as_deref(), Some("fi"));
        assert_eq!(glyph_unicode("a.sc").as_deref(), Some("a"));
        assert_eq!(glyph_unicode("Euro").as_deref(), Some("€"));
        assert_eq!(glyph_unicode("zero").as_deref(), Some("0"));
        assert_eq!(glyph_unicode("g123"), None);
        assert_eq!(glyph_unicode(".notdef"), None);
    }

    #[test]
    fn encodings_have_the_usual_names() {
        let s = encoding_names(STANDARD);
        assert_eq!((s[32], s[65], s[126], s[161], s[174], s[251], s[0], s[127]), ("space", "A", "asciitilde", "exclamdown", "fi", "germandbls", ".notdef", ".notdef"));
        let l = encoding_names(ISO_LATIN1);
        assert_eq!((l[160], l[228], l[255], l[144]), ("space", "adieresis", "ydieresis", "dotlessi"));
    }

    #[test]
    fn type1_width_from_charstring() {
        // 50 600 hsbw, encrypted with the charstring key.
        let plain = [50u8 + 139, 248, 236, 13];
        let mut r: u16 = 4330;
        let enc: Vec<u8> = plain
            .iter()
            .map(|p| {
                let c = p ^ (r >> 8) as u8;
                r = (c as u16).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
                c
            })
            .collect();
        assert_eq!(t1_width(&enc, 0), Some(600.0));
    }
}
