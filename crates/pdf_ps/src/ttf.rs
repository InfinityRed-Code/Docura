//! TrueType files: building one from the parts a job carries, and finding
//! the installed original of such a font.

use std::collections::{BTreeMap, HashMap};

use crate::fontsrc::FontFile;

fn be16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn checksum(b: &[u8]) -> u32 {
    let mut sum = 0u32;
    for c in b.chunks(4) {
        let mut w = [0u8; 4];
        w[..c.len()].copy_from_slice(c);
        sum = sum.wrapping_add(u32::from_be_bytes(w));
    }
    sum
}

/// A TrueType file from tables. `glyphs`: outline data by glyph index; when
/// given, `glyf` and `loca` are built from it (glyphs without data are
/// empty), otherwise the tables must contain them.
pub fn build(tables: &BTreeMap<[u8; 4], Vec<u8>>, glyphs: Option<&HashMap<u32, Vec<u8>>>, num_glyphs: usize) -> Vec<u8> {
    // What a PDF viewer needs of an embedded TrueType font, nothing else
    // (drivers also send kerning, layout and vertical metrics tables, which
    // for a CJK font are megabytes).
    let keep = |k: &[u8; 4]| matches!(&k[..], b"head" | b"hhea" | b"maxp" | b"hmtx" | b"cvt " | b"fpgm" | b"prep" | b"glyf" | b"loca" | b"cmap");
    let mut t: BTreeMap<[u8; 4], Vec<u8>> = tables.iter().filter(|(k, _)| keep(k)).map(|(k, v)| (*k, v.clone())).collect();
    // With the glyphs given, the font ends after the last one of them: the
    // tables that have an entry per glyph need not cover the thousands of
    // glyphs of the original that the job does not use.
    let num_glyphs = match glyphs {
        Some(g) => g.keys().map(|k| *k as usize + 1).max().unwrap_or(1).min(num_glyphs.max(1)),
        None => num_glyphs,
    };
    if glyphs.is_some() {
        if let Some(maxp) = t.get_mut(b"maxp") {
            if maxp.len() >= 6 {
                maxp[4..6].copy_from_slice(&(num_glyphs as u16).to_be_bytes());
            }
        }
        let n_h = t.get(b"hhea").and_then(|h| be16(h, 34)).unwrap_or(0) as usize;
        if n_h > num_glyphs {
            if let Some(hhea) = t.get_mut(b"hhea") {
                hhea[34..36].copy_from_slice(&(num_glyphs as u16).to_be_bytes());
            }
            if let Some(hmtx) = t.get_mut(b"hmtx") {
                hmtx.truncate(num_glyphs * 4);
            }
        } else if let Some(hmtx) = t.get_mut(b"hmtx") {
            hmtx.truncate(n_h * 4 + (num_glyphs - n_h) * 2);
        }
    }
    if let Some(g) = glyphs {
        let mut glyf = Vec::new();
        let mut loca = Vec::with_capacity((num_glyphs + 1) * 4);
        for gid in 0..num_glyphs as u32 {
            loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
            if let Some(d) = g.get(&gid) {
                glyf.extend_from_slice(d);
                while glyf.len() % 4 != 0 {
                    glyf.push(0);
                }
            }
        }
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        t.insert(*b"glyf", glyf);
        t.insert(*b"loca", loca);
        if let Some(head) = t.get_mut(b"head") {
            if head.len() >= 54 {
                // indexToLocFormat: long offsets.
                head[50] = 0;
                head[51] = 1;
            }
        }
    }
    // hmtx must cover every glyph. The metrics of glyphs the file does not
    // contain are of no use: zeroed, they cost next to nothing once
    // compressed (a CJK font has tens of thousands). The last full entry
    // stays, later glyphs take their advance from it.
    let n_h = t.get(b"hhea").and_then(|h| be16(h, 34)).unwrap_or(0) as usize;
    if let Some(hmtx) = t.get_mut(b"hmtx") {
        let want = n_h * 4 + num_glyphs.saturating_sub(n_h) * 2;
        if hmtx.len() < want {
            hmtx.resize(want, 0);
        }
        if let Some(g) = glyphs {
            for gid in 0..num_glyphs {
                if g.contains_key(&(gid as u32)) || gid + 1 == n_h {
                    continue;
                }
                let (at, len) = if gid < n_h { (gid * 4, 4) } else { (n_h * 4 + (gid - n_h) * 2, 2) };
                hmtx[at..at + len].fill(0);
            }
        }
    }
    if let Some(head) = t.get_mut(b"head") {
        if head.len() >= 12 {
            head[8..12].fill(0);
        }
    }
    let n = t.len() as u16;
    let pow = if n == 0 { 0 } else { 15 - n.leading_zeros() as u16 };
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 1, 0, 0]);
    out.extend_from_slice(&n.to_be_bytes());
    out.extend_from_slice(&((1u16 << pow) * 16).to_be_bytes());
    out.extend_from_slice(&pow.to_be_bytes());
    out.extend_from_slice(&(n * 16 - (1u16 << pow) * 16).to_be_bytes());
    let mut at = 12 + 16 * t.len();
    let mut head_at = None;
    for (tag, data) in &t {
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum(data).to_be_bytes());
        out.extend_from_slice(&(at as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        if tag == b"head" {
            head_at = Some(at);
        }
        at += data.len().div_ceil(4) * 4;
    }
    for data in t.values() {
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    if let Some(h) = head_at {
        let adj = 0xB1B0AFBAu32.wrapping_sub(checksum(&out));
        out[h + 8..h + 12].copy_from_slice(&adj.to_be_bytes());
    }
    out
}

/// The tables of one face of a font file.
struct Sfnt<'a> {
    data: &'a [u8],
    tables: HashMap<[u8; 4], (usize, usize)>,
}

impl<'a> Sfnt<'a> {
    fn parse(data: &'a [u8], index: u32) -> Option<Sfnt<'a>> {
        let base = if data.get(..4)? == b"ttcf" { be32(data, 12 + 4 * index as usize)? as usize } else { 0 };
        let n = be16(data, base + 4)? as usize;
        let mut tables = HashMap::new();
        for k in 0..n {
            let e = data.get(base + 12 + 16 * k..base + 28 + 16 * k)?;
            let (off, len) = (be32(e, 8)? as usize, be32(e, 12)? as usize);
            if off.checked_add(len)? <= data.len() {
                tables.insert([e[0], e[1], e[2], e[3]], (off, len));
            }
        }
        Some(Sfnt { data, tables })
    }
    fn table(&self, tag: &[u8; 4]) -> Option<&'a [u8]> {
        let (off, len) = *self.tables.get(tag)?;
        Some(&self.data[off..off + len])
    }
    fn glyph(&self, gid: u32) -> Option<&'a [u8]> {
        let head = self.table(b"head")?;
        let loca = self.table(b"loca")?;
        let glyf = self.table(b"glyf")?;
        let g = gid as usize;
        let (a, b) = if be16(head, 50)? == 0 { (be16(loca, g * 2)? as usize * 2, be16(loca, g * 2 + 2)? as usize * 2) } else { (be32(loca, g * 4)? as usize, be32(loca, g * 4 + 4)? as usize) };
        glyf.get(a..b)
    }
}

/// Same outline, whatever padding follows it.
fn same_glyph(a: &[u8], b: &[u8]) -> bool {
    let n = a.len().min(b.len());
    a[..n] == b[..n] && a.len().abs_diff(b.len()) < 4 && a[n..].iter().chain(&b[n..]).all(|c| *c == 0)
}

/// Is `file` the font these glyphs were taken from? Every glyph the job
/// carries must be the glyph with the same index in the file.
pub fn is_original(file: &FontFile, upem: f64, num_glyphs: usize, glyphs: &HashMap<u32, Vec<u8>>) -> bool {
    let Some(s) = Sfnt::parse(&file.data, file.index) else { return false };
    let (Some(head), Some(maxp)) = (s.table(b"head"), s.table(b"maxp")) else { return false };
    if be16(head, 18).map(f64::from) != Some(upem) || be16(maxp, 4).map(usize::from) != Some(num_glyphs) {
        return false;
    }
    let mut compared = 0;
    for (gid, data) in glyphs {
        match s.glyph(*gid) {
            Some(orig) if same_glyph(orig, data) => {
                if !data.is_empty() {
                    compared += 1;
                }
            }
            _ => return false,
        }
    }
    compared > 0
}

/// Glyph index → text, from the `cmap` of a font file.
pub fn unicode_by_glyph(file: &FontFile) -> HashMap<u32, char> {
    let mut map: HashMap<u32, char> = HashMap::new();
    let Ok(face) = ttf_parser::Face::parse(&file.data, file.index) else { return map };
    let Some(cmap) = face.tables().cmap else { return map };
    // Rank of a code point as the text of a glyph several characters map
    // to: ordinary characters before compatibility forms and private use.
    let rank = |c: char| -> u32 {
        let u = c as u32;
        let class = match u {
            0xA0 | 0xAD => 2,
            0xE000..=0xF8FF | 0xF0000..=0x10FFFF => 3,
            0xF900..=0xFFEF | 0x2000..=0x200F => 1,
            _ => 0,
        };
        class << 24 | u
    };
    for sub in cmap.subtables {
        if !sub.is_unicode() {
            continue;
        }
        sub.codepoints(|cp| {
            let Some(c) = char::from_u32(cp) else { return };
            if cp < 0x20 {
                return;
            }
            if let Some(g) = sub.glyph_index(cp) {
                let g = g.0 as u32;
                if g == 0 {
                    return;
                }
                match map.get(&g) {
                    Some(old) if rank(*old) <= rank(c) => {}
                    _ => {
                        map.insert(g, c);
                    }
                }
            }
        });
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables() -> BTreeMap<[u8; 4], Vec<u8>> {
        let mut head = vec![0u8; 54];
        head[12..16].copy_from_slice(&[0x5F, 0x0F, 0x3C, 0xF5]);
        head[18..20].copy_from_slice(&1000u16.to_be_bytes());
        let mut hhea = vec![0u8; 36];
        hhea[34..36].copy_from_slice(&1u16.to_be_bytes());
        let mut maxp = vec![0u8; 32];
        maxp[4..6].copy_from_slice(&3u16.to_be_bytes());
        BTreeMap::from([(*b"head", head), (*b"hhea", hhea), (*b"maxp", maxp), (*b"hmtx", vec![1, 244, 0, 0])])
    }

    #[test]
    fn built_file_has_glyphs_at_their_index_and_a_valid_checksum() {
        let glyphs = HashMap::from([(2u32, vec![0, 1, 2, 3, 4])]);
        let file = build(&tables(), Some(&glyphs), 3);
        assert_eq!(checksum(&file), 0xB1B0AFBA);
        let s = Sfnt::parse(&file, 0).unwrap();
        assert_eq!(s.glyph(0), Some(&[][..]));
        assert_eq!(s.glyph(2).map(|g| &g[..5]), Some(&[0u8, 1, 2, 3, 4][..]));
        // hmtx was extended to all glyphs.
        assert_eq!(s.table(b"hmtx").unwrap().len(), 4 + 2 * 2);
        // A font of 3000 glyphs of which the job uses up to number 2: the
        // built file ends there.
        let mut big = tables();
        big.get_mut(b"maxp").unwrap()[4..6].copy_from_slice(&3000u16.to_be_bytes());
        big.get_mut(b"hhea").unwrap()[34..36].copy_from_slice(&2990u16.to_be_bytes());
        big.insert(*b"hmtx", vec![7; 2990 * 4 + 10 * 2]);
        let small = build(&big, Some(&glyphs), 3000);
        let s = Sfnt::parse(&small, 0).unwrap();
        assert_eq!(be16(s.table(b"maxp").unwrap(), 4), Some(3));
        assert_eq!(be16(s.table(b"hhea").unwrap(), 34), Some(3));
        assert_eq!(s.table(b"hmtx").unwrap().len(), 3 * 4);
        assert_eq!(s.table(b"loca").unwrap().len(), 4 * 4);
        assert_eq!(s.glyph(2).map(|g| &g[..5]), Some(&[0u8, 1, 2, 3, 4][..]));
        assert_eq!(checksum(&small), 0xB1B0AFBA);
        let ff = FontFile { data: std::sync::Arc::new(file), index: 0 };
        assert!(is_original(&ff, 1000.0, 3, &glyphs));
        assert!(!is_original(&ff, 1000.0, 3, &HashMap::from([(2u32, vec![9, 9, 9])])));
        assert!(!is_original(&ff, 2048.0, 3, &glyphs));
    }
}
