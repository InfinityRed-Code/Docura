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

/// Class of a code point as the text of a glyph several characters map to:
/// 0 for ordinary characters, then compatibility forms, spaces that are
/// not the space, private use.
fn char_class(c: char) -> u32 {
    match c as u32 {
        0xA0 | 0xAD => 2,
        0xE000..=0xF8FF | 0xF0000..=0x10FFFF => 3,
        0xF900..=0xFFEF | 0x2000..=0x200F => 1,
        _ => 0,
    }
}

/// The letters of a ligature character (U+FB00 …), which search expects
/// as letters: "ﬁ" → "fi".
fn letters(c: char) -> String {
    match c {
        '\u{FB00}' => "ff".into(),
        '\u{FB01}' => "fi".into(),
        '\u{FB02}' => "fl".into(),
        '\u{FB03}' => "ffi".into(),
        '\u{FB04}' => "ffl".into(),
        '\u{FB05}' | '\u{FB06}' => "st".into(),
        _ => c.to_string(),
    }
}

/// Glyph index → character, from the `cmap` of a font file: of several
/// characters for one glyph the ordinary one.
fn cmap_chars(face: &ttf_parser::Face) -> HashMap<u32, char> {
    let mut map: HashMap<u32, char> = HashMap::new();
    let Some(cmap) = face.tables().cmap else { return map };
    let rank = |c: char| -> u32 { char_class(c) << 24 | c as u32 };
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

/// Glyphs of a coverage table with their coverage index, in that order.
fn coverage(t: &[u8], at: usize) -> Vec<u16> {
    let mut out = Vec::new();
    let Some(t) = t.get(at..) else { return out };
    match be16(t, 0) {
        Some(1) => {
            let n = be16(t, 2).unwrap_or(0) as usize;
            out.extend((0..n).map_while(|k| be16(t, 4 + 2 * k)));
        }
        Some(2) => {
            let n = be16(t, 2).unwrap_or(0) as usize;
            for k in 0..n {
                let (Some(start), Some(end), Some(index)) = (be16(t, 4 + 6 * k), be16(t, 6 + 6 * k), be16(t, 8 + 6 * k)) else { break };
                if end < start {
                    continue;
                }
                let need = index as usize + (end - start) as usize + 1;
                if out.len() < need {
                    out.resize(need, u16::MAX);
                }
                for g in start..=end {
                    out[index as usize + (g - start) as usize] = g;
                }
            }
            out.retain(|g| *g != u16::MAX);
        }
        _ => {}
    }
    out
}

/// What the substitutions of a `GSUB` table make of glyphs: input glyphs
/// (in text order) → output glyphs. Contextual lookups only say where the
/// others apply; the others are all in the list, so the list covers every
/// glyph layout can produce, whatever the feature (ligatures, contextual
/// and stylistic alternates, small capitals, figure styles …).
pub fn gsub_rules(gsub: &[u8]) -> Vec<(Vec<u16>, Vec<u16>)> {
    const MAX_RULES: usize = 500_000;
    let mut rules = Vec::new();
    let Some(list_at) = be16(gsub, 8).map(usize::from) else { return rules };
    let Some(list) = gsub.get(list_at..) else { return rules };
    let n_lookups = be16(list, 0).unwrap_or(0) as usize;
    for l in 0..n_lookups {
        let Some(lookup) = be16(list, 2 + 2 * l).and_then(|o| list.get(o as usize..)) else { continue };
        let (Some(kind), Some(n_sub)) = (be16(lookup, 0), be16(lookup, 4)) else { continue };
        for s in 0..n_sub as usize {
            let Some(mut sub) = be16(lookup, 6 + 2 * s).and_then(|o| lookup.get(o as usize..)) else { continue };
            let mut kind = kind;
            if kind == 7 {
                // Extension: the real subtable behind a 32-bit offset.
                let (Some(k), Some(off)) = (be16(sub, 2), be32(sub, 4)) else { continue };
                let Some(real) = sub.get(off as usize..) else { continue };
                kind = k;
                sub = real;
            }
            sub_rules(kind, sub, &mut rules);
            if rules.len() > MAX_RULES {
                return rules;
            }
        }
    }
    rules
}

fn sub_rules(kind: u16, t: &[u8], rules: &mut Vec<(Vec<u16>, Vec<u16>)>) {
    let (Some(format), Some(cov_at)) = (be16(t, 0), be16(t, 2)) else { return };
    let cov = coverage(t, cov_at as usize);
    // Offsets to sets of glyphs, one per coverage index.
    let sets = |count_at: usize| -> Vec<Vec<u16>> {
        let n = be16(t, count_at).unwrap_or(0) as usize;
        (0..n)
            .map(|k| {
                let Some(set) = be16(t, count_at + 2 + 2 * k).and_then(|o| t.get(o as usize..)) else { return Vec::new() };
                let m = be16(set, 0).unwrap_or(0) as usize;
                (0..m).map_while(|j| be16(set, 2 + 2 * j)).collect()
            })
            .collect()
    };
    match (kind, format) {
        (1, 1) => {
            let Some(delta) = be16(t, 4) else { return };
            for g in cov {
                rules.push((vec![g], vec![g.wrapping_add(delta)]));
            }
        }
        (1, 2) => {
            for (k, g) in cov.into_iter().enumerate() {
                if let Some(out) = be16(t, 6 + 2 * k) {
                    rules.push((vec![g], vec![out]));
                }
            }
        }
        // Multiple: one glyph becomes several (decomposition).
        (2, 1) => {
            for (g, seq) in cov.into_iter().zip(sets(4)) {
                if !seq.is_empty() {
                    rules.push((vec![g], seq));
                }
            }
        }
        // Alternate: each alternative stands for the glyph.
        (3, 1) => {
            for (g, alts) in cov.into_iter().zip(sets(4)) {
                for a in alts {
                    rules.push((vec![g], vec![a]));
                }
            }
        }
        (4, 1) => {
            let n = be16(t, 4).unwrap_or(0) as usize;
            for (k, first) in cov.into_iter().enumerate().take(n) {
                let Some(set) = be16(t, 6 + 2 * k).and_then(|o| t.get(o as usize..)) else { continue };
                let m = be16(set, 0).unwrap_or(0) as usize;
                for j in 0..m {
                    let Some(lig) = be16(set, 2 + 2 * j).and_then(|o| set.get(o as usize..)) else { continue };
                    let (Some(glyph), Some(count)) = (be16(lig, 0), be16(lig, 2)) else { continue };
                    let mut input = vec![first];
                    input.extend((1..count as usize).map_while(|c| be16(lig, 2 + 2 * c)));
                    if input.len() == count as usize {
                        rules.push((input, vec![glyph]));
                    }
                }
            }
        }
        // Reverse chaining single: a substitute per coverage index after
        // the backtrack and lookahead coverages.
        (8, 1) => {
            let back = be16(t, 4).unwrap_or(0) as usize;
            let ahead_at = 6 + 2 * back;
            let ahead = be16(t, ahead_at).unwrap_or(0) as usize;
            let count_at = ahead_at + 2 + 2 * ahead;
            for (k, g) in cov.into_iter().enumerate().take(be16(t, count_at).unwrap_or(0) as usize) {
                if let Some(out) = be16(t, count_at + 2 + 2 * k) {
                    rules.push((vec![g], vec![out]));
                }
            }
        }
        _ => {}
    }
}

/// Text for glyphs only substitutions produce, from the text of the glyphs
/// they are made of: a ligature gets the letters it joins, an alternate
/// the text of its base glyph. `strong`: glyphs whose text needs no
/// improvement.
fn derive_from_gsub(rules: &[(Vec<u16>, Vec<u16>)], text: &mut HashMap<u32, String>, strong: &mut std::collections::HashSet<u32>) {
    // Results feed other rules (a ligature of alternates …): a few rounds.
    for _ in 0..4 {
        let mut changed = false;
        for (input, output) in rules {
            // Of a decomposition only the first glyph carries the text.
            let Some(&out) = output.first() else { continue };
            let out = out as u32;
            if strong.contains(&out) {
                continue;
            }
            let mut t = String::new();
            for g in input {
                match text.get(&(*g as u32)) {
                    Some(s) => t.push_str(s),
                    None => {
                        t.clear();
                        break;
                    }
                }
            }
            if t.is_empty() || t.chars().any(|c| char_class(c) == 3) {
                continue;
            }
            text.insert(out, t);
            strong.insert(out);
            changed = true;
        }
        if !changed {
            break;
        }
    }
}

/// Glyph index → text, for every glyph of a font file that stands for
/// text:
/// - from the `cmap`;
/// - for glyphs only layout produces (ligatures such as "ti" in Calibri,
///   alternates, small capitals, old-style figures), from the `GSUB`
///   substitutions that lead to them;
/// - otherwise from the glyph name in `post` ("f_i", "one.osf").
///
/// A ligature character from the `cmap` ("ﬁ") becomes its letters.
pub fn text_by_glyph(file: &FontFile) -> HashMap<u32, String> {
    let Ok(face) = ttf_parser::Face::parse(&file.data, file.index) else { return HashMap::new() };
    let chars = cmap_chars(&face);
    let mut text: HashMap<u32, String> = chars.iter().map(|(g, c)| (*g, letters(*c))).collect();
    let mut strong: std::collections::HashSet<u32> = chars.iter().filter(|(_, c)| char_class(**c) == 0).map(|(g, _)| *g).collect();
    if let Some(gsub) = Sfnt::parse(&file.data, file.index).and_then(|s| s.table(b"GSUB")) {
        derive_from_gsub(&gsub_rules(gsub), &mut text, &mut strong);
    }
    for gid in 1..face.number_of_glyphs() {
        let g = gid as u32;
        if text.contains_key(&g) {
            continue;
        }
        let Some(t) = face.glyph_name(ttf_parser::GlyphId(gid)).and_then(crate::text::glyph_unicode) else { continue };
        if !t.is_empty() && t.chars().all(|c| !c.is_control() && char_class(c) != 3) {
            text.insert(g, t);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u16s(v: &[u16]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_be_bytes()).collect()
    }

    /// `head` (16-bit words) followed by `parts`; the word at each slot
    /// becomes the offset of the part, from the start of `head`.
    fn with_parts(mut head: Vec<u16>, slots: &[usize], parts: Vec<Vec<u8>>) -> Vec<u8> {
        let mut at = head.len() * 2;
        for (slot, p) in slots.iter().zip(&parts) {
            head[*slot] = at as u16;
            at += p.len();
        }
        let mut out = u16s(&head);
        for p in parts {
            out.extend(p);
        }
        out
    }

    fn cov1(glyphs: &[u16]) -> Vec<u8> {
        let mut v = vec![1, glyphs.len() as u16];
        v.extend(glyphs);
        u16s(&v)
    }

    /// Coverage format 2: ranges (first, last).
    fn cov2(ranges: &[(u16, u16)]) -> Vec<u8> {
        let mut v = vec![2, ranges.len() as u16];
        let mut index = 0;
        for (a, b) in ranges {
            v.extend([*a, *b, index]);
            index += b - a + 1;
        }
        u16s(&v)
    }

    /// Ligature substitution: per first glyph, (ligature, other components).
    fn ligatures(first: &[u16], sets: Vec<Vec<(u16, Vec<u16>)>>) -> Vec<u8> {
        let n = sets.len();
        let mut head = vec![1, 0, n as u16];
        head.extend(vec![0; n]);
        let (mut slots, mut parts) = (vec![1], vec![cov1(first)]);
        for (k, set) in sets.into_iter().enumerate() {
            let ligs: Vec<Vec<u8>> = set
                .into_iter()
                .map(|(g, comps)| {
                    let mut v = vec![g, comps.len() as u16 + 1];
                    v.extend(comps);
                    u16s(&v)
                })
                .collect();
            let m = ligs.len();
            let mut sh = vec![m as u16];
            sh.extend(vec![0; m]);
            parts.push(with_parts(sh, &(1..=m).collect::<Vec<_>>(), ligs));
            slots.push(3 + k);
        }
        with_parts(head, &slots, parts)
    }

    fn lookup(kind: u16, subtables: Vec<Vec<u8>>) -> Vec<u8> {
        let n = subtables.len();
        let mut head = vec![kind, 0, n as u16];
        head.extend(vec![0; n]);
        with_parts(head, &(3..3 + n).collect::<Vec<_>>(), subtables)
    }

    fn gsub(lookups: Vec<Vec<u8>>) -> Vec<u8> {
        let n = lookups.len();
        let mut head = vec![n as u16];
        head.extend(vec![0; n]);
        let list = with_parts(head, &(1..=n).collect::<Vec<_>>(), lookups);
        with_parts(vec![1, 0, 0, 0, 0], &[2, 3, 4], vec![u16s(&[0]), u16s(&[0]), list])
    }

    #[test]
    fn gsub_substitutions_give_text_to_the_glyphs_they_produce() {
        // Glyphs 1–4 are A–D through the cmap; the others only layout makes.
        let table = gsub(vec![
            // A ligature of glyph 8 (made by a later lookup) and B → 12.
            lookup(4, vec![ligatures(&[8], vec![vec![(12, vec![2])]])]),
            // Ligatures: A B → 6, A B C → 7 ("ti", "ffi").
            lookup(4, vec![ligatures(&[1], vec![vec![(7, vec![2, 3]), (6, vec![2])]])]),
            // Single substitution, format 2: C → 8 (a stylistic alternate).
            lookup(1, vec![with_parts(vec![2, 0, 1, 8], &[1], vec![cov2(&[(3, 3)])])]),
            // Behind an extension: single, format 1, D → D + 5 = 9 (old-style figure).
            lookup(7, vec![{
                let mut ext = u16s(&[1, 1, 0, 8]);
                ext.extend(with_parts(vec![1, 0, 5], &[1], vec![cov1(&[4])]));
                ext
            }]),
            // Alternates of A: 10 and 11.
            lookup(3, vec![with_parts(vec![1, 0, 1, 0], &[1, 3], vec![cov1(&[1]), u16s(&[2, 10, 11])])]),
            // Decomposition of glyph 13 (no text) into A and B: gives nothing to 13.
            lookup(2, vec![with_parts(vec![1, 0, 1, 0], &[1, 3], vec![cov1(&[13]), u16s(&[2, 1, 2])])]),
        ]);
        let rules = gsub_rules(&table);
        assert!(rules.contains(&(vec![1, 2], vec![6])), "{rules:?}");
        assert!(rules.contains(&(vec![1, 2, 3], vec![7])), "{rules:?}");
        assert!(rules.contains(&(vec![3], vec![8])), "{rules:?}");
        assert!(rules.contains(&(vec![4], vec![9])), "{rules:?}");
        assert!(rules.contains(&(vec![1], vec![11])), "{rules:?}");
        assert!(rules.contains(&(vec![13], vec![1, 2])), "{rules:?}");

        let mut text: HashMap<u32, String> = [(1, "A"), (2, "B"), (3, "C"), (4, "D")].into_iter().map(|(g, t)| (g, t.to_string())).collect();
        let mut strong: std::collections::HashSet<u32> = text.keys().copied().collect();
        // Glyph 9 also has a private-use code point in the cmap: the
        // substitution is the better text.
        text.insert(9, "\u{E009}".into());
        derive_from_gsub(&rules, &mut text, &mut strong);
        let t = |g: u32| text.get(&g).map(String::as_str);
        assert_eq!(t(6), Some("AB"));
        assert_eq!(t(7), Some("ABC"));
        assert_eq!(t(8), Some("C"));
        assert_eq!(t(9), Some("D"));
        assert_eq!(t(10), Some("A"));
        assert_eq!(t(11), Some("A"));
        // Needs the second round: 8 gets its text after the rule for 12.
        assert_eq!(t(12), Some("CB"));
        // The cmap's text of A stays; 13 stays without text.
        assert_eq!(t(1), Some("A"));
        assert_eq!(t(13), None);
    }

    #[test]
    fn ligature_characters_become_letters() {
        assert_eq!(letters('\u{FB01}'), "fi");
        assert_eq!(letters('\u{FB03}'), "ffi");
        assert_eq!(letters('x'), "x");
        // Broken tables give no rules, and no panic.
        assert!(gsub_rules(&[]).is_empty());
        assert!(gsub_rules(&[0, 1, 0, 0, 0, 10, 0, 10, 0, 200]).is_empty());
        let mut bad = gsub(vec![lookup(4, vec![ligatures(&[1], vec![vec![(7, vec![2, 3])]])])]);
        bad.truncate(bad.len() - 3);
        let _ = gsub_rules(&bad);
    }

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
