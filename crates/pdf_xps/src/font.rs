//! Fonts of the package: obfuscated TrueType files (`.odttf`) are restored,
//! and the glyphs a document uses become a TrueType subset for the PDF.

use std::collections::{BTreeMap, HashMap};

fn be16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// The 16 bytes of a GUID written as `XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX`
/// in the byte order XPS uses for the obfuscation key.
fn guid_key(name: &str) -> Option<[u8; 16]> {
    let stem = name.rsplit('/').next()?;
    let stem = stem.split('.').next()?;
    let s: Vec<u8> = stem.bytes().collect();
    if s.len() != 36 {
        return None;
    }
    // The byte pairs in the order they are written (checked against real
    // spool files: the first table record decodes to "GDEF").
    const AT: [usize; 16] = [0, 2, 4, 6, 9, 11, 14, 16, 19, 21, 24, 26, 28, 30, 32, 34];
    let mut k = [0u8; 16];
    for (i, at) in AT.iter().enumerate() {
        let pair = std::str::from_utf8(&s[*at..*at + 2]).ok()?;
        k[i] = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(k)
}

/// Restore an obfuscated font: the first 32 bytes are XORed with the GUID
/// of its part name. Fonts that are not obfuscated come back unchanged.
pub fn deobfuscate(part: &str, data: &[u8]) -> Vec<u8> {
    let mut out = data.to_vec();
    if part.ends_with(".odttf") {
        if let Some(k) = guid_key(part) {
            for (i, b) in out.iter_mut().take(32).enumerate() {
                *b ^= k[15 - i % 16];
            }
        }
    }
    out
}

/// The bytes of a font file with the fields that differ between copies of
/// the same font removed: the checksum adjustment and the dates in `head`
/// (the spooler writes them anew for every page).
pub fn identity(data: &[u8]) -> Vec<u8> {
    let mut d = data.to_vec();
    let n = be16(data, 4).unwrap_or(0) as usize;
    for i in 0..n {
        let rec = 12 + 16 * i;
        if data.get(rec..rec + 4) == Some(b"head") {
            if let Some(o) = be32(data, rec + 8) {
                let o = o as usize;
                for r in [o + 8..o + 12, o + 20..o + 36] {
                    if let Some(s) = d.get_mut(r) {
                        s.fill(0);
                    }
                }
            }
            // The checksum of the head record itself.
            if let Some(s) = d.get_mut(rec + 4..rec + 8) {
                s.fill(0);
            }
        }
    }
    d
}

pub struct Font {
    pub tables: BTreeMap<[u8; 4], Vec<u8>>,
    pub upem: f64,
    pub num_glyphs: usize,
    /// Advance widths in font units, by glyph index.
    advances: Vec<u16>,
    /// Glyph index by character, from the `cmap`.
    pub cmap: HashMap<char, u16>,
    pub ascent: f64,
    pub descent: f64,
    pub bbox: [f64; 4],
    pub name: String,
    /// CFF outlines (OpenType `OTTO`): embedded whole, not as a subset.
    pub cff: bool,
    /// The whole file of the face, for CFF fonts.
    pub file: Vec<u8>,
}

/// Offset of face `index` in a file (TrueType collections).
fn face_offset(data: &[u8], index: u32) -> Option<usize> {
    if data.get(0..4)? == b"ttcf" {
        let n = be32(data, 8)?;
        if index >= n {
            return None;
        }
        Some(be32(data, 12 + 4 * index as usize)? as usize)
    } else {
        Some(0)
    }
}

impl Font {
    /// `index`: face of a collection (the `#n` fragment of the font URI).
    pub fn parse(data: &[u8], index: u32) -> Option<Font> {
        let off = face_offset(data, index)?;
        let n = be16(data, off + 4)? as usize;
        let mut tables = BTreeMap::new();
        for i in 0..n {
            let rec = off + 12 + 16 * i;
            let tag: [u8; 4] = data.get(rec..rec + 4)?.try_into().ok()?;
            let o = be32(data, rec + 8)? as usize;
            let l = be32(data, rec + 12)? as usize;
            // A table that runs past the end of the file (seen with DSIG) is
            // left out rather than failing the font.
            if let Some(t) = o.checked_add(l).and_then(|e| data.get(o..e)) {
                tables.insert(tag, t.to_vec());
            }
        }
        let face = ttf_parser::Face::parse(data, index).ok()?;
        let upem = face.units_per_em() as f64;
        let num_glyphs = face.number_of_glyphs() as usize;
        let advances = (0..num_glyphs)
            .map(|g| {
                face.glyph_hor_advance(ttf_parser::GlyphId(g as u16))
                    .unwrap_or(0)
            })
            .collect();
        let mut cmap = HashMap::new();
        if let Some(t) = face.tables().cmap {
            for sub in t.subtables {
                if !sub.is_unicode() {
                    continue;
                }
                sub.codepoints(|cp| {
                    if let (Some(c), Some(g)) = (char::from_u32(cp), sub.glyph_index(cp)) {
                        cmap.entry(c).or_insert(g.0);
                    }
                });
            }
        }
        let bb = face.global_bounding_box();
        let k = 1000.0 / upem;
        let name = face
            .names()
            .into_iter()
            .filter(|n| n.name_id == ttf_parser::name_id::POST_SCRIPT_NAME)
            .find_map(|n| n.to_string())
            .unwrap_or_else(|| "Font".into());
        let cff = tables.contains_key(b"CFF ") && !tables.contains_key(b"glyf");
        // What the subset needs; glyphs are addressed by index (Identity), so
        // neither cmap nor layout tables go into the PDF.
        tables.retain(|k, _| {
            matches!(
                k,
                b"head"
                    | b"hhea"
                    | b"maxp"
                    | b"hmtx"
                    | b"cvt "
                    | b"fpgm"
                    | b"prep"
                    | b"glyf"
                    | b"loca"
            )
        });
        Some(Font {
            upem,
            num_glyphs,
            advances,
            cmap,
            ascent: face.ascender() as f64 * k,
            descent: face.descender() as f64 * k,
            bbox: [
                bb.x_min as f64 * k,
                bb.y_min as f64 * k,
                bb.x_max as f64 * k,
                bb.y_max as f64 * k,
            ],
            name,
            cff,
            file: if cff { data.to_vec() } else { Vec::new() },
            tables,
        })
    }

    /// Advance of a glyph in em.
    pub fn advance(&self, gid: u16) -> f64 {
        self.advances.get(gid as usize).copied().unwrap_or(0) as f64 / self.upem
    }

    fn glyph_data(&self, gid: u32) -> Option<&[u8]> {
        let glyf = self.tables.get(b"glyf")?;
        let loca = self.tables.get(b"loca")?;
        let long = be16(self.tables.get(b"head")?, 50)? == 1;
        let (a, b) = if long {
            (
                be32(loca, gid as usize * 4)? as usize,
                be32(loca, gid as usize * 4 + 4)? as usize,
            )
        } else {
            (
                be16(loca, gid as usize * 2)? as usize * 2,
                be16(loca, gid as usize * 2 + 2)? as usize * 2,
            )
        };
        glyf.get(a..b.max(a))
    }

    /// Glyphs a composite glyph is made of.
    fn components(data: &[u8]) -> Vec<u32> {
        let mut out = Vec::new();
        if data.len() < 10 || (be16(data, 0).unwrap_or(0) as i16) >= 0 {
            return out;
        }
        let mut at = 10;
        while let (Some(flags), Some(g)) = (be16(data, at), be16(data, at + 2)) {
            out.push(g as u32);
            at += 4;
            at += if flags & 0x1 != 0 { 4 } else { 2 };
            if flags & 0x8 != 0 {
                at += 2;
            } else if flags & 0x40 != 0 {
                at += 4;
            } else if flags & 0x80 != 0 {
                at += 8;
            }
            if flags & 0x20 == 0 {
                break;
            }
        }
        out
    }

    /// A TrueType file with the glyphs `used` (and the glyphs composites
    /// among them refer to); glyph indices stay as they are.
    pub fn subset(&self, used: &[u16]) -> Vec<u8> {
        let mut glyphs: HashMap<u32, Vec<u8>> = HashMap::new();
        let mut todo: Vec<u32> = used.iter().map(|g| *g as u32).collect();
        todo.push(0);
        while let Some(g) = todo.pop() {
            if glyphs.contains_key(&g) || g as usize >= self.num_glyphs {
                continue;
            }
            let d = self.glyph_data(g).unwrap_or(&[]).to_vec();
            todo.extend(Self::components(&d));
            glyphs.insert(g, d);
        }
        pdf_ps::build_truetype(&self.tables, Some(&glyphs), self.num_glyphs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obfuscation_key_order() {
        let k = guid_key("/Documents/1/Resources/Fonts/B2D0F9A3-A929-4807-85B2-0289C10324B1.odttf")
            .unwrap();
        assert_eq!(
            k,
            [
                0xB2, 0xD0, 0xF9, 0xA3, 0xA9, 0x29, 0x48, 0x07, 0x85, 0xB2, 0x02, 0x89, 0xC1, 0x03,
                0x24, 0xB1
            ]
        );
        // The first bytes of a real spool file (Consolas, MXDC): the offset
        // table and the tag of the first table record, GDEF.
        let raw = [
            0xB1, 0x25, 0x03, 0xC1, 0x89, 0x1A, 0xB3, 0x85, 0x07, 0x4C, 0x29, 0x29, 0xE4, 0xBD,
            0x95, 0xF4,
        ];
        let mut data = raw.to_vec();
        data.resize(40, 0);
        let plain = deobfuscate("x/b2d0f9a3-a929-4807-85b2-0289c10324b1.odttf", &data);
        assert_eq!(
            &plain[..16],
            &[0, 1, 0, 0, 0, 0x18, 1, 0, 0, 4, 0, 0x80, b'G', b'D', b'E', b'F']
        );
        // Obfuscating twice restores the data.
        let data: Vec<u8> = (0..64).collect();
        let name = "x/B2D0F9A3-A929-4807-85B2-0289C10324B1.odttf";
        assert_eq!(deobfuscate(name, &deobfuscate(name, &data)), data);
    }
}
