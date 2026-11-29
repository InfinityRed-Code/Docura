//! Images.
//!
//! Sample data is read from the data source once and kept as an image
//! XObject. JPEG data (a `DCTDecode` filter as data source) is not decoded:
//! the compressed file goes into the PDF as it is. Identical images are
//! written once, however often the program paints them (tiles).

use std::collections::HashMap;

use crate::gfx::{inv, mul, Cs, Paint, M};
use crate::interp::{err, unsupported, Flow, Interp, R};
use crate::obj::*;

#[derive(Clone, PartialEq)]
pub enum ImgMask {
    /// Explicit mask: another image record (a stencil).
    Stencil(usize),
    /// Colour key: ranges of sample values that are not painted.
    ColorKey(Vec<i64>),
}

#[derive(Clone, PartialEq)]
pub struct ImageRec {
    pub width: usize,
    pub height: usize,
    pub bpc: u8,
    /// `None`: a stencil mask.
    pub cs: Option<Cs>,
    pub decode: Option<Vec<f64>>,
    pub data: Vec<u8>,
    /// `data` is a JPEG file.
    pub dct: bool,
    pub interpolate: bool,
    pub mask: Option<ImgMask>,
}

#[derive(Default)]
pub struct Images {
    pub recs: Vec<ImageRec>,
    by_hash: HashMap<u64, Vec<usize>>,
}

impl Images {
    fn add(&mut self, rec: ImageRec) -> usize {
        let mut h = 0xcbf29ce484222325u64;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x100000001b3);
        };
        mix(rec.width as u64);
        mix(rec.height as u64);
        mix(rec.data.len() as u64);
        // Whole data for small images, samples of it for large ones; equal
        // hashes are compared in full.
        let step = (rec.data.len() / 4096).max(1);
        for b in rec.data.iter().step_by(step) {
            mix(*b as u64);
        }
        let bucket = self.by_hash.entry(h).or_default();
        if let Some(&id) = bucket.iter().find(|id| self.recs[**id] == rec) {
            return id;
        }
        let id = self.recs.len();
        bucket.push(id);
        self.recs.push(rec);
        id
    }
}

/// Width, height and number of components of a JPEG file.
fn jpeg_info(d: &[u8]) -> Option<(usize, usize, usize)> {
    let mut k = 2;
    while k + 4 <= d.len() {
        if d[k] != 0xFF {
            return None;
        }
        let m = d[k + 1];
        if m == 0xFF {
            k += 1;
            continue;
        }
        if m == 0xD8 || m == 0x01 || (0xD0..=0xD7).contains(&m) {
            k += 2;
            continue;
        }
        let len = (d[k + 2] as usize) << 8 | d[k + 3] as usize;
        if matches!(m, 0xC0..=0xCF) && !matches!(m, 0xC4 | 0xC8 | 0xCC) {
            let s = d.get(k + 4..k + 10)?;
            return Some(((s[3] as usize) << 8 | s[4] as usize, (s[1] as usize) << 8 | s[2] as usize, s[5] as usize));
        }
        if m == 0xDA {
            return None;
        }
        k += 2 + len;
    }
    None
}

struct Params {
    width: usize,
    height: usize,
    bpc: u8,
    matrix: M,
    decode: Option<Vec<f64>>,
    source: Obj,
    interpolate: bool,
}

fn dims(w: f64, h: f64) -> R<(usize, usize)> {
    if !(w >= 1.0 && h >= 1.0 && w <= 1_000_000.0 && h <= 1_000_000.0 && w.fract() == 0.0 && h.fract() == 0.0) {
        return err("rangecheck", format!("image size {w} x {h}"));
    }
    Ok((w as usize, h as usize))
}

fn matrix_of(o: Option<Obj>) -> R<M> {
    match o {
        Some(Obj { v: Val::Arr(a), .. }) => match a.nums() {
            Some(v) if v.len() == 6 => Ok([v[0], v[1], v[2], v[3], v[4], v[5]]),
            _ => err("rangecheck", "ImageMatrix"),
        },
        _ => err("typecheck", "ImageMatrix"),
    }
}

fn dict_params(i: &mut Interp, d: &Dict, mask: bool) -> R<Params> {
    let num = |i: &mut Interp, k: &str| -> R<f64> { i.dget_num(d, k).ok_or_else(|| Flow::Err("undefined", format!("image dictionary without {k}"))) };
    let (width, height) = dims(num(i, "Width")?, num(i, "Height")?)?;
    let bpc = num(i, "BitsPerComponent")? as i64;
    if !(mask && bpc == 1 || !mask && matches!(bpc, 1 | 2 | 4 | 8 | 12 | 16)) {
        return err("rangecheck", format!("BitsPerComponent {bpc}"));
    }
    if bpc == 12 {
        return unsupported("images with 12 bits per component");
    }
    let matrix = matrix_of(i.dget(d, "ImageMatrix"))?;
    let decode = match i.dget(d, "Decode") {
        Some(Obj { v: Val::Arr(a), .. }) => a.nums(),
        _ => None,
    };
    if matches!(i.dget(d, "MultipleDataSources"), Some(Obj { v: Val::Bool(true), .. })) {
        return unsupported("images with one data source per colour component");
    }
    let Some(source) = i.dget(d, "DataSource") else { return err("undefined", "image dictionary without DataSource") };
    let interpolate = matches!(i.dget(d, "Interpolate"), Some(Obj { v: Val::Bool(true), .. }));
    Ok(Params { width, height, bpc: bpc as u8, matrix, decode, source, interpolate })
}

/// Read the samples of an image. Returns the data and whether it is a JPEG
/// file.
fn read_source(i: &mut Interp, src: &Obj, need: usize) -> R<(Vec<u8>, bool)> {
    i.charge(need.min(1 << 20))?;
    match &src.v {
        Val::File(f) => {
            if f.borrow().is_dct() {
                let mut all = Vec::new();
                loop {
                    let part = i.read_bytes(f, 1 << 20)?;
                    if part.is_empty() {
                        break;
                    }
                    all.extend_from_slice(&part);
                }
                return Ok((all, true));
            }
            Ok((i.read_bytes(f, need)?, false))
        }
        Val::Arr(_) if src.x => {
            let mut all = Vec::with_capacity(need.min(1 << 24));
            while all.len() < need {
                i.call(src)?;
                let s = i.pop_str()?;
                if s.len == 0 {
                    break;
                }
                i.charge(s.len)?;
                s.with(|b| all.extend_from_slice(b));
            }
            all.truncate(need);
            Ok((all, false))
        }
        Val::Str(s) => {
            if s.len == 0 {
                return Ok((Vec::new(), false));
            }
            i.charge(need)?;
            let b = s.to_vec();
            let mut all = Vec::with_capacity(need);
            while all.len() < need {
                let take = (need - all.len()).min(b.len());
                all.extend_from_slice(&b[..take]);
            }
            Ok((all, false))
        }
        _ => err("typecheck", "image data source"),
    }
}

fn row_bytes(width: usize, comps: usize, bpc: u8) -> usize {
    (width * comps * bpc as usize).div_ceil(8)
}

/// Read one image. `cs`: its colour space, `None` for a stencil mask.
fn load(i: &mut Interp, p: &Params, cs: Option<Cs>, mask: Option<ImgMask>) -> R<usize> {
    let comps = cs.as_ref().map_or(1, Cs::comps);
    if comps == 0 {
        return err("undefined", "image in a Pattern colour space");
    }
    let need = row_bytes(p.width, comps, p.bpc).checked_mul(p.height).filter(|n| *n <= 1 << 34).ok_or(Flow::Err("limitcheck", "image too large".into()))?;
    let (mut data, dct) = read_source(i, &p.source, need)?;
    let mut rec = ImageRec { width: p.width, height: p.height, bpc: p.bpc, cs, decode: p.decode.clone(), data: Vec::new(), dct, interpolate: p.interpolate, mask };
    if dct {
        let Some((w, h, n)) = jpeg_info(&data) else { return err("ioerror", "DCTDecode: no frame header") };
        if rec.cs.is_none() {
            return unsupported("JPEG data as stencil mask");
        }
        // The file decides; a dictionary that disagrees would make the PDF
        // image unreadable.
        rec.width = w;
        rec.height = h;
        rec.bpc = 8;
        let file_cs = match n {
            1 => Cs::Gray,
            3 => Cs::Rgb,
            4 => Cs::Cmyk,
            _ => return unsupported(format!("JPEG with {n} components")),
        };
        if rec.cs.as_ref().map(Cs::comps) != Some(n) {
            rec.cs = Some(file_cs);
            rec.decode = None;
        }
    } else {
        if data.len() < need {
            // Short data: the missing rows stay empty (white / unpainted
            // for the default decoding), as other interpreters do.
            i.charge(need - data.len())?;
            let fill = if rec.cs.is_some() { 0xFF } else { 0x00 };
            data.resize(need, fill);
        }
    }
    // Default decode arrays are left out.
    if let Some(d) = &rec.decode {
        let default: Vec<f64> = match &rec.cs {
            Some(Cs::Indexed { .. }) => vec![0.0, ((1u32 << rec.bpc) - 1) as f64],
            _ => (0..comps).flat_map(|_| [0.0, 1.0]).collect(),
        };
        if *d == default || d.len() != default.len() {
            rec.decode = None;
        }
    }
    rec.data = data;
    if i.g.images.recs.len() >= i.limits.max_resources {
        return Err(Flow::Fatal(crate::PsError::Limit("too many images".into())));
    }
    Ok(i.g.images.add(rec))
}

/// Unit square of the PDF image → device space.
fn placement(i: &Interp, p: &Params, id: usize) -> R<M> {
    let Some(back) = inv(&p.matrix) else { return err("undefinedresult", "ImageMatrix not invertible") };
    let rec = &i.g.images.recs[id];
    // PDF: sample row 0 is at the top of the unit square. The size is the
    // one of the dictionary: that is what the matrix refers to.
    let _ = rec;
    let unit = [p.width as f64, 0.0, 0.0, -(p.height as f64), 0.0, p.height as f64];
    Ok(mul(&mul(&unit, &back), &i.g.gs.ctm))
}

fn image_dict(i: &mut Interp, d: &Dict) -> R {
    let cs = i.g.gs.cs.clone();
    if cs == Cs::Pattern {
        return err("undefined", "image in a Pattern colour space");
    }
    match i.dget_num(d, "ImageType").unwrap_or(1.0) as i32 {
        1 => {
            let p = dict_params(i, d, false)?;
            let id = load(i, &p, Some(cs), None)?;
            let m = placement(i, &p, id)?;
            i.g.paint_xobject(id, &m, None);
        }
        3 => {
            let (Some(Obj { v: Val::Dict(dd), .. }), Some(Obj { v: Val::Dict(md), .. })) = (i.dget(d, "DataDict"), i.dget(d, "MaskDict")) else { return err("typecheck", "ImageType 3 needs DataDict and MaskDict") };
            if i.dget_num(d, "InterleaveType").unwrap_or(0.0) as i32 != 3 {
                return unsupported("masked images with mask and samples in one data source (InterleaveType 1 or 2)");
            }
            let mp = dict_params(i, &md, true)?;
            let mask = load(i, &mp, None, None)?;
            let p = dict_params(i, &dd, false)?;
            let id = load(i, &p, Some(cs), Some(ImgMask::Stencil(mask)))?;
            let m = placement(i, &p, id)?;
            i.g.paint_xobject(id, &m, None);
        }
        4 => {
            let p = dict_params(i, d, false)?;
            let comps = cs.comps();
            let key = match i.dget(d, "MaskColor") {
                Some(Obj { v: Val::Arr(a), .. }) => a.nums().unwrap_or_default(),
                _ => return err("typecheck", "MaskColor"),
            };
            let key: Vec<i64> = if key.len() == comps {
                key.iter().flat_map(|v| [*v as i64, *v as i64]).collect()
            } else if key.len() == comps * 2 {
                key.iter().map(|v| *v as i64).collect()
            } else {
                return err("rangecheck", "MaskColor");
            };
            let id = load(i, &p, Some(cs), Some(ImgMask::ColorKey(key)))?;
            let m = placement(i, &p, id)?;
            i.g.paint_xobject(id, &m, None);
        }
        t => return unsupported(format!("image type {t}")),
    }
    Ok(())
}

fn mask_paint(i: &mut Interp, p: &Params) -> R {
    let paint: Paint = i.g.gs.paint()?;
    let id = load(i, p, None, None)?;
    let m = placement(i, p, id)?;
    i.g.paint_xobject(id, &m, Some(paint));
    Ok(())
}

pub fn register(it: &mut Interp) {
    it.reg("image", |i| {
        if let Val::Dict(_) = i.peek(0)?.v {
            let d = i.pop_dict()?;
            return image_dict(i, &d);
        }
        // width height bits matrix datasrc
        let source = i.pop()?;
        let matrix = matrix_of(Some(i.pop()?))?;
        let bpc = i.pop_int()?;
        let v = i.pop_nums(2)?;
        let (width, height) = dims(v[0], v[1])?;
        if !matches!(bpc, 1 | 2 | 4 | 8) {
            return err("rangecheck", format!("bits per sample {bpc}"));
        }
        let p = Params { width, height, bpc: bpc as u8, matrix, decode: None, source, interpolate: false };
        let id = load(i, &p, Some(Cs::Gray), None)?;
        let m = placement(i, &p, id)?;
        i.g.paint_xobject(id, &m, None);
        Ok(())
    });
    it.reg("imagemask", |i| {
        if let Val::Dict(_) = i.peek(0)?.v {
            let d = i.pop_dict()?;
            let p = dict_params(i, &d, true)?;
            return mask_paint(i, &p);
        }
        // width height polarity matrix datasrc
        let source = i.pop()?;
        let matrix = matrix_of(Some(i.pop()?))?;
        let polarity = i.pop_bool()?;
        let v = i.pop_nums(2)?;
        let (width, height) = dims(v[0], v[1])?;
        let decode = if polarity { Some(vec![1.0, 0.0]) } else { None };
        let p = Params { width, height, bpc: 1, matrix, decode, source, interpolate: false };
        mask_paint(i, &p)
    });
    it.reg("colorimage", |i| {
        // width height bits matrix datasrc… multi ncomp
        let ncomp = i.pop_int()?;
        let multi = i.pop_bool()?;
        if multi && ncomp != 1 {
            return unsupported("colorimage with one data source per colour component");
        }
        let cs = match ncomp {
            1 => Cs::Gray,
            3 => Cs::Rgb,
            4 => Cs::Cmyk,
            _ => return err("rangecheck", "colorimage components"),
        };
        let source = i.pop()?;
        let matrix = matrix_of(Some(i.pop()?))?;
        let bpc = i.pop_int()?;
        let v = i.pop_nums(2)?;
        let (width, height) = dims(v[0], v[1])?;
        if !matches!(bpc, 1 | 2 | 4 | 8) {
            return err("rangecheck", format!("bits per sample {bpc}"));
        }
        let p = Params { width, height, bpc: bpc as u8, matrix, decode: None, source, interpolate: false };
        let id = load(i, &p, Some(cs), None)?;
        let m = placement(i, &p, id)?;
        i.g.paint_xobject(id, &m, None);
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_jpeg_frame_header() {
        // SOI, APP0 (empty), SOF0 8 bit 3x2, 3 components.
        let j = [0xFF, 0xD8, 0xFF, 0xE0, 0, 2, 0xFF, 0xC0, 0, 17, 8, 0, 2, 0, 3, 3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0];
        assert_eq!(jpeg_info(&j), Some((3, 2, 3)));
        assert_eq!(jpeg_info(&[0xFF, 0xD8, 0x00]), None);
    }
}
