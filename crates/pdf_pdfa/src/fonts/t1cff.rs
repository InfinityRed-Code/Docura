//! Type 1 font programs rewritten as CFF (`FontFile3`, `/Type1C`).
//!
//! A Type 1 program is stored encrypted (eexec, and every charstring once
//! more), and encrypted data does not compress: the fonts of a LaTeX
//! document take most of its size. CFF holds the same outlines, hints and
//! metrics in the clear, so Flate gets them down to about a quarter.
//!
//! What is carried over: every glyph under its name with its advance width
//! and outline (the same points, including the fractional ones `div`
//! makes), the stem hints (with hint replacement as hint masks), the
//! built-in encoding, font matrix, bounding box and the alignment zones
//! and stem widths of the Private dictionary. Flex is written as the two
//! curves it stands for. The font dictionary of the PDF does not change:
//! a simple font finds its glyphs by name in both formats.
//!
//! The result is read back with an independent CFF parser and every glyph
//! compared with what the Type 1 interpreter here drew; any difference, an
//! accented glyph built with `seac`, a multiple master font or anything
//! else unusual leaves the Type 1 program as it is.

use std::collections::BTreeMap;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use ttf_parser::GlyphId;

use super::{tables, type1};
use crate::util;

/// 16.16 fixed point, the number format of Type 2 charstrings.
type Fx = i64;
const ONE: Fx = 1 << 16;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Item {
    Move(Fx, Fx),
    Line(Fx, Fx),
    Curve(Fx, Fx, Fx, Fx, Fx, Fx),
    /// The stems declared from here on replace the active ones.
    Reset,
    /// A stem hint: vertical?, position, width.
    Stem(bool, Fx, Fx),
}

#[derive(Default)]
struct Glyph {
    width: Fx,
    items: Vec<Item>,
}

struct Interp<'a> {
    subrs: &'a BTreeMap<usize, Vec<u8>>,
    stack: Vec<Fx>,
    ps: Vec<Fx>,
    x: Fx,
    y: Fx,
    sbx: Fx,
    sby: Fx,
    width: Option<Fx>,
    items: Vec<Item>,
    open: bool,
    flex: Option<Vec<(Fx, Fx)>>,
    done: bool,
}

impl Interp<'_> {
    fn draw(&mut self) {
        if !self.open {
            self.items.push(Item::Move(self.x, self.y));
            self.open = true;
        }
    }

    fn moveto(&mut self, dx: Fx, dy: Fx) {
        self.x += dx;
        self.y += dy;
        if self.flex.is_none() {
            self.items.push(Item::Move(self.x, self.y));
            self.open = true;
        }
    }

    fn lineto(&mut self, dx: Fx, dy: Fx) {
        self.draw();
        self.x += dx;
        self.y += dy;
        self.items.push(Item::Line(self.x, self.y));
    }

    fn curveto(&mut self, d: [Fx; 6]) {
        self.draw();
        let (x1, y1) = (self.x + d[0], self.y + d[1]);
        let (x2, y2) = (x1 + d[2], y1 + d[3]);
        self.x = x2 + d[4];
        self.y = y2 + d[5];
        self.items.push(Item::Curve(x1, y1, x2, y2, self.x, self.y));
    }

    /// The last `n` operands, in the order they were written.
    fn args<const N: usize>(&mut self) -> Option<[Fx; N]> {
        let at = self.stack.len().checked_sub(N)?;
        let out: [Fx; N] = self.stack[at..].try_into().ok()?;
        self.stack.clear();
        Some(out)
    }

    fn run(&mut self, cs: &[u8], depth: u8) -> Option<()> {
        let mut i = 0;
        while i < cs.len() && !self.done {
            let v = cs[i];
            i += 1;
            match v {
                32..=246 => self.stack.push((v as Fx - 139) * ONE),
                247..=250 => {
                    let w = *cs.get(i)? as Fx;
                    i += 1;
                    self.stack.push(((v as Fx - 247) * 256 + w + 108) * ONE);
                }
                251..=254 => {
                    let w = *cs.get(i)? as Fx;
                    i += 1;
                    self.stack.push((-(v as Fx - 251) * 256 - w - 108) * ONE);
                }
                255 => {
                    let b = cs.get(i..i + 4)?;
                    i += 4;
                    self.stack
                        .push(i32::from_be_bytes([b[0], b[1], b[2], b[3]]) as Fx * ONE);
                }
                1 => {
                    let [y, dy] = self.args()?;
                    self.items.push(Item::Stem(false, self.sby + y, dy));
                }
                3 => {
                    let [x, dx] = self.args()?;
                    self.items.push(Item::Stem(true, self.sbx + x, dx));
                }
                4 => {
                    let [dy] = self.args()?;
                    self.moveto(0, dy);
                }
                5 => {
                    let [dx, dy] = self.args()?;
                    self.lineto(dx, dy);
                }
                6 => {
                    let [dx] = self.args()?;
                    self.lineto(dx, 0);
                }
                7 => {
                    let [dy] = self.args()?;
                    self.lineto(0, dy);
                }
                8 => {
                    let d = self.args()?;
                    self.curveto(d);
                }
                9 => {
                    self.open = false;
                    self.stack.clear();
                }
                10 => {
                    let n = usize::try_from(self.stack.pop()? / ONE).ok()?;
                    if depth >= 10 {
                        return None;
                    }
                    let sub = self.subrs.get(&n)?;
                    self.run(sub, depth + 1)?;
                }
                11 => return Some(()),
                13 => {
                    let [sbx, wx] = self.args()?;
                    (self.sbx, self.sby, self.x, self.y) = (sbx, 0, sbx, 0);
                    self.width = Some(wx);
                }
                14 => self.done = true,
                21 => {
                    let [dx, dy] = self.args()?;
                    self.moveto(dx, dy);
                }
                22 => {
                    let [dx] = self.args()?;
                    self.moveto(dx, 0);
                }
                30 => {
                    let [dy1, dx2, dy2, dx3] = self.args()?;
                    self.curveto([0, dy1, dx2, dy2, dx3, 0]);
                }
                31 => {
                    let [dx1, dx2, dy2, dy3] = self.args()?;
                    self.curveto([dx1, 0, dx2, dy2, 0, dy3]);
                }
                12 => {
                    let sub = *cs.get(i)?;
                    i += 1;
                    match sub {
                        0 => self.stack.clear(),
                        1 => {
                            let a: [Fx; 6] = self.args()?;
                            for k in 0..3 {
                                self.items.push(Item::Stem(
                                    true,
                                    self.sbx + a[2 * k],
                                    a[2 * k + 1],
                                ));
                            }
                        }
                        2 => {
                            let a: [Fx; 6] = self.args()?;
                            for k in 0..3 {
                                self.items.push(Item::Stem(
                                    false,
                                    self.sby + a[2 * k],
                                    a[2 * k + 1],
                                ));
                            }
                        }
                        7 => {
                            let [sbx, sby, wx, _wy] = self.args()?;
                            (self.sbx, self.sby, self.x, self.y) = (sbx, sby, sbx, sby);
                            self.width = Some(wx);
                        }
                        12 => {
                            let b = self.stack.pop()?;
                            let a = self.stack.pop()?;
                            if b == 0 {
                                return None;
                            }
                            self.stack.push(a * ONE / b);
                        }
                        16 => {
                            let which = self.stack.pop()? / ONE;
                            let n = usize::try_from(self.stack.pop()? / ONE).ok()?;
                            let at = self.stack.len().checked_sub(n)?;
                            let args = self.stack.split_off(at);
                            match (which, n) {
                                (0, 3) => {
                                    let p = self.flex.take()?;
                                    if p.len() != 7 {
                                        return None;
                                    }
                                    // (The first point is the reference
                                    // point, not part of the curves.)
                                    self.draw_flex(&p);
                                    self.ps.push(args[2]);
                                    self.ps.push(args[1]);
                                }
                                (1, 0) => {
                                    self.draw();
                                    self.flex = Some(Vec::new());
                                }
                                (2, 0) => {
                                    let p = (self.x, self.y);
                                    self.flex.as_mut()?.push(p);
                                }
                                (3, 1) => {
                                    self.ps.push(args[0]);
                                    self.items.push(Item::Reset);
                                }
                                // Counter control: hints only.
                                (12 | 13, _) => {}
                                _ => return None,
                            }
                        }
                        17 => {
                            let v = self.ps.pop()?;
                            self.stack.push(v);
                        }
                        33 => {
                            let [x, y] = self.args()?;
                            (self.x, self.y) = (x, y);
                        }
                        // seac and everything unknown.
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }

    fn draw_flex(&mut self, p: &[(Fx, Fx)]) {
        // The current point is the end of the flex already; the curves
        // start where the flex began.
        let end = (self.x, self.y);
        self.items
            .push(Item::Curve(p[1].0, p[1].1, p[2].0, p[2].1, p[3].0, p[3].1));
        self.items
            .push(Item::Curve(p[4].0, p[4].1, p[5].0, p[5].1, p[6].0, p[6].1));
        (self.x, self.y) = end;
    }
}

fn interpret(cs: &[u8], subrs: &BTreeMap<usize, Vec<u8>>) -> Option<Glyph> {
    let mut it = Interp {
        subrs,
        stack: Vec::new(),
        ps: Vec::new(),
        x: 0,
        y: 0,
        sbx: 0,
        sby: 0,
        width: None,
        items: Vec::new(),
        open: false,
        flex: None,
        done: false,
    };
    it.run(cs, 0)?;
    if it.flex.is_some() {
        return None;
    }
    Some(Glyph {
        width: it.width?,
        items: it.items,
    })
}

// ------------------------------------------------------------ Type 2

fn t2_num(out: &mut Vec<u8>, v: Fx) -> Option<()> {
    if v % ONE == 0 {
        let n = v / ONE;
        match n {
            -107..=107 => out.push((n + 139) as u8),
            108..=1131 => {
                let n = n - 108;
                out.extend_from_slice(&[(n / 256 + 247) as u8, (n % 256) as u8]);
            }
            -1131..=-108 => {
                let n = -n - 108;
                out.extend_from_slice(&[(n / 256 + 251) as u8, (n % 256) as u8]);
            }
            -32768..=32767 => {
                out.push(28);
                out.extend_from_slice(&(n as i16).to_be_bytes());
            }
            _ => return None,
        }
    } else {
        out.push(255);
        out.extend_from_slice(&i32::try_from(v).ok()?.to_be_bytes());
    }
    Some(())
}

/// The sorted, distinct stems of one direction.
fn stems_of(items: &[Item], vertical: bool) -> Vec<(Fx, Fx)> {
    let mut v: Vec<(Fx, Fx)> = items
        .iter()
        .filter_map(|i| match i {
            Item::Stem(d, pos, w) if *d == vertical => Some((*pos, *w)),
            _ => None,
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Type 2 charstring of a glyph. `None` when a number does not fit.
fn charstring(g: &Glyph) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    t2_num(&mut out, g.width)?;
    let (mut h, mut v) = (stems_of(&g.items, false), stems_of(&g.items, true));
    if h.len() + v.len() > 96 {
        h.clear();
        v.clear();
    }
    let masked = g.items.contains(&Item::Reset) && !(h.is_empty() && v.is_empty());
    for (stems, plain, with_mask) in [(&h, 1u8, 18u8), (&v, 3, 23)] {
        let mut edge = 0;
        for chunk in stems.chunks(20) {
            for (pos, w) in chunk {
                t2_num(&mut out, pos - edge)?;
                t2_num(&mut out, *w)?;
                edge = pos + w;
            }
            out.push(if masked { with_mask } else { plain });
        }
    }
    let hinted = !(h.is_empty() && v.is_empty());
    let mut active = vec![false; h.len() + v.len()];
    let mut emitted: Option<Vec<bool>> = None;
    let (mut x, mut y) = (0, 0);
    for item in &g.items {
        match *item {
            Item::Reset => active.iter_mut().for_each(|a| *a = false),
            Item::Stem(vertical, pos, w) => {
                if hinted {
                    let (list, base) = if vertical { (&v, h.len()) } else { (&h, 0) };
                    if let Ok(i) = list.binary_search(&(pos, w)) {
                        active[base + i] = true;
                    }
                }
            }
            Item::Move(..) | Item::Line(..) | Item::Curve(..) => {
                if masked && emitted.as_ref() != Some(&active) {
                    out.push(19);
                    for bits in active.chunks(8) {
                        let mut b = 0u8;
                        for (k, on) in bits.iter().enumerate() {
                            b |= (*on as u8) << (7 - k);
                        }
                        out.push(b);
                    }
                    emitted = Some(active.clone());
                }
                match *item {
                    Item::Move(nx, ny) => {
                        let (dx, dy) = (nx - x, ny - y);
                        if dy == 0 {
                            t2_num(&mut out, dx)?;
                            out.push(22);
                        } else if dx == 0 {
                            t2_num(&mut out, dy)?;
                            out.push(4);
                        } else {
                            t2_num(&mut out, dx)?;
                            t2_num(&mut out, dy)?;
                            out.push(21);
                        }
                        (x, y) = (nx, ny);
                    }
                    Item::Line(nx, ny) => {
                        let (dx, dy) = (nx - x, ny - y);
                        if dy == 0 {
                            t2_num(&mut out, dx)?;
                            out.push(6);
                        } else if dx == 0 {
                            t2_num(&mut out, dy)?;
                            out.push(7);
                        } else {
                            t2_num(&mut out, dx)?;
                            t2_num(&mut out, dy)?;
                            out.push(5);
                        }
                        (x, y) = (nx, ny);
                    }
                    Item::Curve(x1, y1, x2, y2, x3, y3) => {
                        let d = [x1 - x, y1 - y, x2 - x1, y2 - y1, x3 - x2, y3 - y2];
                        if d[1] == 0 && d[4] == 0 {
                            for k in [0, 2, 3, 5] {
                                t2_num(&mut out, d[k])?;
                            }
                            out.push(31);
                        } else if d[0] == 0 && d[5] == 0 {
                            for k in [1, 2, 3, 4] {
                                t2_num(&mut out, d[k])?;
                            }
                            out.push(30);
                        } else {
                            for k in d {
                                t2_num(&mut out, k)?;
                            }
                            out.push(8);
                        }
                        (x, y) = (x3, y3);
                    }
                    _ => {}
                }
            }
        }
    }
    out.push(14);
    Some(out)
}

// --------------------------------------------------------------- CFF

fn index(items: &[Vec<u8>]) -> Vec<u8> {
    let mut out = (items.len() as u16).to_be_bytes().to_vec();
    if items.is_empty() {
        return out;
    }
    let total: usize = items.iter().map(Vec::len).sum::<usize>() + 1;
    let size = match total {
        0..=0xFF => 1,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFF_FFFF => 3,
        _ => 4,
    };
    out.push(size as u8);
    let mut at = 1usize;
    let offset =
        |out: &mut Vec<u8>, v: usize| out.extend_from_slice(&(v as u32).to_be_bytes()[4 - size..]);
    offset(&mut out, at);
    for i in items {
        at += i.len();
        offset(&mut out, at);
    }
    for i in items {
        out.extend_from_slice(i);
    }
    out
}

fn dict_int(out: &mut Vec<u8>, v: i64) {
    match v {
        -107..=107 => out.push((v + 139) as u8),
        108..=1131 => {
            let n = v - 108;
            out.extend_from_slice(&[(n / 256 + 247) as u8, (n % 256) as u8]);
        }
        -1131..=-108 => {
            let n = -v - 108;
            out.extend_from_slice(&[(n / 256 + 251) as u8, (n % 256) as u8]);
        }
        -32768..=32767 => {
            out.push(28);
            out.extend_from_slice(&(v as i16).to_be_bytes());
        }
        _ => {
            out.push(29);
            out.extend_from_slice(&(v as i32).to_be_bytes());
        }
    }
}

/// An offset or size that is filled in later: always five bytes.
fn dict_offset(out: &mut Vec<u8>, v: usize) {
    out.push(29);
    out.extend_from_slice(&(v as i32).to_be_bytes());
}

fn dict_num(out: &mut Vec<u8>, v: f64) {
    if v.fract() == 0.0 && v.abs() < 2e9 {
        return dict_int(out, v as i64);
    }
    // Real number: binary coded decimal.
    let mut text = format!("{v:.8}");
    while text.ends_with('0') {
        text.pop();
    }
    let mut nibbles: Vec<u8> = Vec::new();
    for c in text
        .strip_prefix("0.")
        .map(|t| format!(".{t}"))
        .unwrap_or(text.clone())
        .replace("-0.", "-.")
        .chars()
    {
        nibbles.push(match c {
            '0'..='9' => c as u8 - b'0',
            '.' => 0xA,
            _ => 0xE,
        });
    }
    nibbles.push(0xF);
    if nibbles.len() % 2 == 1 {
        nibbles.push(0xF);
    }
    out.push(30);
    for pair in nibbles.chunks(2) {
        out.push(pair[0] << 4 | pair[1]);
    }
}

fn dict_op(out: &mut Vec<u8>, op: u16) {
    if op >= 0x0C00 {
        out.push(12);
    }
    out.push(op as u8);
}

/// Numbers of a PostScript array or procedure after `key`, or the single
/// number that follows it.
fn numbers_after(text: &[u8], key: &[u8]) -> Option<Vec<f64>> {
    let mut from = 0;
    let at = loop {
        let p = from + type1::find(&text[from..], key)?;
        match text.get(p + key.len()) {
            Some(c) if c.is_ascii_alphanumeric() => from = p + key.len(),
            _ => break p + key.len(),
        }
    };
    let rest = &text[at..text.len().min(at + 400)];
    let first = rest.iter().position(|c| !c.is_ascii_whitespace())?;
    let body = if rest[first] == b'[' || rest[first] == b'{' {
        let end = rest.iter().position(|c| *c == b']' || *c == b'}')?;
        &rest[first + 1..end]
    } else {
        let end = rest[first..]
            .iter()
            .position(|c| c.is_ascii_whitespace())
            .map(|e| first + e)
            .unwrap_or(rest.len());
        &rest[first..end]
    };
    let mut out = Vec::new();
    for t in String::from_utf8_lossy(body).split_whitespace() {
        out.push(t.parse::<f64>().ok()?);
    }
    Some(out)
}

struct Font {
    name: String,
    matrix: Option<Vec<f64>>,
    bbox: Vec<f64>,
    /// Private dictionary text (clear), up to the charstrings.
    private: Vec<u8>,
    /// Code → glyph name of the built-in encoding.
    encoding: Vec<(u8, String)>,
    glyphs: Vec<(String, Glyph)>,
}

/// One `len RD <bytes>` entry: the bytes and where they end.
fn binary_at(d: &[u8], mut p: usize, len_iv: i64) -> Option<(Vec<u8>, usize)> {
    let skip = |p: &mut usize| {
        while d.get(*p).is_some_and(|c| c.is_ascii_whitespace()) {
            *p += 1;
        }
    };
    skip(&mut p);
    let start = p;
    while d.get(p).is_some_and(|c| c.is_ascii_digit()) {
        p += 1;
    }
    let len: usize = std::str::from_utf8(&d[start..p]).ok()?.parse().ok()?;
    skip(&mut p);
    // RD or -| and exactly one space.
    while d.get(p).is_some_and(|c| !c.is_ascii_whitespace()) {
        p += 1;
    }
    p += 1;
    let bytes = d.get(p..p + len)?;
    let plain = if len_iv >= 0 {
        type1::decrypt(bytes, 4330, len_iv as usize)
    } else {
        bytes.to_vec()
    };
    Some((plain, p + len))
}

fn parse(raw: &[u8], len1: Option<usize>) -> Option<Font> {
    let (clear, private) = type1::parts(raw, len1)?;
    if type1::find(&clear, b"/WeightVector").is_some()
        || type1::find(&clear, b"/BlendDesignMap").is_some()
    {
        return None;
    }
    let info = type1::parse(raw, len1)?;
    let name_at = type1::find(&clear, b"/FontName")? + 9;
    let name: String = String::from_utf8_lossy(&clear[name_at..clear.len().min(name_at + 140)])
        .split_whitespace()
        .next()?
        .strip_prefix('/')?
        .to_string();
    let matrix = numbers_after(&clear, b"/FontMatrix")
        .filter(|m| m.len() == 6 && *m != [0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
    let bbox = numbers_after(&clear, b"/FontBBox")
        .filter(|b| b.len() == 4)
        .unwrap_or(vec![0.0; 4]);
    let len_iv = numbers_after(&private, b"/lenIV")
        .and_then(|v| v.first().copied())
        .unwrap_or(4.0) as i64;

    // Subroutines, then charstrings, in the order of the file.
    let mut subrs: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    let chars_at = match type1::find(&private, b"/Subrs") {
        Some(s) => {
            let mut p = s + 6;
            loop {
                let next_dup = type1::find(&private[p..], b"dup").map(|o| p + o);
                let next_chars = type1::find(&private[p..], b"/CharStrings").map(|o| p + o)?;
                match next_dup {
                    Some(d) if d < next_chars => {
                        let mut q = d + 3;
                        while private.get(q).is_some_and(|c| c.is_ascii_whitespace()) {
                            q += 1;
                        }
                        let start = q;
                        while private.get(q).is_some_and(|c| c.is_ascii_digit()) {
                            q += 1;
                        }
                        let n: usize =
                            std::str::from_utf8(&private[start..q]).ok()?.parse().ok()?;
                        let (bytes, end) = binary_at(&private, q, len_iv)?;
                        subrs.insert(n, bytes);
                        p = end;
                    }
                    _ => break next_chars,
                }
            }
        }
        None => type1::find(&private, b"/CharStrings")?,
    };
    let header = match type1::find(&private, b"/Subrs") {
        Some(s) => s.min(chars_at),
        None => chars_at,
    };
    let mut glyphs: Vec<(String, Glyph)> = Vec::new();
    let mut p = chars_at + 12;
    // (The dictionary starts after `begin`.)
    p += type1::find(&private[p..], b"begin")? + 5;
    loop {
        while private.get(p).is_some_and(|c| c.is_ascii_whitespace()) {
            p += 1;
        }
        if private.get(p) != Some(&b'/') {
            break;
        }
        let start = p + 1;
        while private.get(p).is_some_and(|c| !c.is_ascii_whitespace()) {
            p += 1;
        }
        let glyph_name = String::from_utf8_lossy(&private[start..p]).to_string();
        let (bytes, end) = binary_at(&private, p, len_iv)?;
        glyphs.push((glyph_name, interpret(&bytes, &subrs)?));
        // ND or |-.
        p = end;
        while private.get(p).is_some_and(|c| c.is_ascii_whitespace()) {
            p += 1;
        }
        while private.get(p).is_some_and(|c| !c.is_ascii_whitespace()) {
            p += 1;
        }
    }
    if glyphs.is_empty() {
        return None;
    }
    let mut encoding = Vec::new();
    for code in 0..256usize {
        let glyph_name = match &info.encoding {
            Some(e) => e[code].clone(),
            None => Some(tables::STANDARD_ENCODING[code].to_string()).filter(|n| !n.is_empty()),
        };
        if let Some(n) = glyph_name.filter(|n| n != ".notdef") {
            encoding.push((code as u8, n));
        }
    }
    Some(Font {
        name,
        matrix,
        bbox,
        private: private[..header].to_vec(),
        encoding,
        glyphs,
    })
}

/// A CFF font with the glyphs of `font`.
fn build(font: &Font) -> Option<Vec<u8>> {
    // Glyph order: .notdef, the encoded glyphs by code, then the rest.
    let by_name: BTreeMap<&str, &Glyph> =
        font.glyphs.iter().map(|(n, g)| (n.as_str(), g)).collect();
    let empty = Glyph::default();
    let mut order: Vec<(&str, &Glyph)> =
        vec![(".notdef", by_name.get(".notdef").copied().unwrap_or(&empty))];
    let mut codes: Vec<u8> = Vec::new();
    let mut extra: Vec<(u8, usize)> = Vec::new();
    for (code, glyph_name) in &font.encoding {
        let Some(g) = by_name.get(glyph_name.as_str()) else {
            continue;
        };
        match order.iter().position(|(n, _)| n == glyph_name) {
            Some(gid) => extra.push((*code, gid)),
            None => {
                order.push((glyph_name, g));
                codes.push(*code);
            }
        }
    }
    for (n, g) in &font.glyphs {
        if n != ".notdef" && !order.iter().any(|(o, _)| o == n) {
            order.push((n, g));
        }
    }
    if order.len() > 60_000 || codes.len() > 255 {
        return None;
    }
    // Every glyph name is a string of the font: SID 391 + glyph − 1.
    let sid = |gid: usize| (390 + gid) as u16;
    let strings: Vec<Vec<u8>> = order[1..]
        .iter()
        .map(|(n, _)| n.as_bytes().to_vec())
        .collect();
    let mut charset = vec![0u8];
    for gid in 1..order.len() {
        charset.extend_from_slice(&sid(gid).to_be_bytes());
    }
    let mut encoding = vec![if extra.is_empty() { 0u8 } else { 0x80 }, codes.len() as u8];
    encoding.extend_from_slice(&codes);
    if !extra.is_empty() {
        encoding.push(extra.len().min(255) as u8);
        for (code, gid) in extra.iter().take(255) {
            encoding.push(*code);
            encoding.extend_from_slice(&sid(*gid).to_be_bytes());
        }
    }
    let mut charstrings = Vec::with_capacity(order.len());
    for (_, g) in &order {
        charstrings.push(charstring(g)?);
    }
    let charstrings = index(&charstrings);

    let mut private = Vec::new();
    let deltas = |out: &mut Vec<u8>, key: &[u8], op: u16, single: bool| {
        let Some(values) = numbers_after(&font.private, key) else {
            return;
        };
        if values.is_empty() {
            return;
        }
        let mut last = 0.0;
        for v in values.iter().take(if single { 1 } else { 14 }) {
            dict_num(out, v - last);
            last = *v;
        }
        dict_op(out, op);
    };
    deltas(&mut private, b"/BlueValues", 6, false);
    deltas(&mut private, b"/OtherBlues", 7, false);
    deltas(&mut private, b"/FamilyBlues", 8, false);
    deltas(&mut private, b"/FamilyOtherBlues", 9, false);
    deltas(&mut private, b"/BlueScale", 0x0C09, true);
    deltas(&mut private, b"/BlueShift", 0x0C0A, true);
    deltas(&mut private, b"/BlueFuzz", 0x0C0B, true);
    deltas(&mut private, b"/StdHW", 10, true);
    deltas(&mut private, b"/StdVW", 11, true);
    deltas(&mut private, b"/StemSnapH", 0x0C0C, false);
    deltas(&mut private, b"/StemSnapV", 0x0C0D, false);
    deltas(&mut private, b"/LanguageGroup", 0x0C11, true);
    if type1::find(&font.private, b"/ForceBold true").is_some() {
        dict_int(&mut private, 1);
        dict_op(&mut private, 0x0C0E);
    }
    // Widths are written in full in every charstring.
    for op in [20, 21] {
        dict_int(&mut private, 0);
        dict_op(&mut private, op);
    }

    let top = |charset_at: usize, encoding_at: usize, chars_at: usize, private_at: usize| {
        let mut d = Vec::new();
        if let Some(m) = &font.matrix {
            for v in m {
                dict_num(&mut d, *v);
            }
            dict_op(&mut d, 0x0C07);
        }
        for v in &font.bbox {
            dict_num(&mut d, *v);
        }
        dict_op(&mut d, 5);
        dict_offset(&mut d, charset_at);
        dict_op(&mut d, 15);
        dict_offset(&mut d, encoding_at);
        dict_op(&mut d, 16);
        dict_offset(&mut d, chars_at);
        dict_op(&mut d, 17);
        dict_offset(&mut d, private.len());
        dict_offset(&mut d, private_at);
        dict_op(&mut d, 18);
        d
    };
    let mut out = vec![1, 0, 4, 4];
    out.extend_from_slice(&index(&[font.name.as_bytes().to_vec()]));
    let top_len = index(&[top(0, 0, 0, 0)]).len();
    let strings = index(&strings);
    let charset_at = out.len() + top_len + strings.len() + 2;
    let encoding_at = charset_at + charset.len();
    let chars_at = encoding_at + encoding.len();
    let private_at = chars_at + charstrings.len();
    out.extend_from_slice(&index(&[top(
        charset_at,
        encoding_at,
        chars_at,
        private_at,
    )]));
    out.extend_from_slice(&strings);
    out.extend_from_slice(&index(&[]));
    out.extend_from_slice(&charset);
    out.extend_from_slice(&encoding);
    out.extend_from_slice(&charstrings);
    out.extend_from_slice(&private);
    Some(out)
}

/// What an outline builder sees for `g`, in the vocabulary of
/// `super::shrink`'s path: 0 move, 1 line, 3 curve, 4 close.
fn expected_path(g: &Glyph) -> Vec<f32> {
    let f = |v: Fx| v as f32 / ONE as f32;
    let mut out = Vec::new();
    let mut open = false;
    for item in &g.items {
        match *item {
            Item::Move(x, y) => {
                if open {
                    out.push(4.0);
                }
                out.extend_from_slice(&[0.0, f(x), f(y)]);
                open = true;
            }
            Item::Line(x, y) => out.extend_from_slice(&[1.0, f(x), f(y)]),
            Item::Curve(a, b, c, d, x, y) => {
                out.extend_from_slice(&[3.0, f(a), f(b), f(c), f(d), f(x), f(y)])
            }
            _ => {}
        }
    }
    if open {
        out.push(4.0);
    }
    out
}

#[derive(Default)]
struct Path(Vec<f32>);

impl ttf_parser::OutlineBuilder for Path {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.extend_from_slice(&[0.0, x, y]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.extend_from_slice(&[1.0, x, y]);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.extend_from_slice(&[2.0, x1, y1, x, y]);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.extend_from_slice(&[3.0, x1, y1, x2, y2, x, y]);
    }
    fn close(&mut self) {
        self.0.push(4.0);
    }
}

/// The CFF form of a Type 1 font program (the decoded `FontFile` stream
/// with its `/Length1`), checked glyph by glyph against the Type 1
/// outlines. `None` when the program is not converted.
pub fn convert(raw: &[u8], len1: Option<usize>) -> Option<Vec<u8>> {
    let font = parse(raw, len1)?;
    let cff = build(&font)?;
    let table = ttf_parser::cff::Table::parse(&cff)?;
    if table.number_of_glyphs() as usize
        != font.glyphs.len() + font.glyphs.iter().all(|(n, _)| n != ".notdef") as usize
    {
        return None;
    }
    for (glyph_name, g) in &font.glyphs {
        let gid = (0..table.number_of_glyphs())
            .map(GlyphId)
            .find(|id| table.glyph_name(*id) == Some(glyph_name.as_str()))?;
        let mut path = Path::default();
        // (A glyph without outline, the space, is an error to the parser;
        // any real failure shows in the comparison.)
        let _ = table.outline(gid, &mut path);
        if path.0 != expected_path(g) {
            return None;
        }
        if g.width % ONE == 0
            && (0..=0xFFFF).contains(&(g.width / ONE))
            && table.glyph_width(gid) != Some((g.width / ONE) as u16)
        {
            return None;
        }
    }
    for (code, glyph_name) in &font.encoding {
        if font.glyphs.iter().any(|(n, _)| n == glyph_name)
            && table.glyph_index(*code).and_then(|g| table.glyph_name(g))
                != Some(glyph_name.as_str())
        {
            return None;
        }
    }
    Some(cff)
}

/// Rewrite the Type 1 programs of the document as CFF. Returns the
/// programs that were rewritten and the bytes that saved.
pub fn convert_all(doc: &mut Document) -> (Vec<ObjectId>, usize) {
    // Program → descriptors that name it.
    let mut files: BTreeMap<ObjectId, Vec<ObjectId>> = BTreeMap::new();
    for (&id, o) in &doc.objects {
        let Object::Dictionary(d) = o else { continue };
        if let Ok(Object::Reference(file)) = d.get(b"FontFile") {
            files.entry(*file).or_default().push(id);
        }
    }
    // Multiple master fonts keep their program.
    let mut mm: Vec<ObjectId> = Vec::new();
    for o in doc.objects.values() {
        let Object::Dictionary(d) = o else { continue };
        if matches!(d.get(b"Subtype"), Ok(Object::Name(n)) if n == b"MMType1") {
            if let Ok(Object::Reference(desc)) = d.get(b"FontDescriptor") {
                mm.push(*desc);
            }
        }
    }
    let (mut converted, mut saved) = (Vec::new(), 0);
    for (file, descriptors) in files {
        if descriptors.iter().any(|d| mm.contains(d)) {
            continue;
        }
        let Some(Object::Stream(stream)) = doc.objects.get(&file) else {
            continue;
        };
        let old_len = stream.content.len();
        let len1 = stream
            .dict
            .get(b"Length1")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .and_then(|v| usize::try_from(v).ok());
        let Some(cff) = util::stream_data(stream).and_then(|data| convert(&data, len1)) else {
            continue;
        };
        let mut dict = Dictionary::new();
        dict.set("Subtype", Object::Name(b"Type1C".to_vec()));
        let new: Stream = util::flate_stream(dict, &cff);
        if new.content.len() * 10 > old_len * 9 {
            continue;
        }
        saved += old_len - new.content.len();
        converted.push(file);
        doc.objects.insert(file, Object::Stream(new));
        for desc in descriptors {
            if let Some(d) = util::dict_mut(doc, desc) {
                d.remove(b"FontFile");
                d.set("FontFile3", Object::Reference(file));
            }
        }
    }
    (converted, saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    fn encrypt(plain: &[u8], mut r: u16) -> Vec<u8> {
        let mut out = Vec::new();
        for &p in plain {
            let c = p ^ (r >> 8) as u8;
            r = (c as u16)
                .wrapping_add(r)
                .wrapping_mul(52845)
                .wrapping_add(22719);
            out.push(c);
        }
        out
    }

    /// Type 1 charstring from numbers and operators (two-byte operators
    /// as 1200 + the second byte).
    fn cs(tokens: &[i32], ops_from: i32) -> Vec<u8> {
        let mut out = Vec::new();
        for &t in tokens {
            if t >= ops_from + 1200 {
                out.extend_from_slice(&[12, (t - ops_from - 1200) as u8]);
            } else if t >= ops_from {
                out.push((t - ops_from) as u8);
            } else {
                out.push(255);
                out.extend_from_slice(&t.to_be_bytes());
            }
        }
        out
    }

    const OP: i32 = 100_000;
    const HSTEM: i32 = OP + 1;
    const VSTEM: i32 = OP + 3;
    const VMOVETO: i32 = OP + 4;
    const RLINETO: i32 = OP + 5;
    const HLINETO: i32 = OP + 6;
    const VLINETO: i32 = OP + 7;
    const RRCURVETO: i32 = OP + 8;
    const CLOSEPATH: i32 = OP + 9;
    const CALLSUBR: i32 = OP + 10;
    const RETURN: i32 = OP + 11;
    const HSBW: i32 = OP + 13;
    const ENDCHAR: i32 = OP + 14;
    const RMOVETO: i32 = OP + 21;
    const HMOVETO: i32 = OP + 22;
    const VHCURVETO: i32 = OP + 30;
    const HVCURVETO: i32 = OP + 31;
    const DOTSECTION: i32 = OP + 1200;
    const VSTEM3: i32 = OP + 1201;
    const HSTEM3: i32 = OP + 1202;
    const SEAC: i32 = OP + 1206;
    const SBW: i32 = OP + 1207;
    const DIV: i32 = OP + 1212;
    const OTHER: i32 = OP + 1216;
    const POP: i32 = OP + 1217;
    const SETCURRENTPOINT: i32 = OP + 1233;

    fn subrs() -> Vec<Vec<i32>> {
        vec![
            vec![3, 0, OTHER, POP, POP, SETCURRENTPOINT, RETURN],
            vec![0, 1, OTHER, RETURN],
            vec![0, 2, OTHER, RETURN],
            vec![RETURN],
            vec![300, 20, HSTEM, 200, 30, VSTEM, RETURN],
        ]
    }

    fn glyphs() -> Vec<(&'static str, Vec<i32>)> {
        vec![
            (".notdef", vec![0, 250, HSBW, ENDCHAR]),
            ("space", vec![0, 250, HSBW, ENDCHAR]),
            (
                "A",
                vec![
                    10, 500, HSBW, 0, 20, HSTEM, 40, 60, VSTEM, 50, 0, RMOVETO, 100, HLINETO, 200,
                    VLINETO, -100, 0, RLINETO, CLOSEPATH, ENDCHAR,
                ],
            ),
            (
                "B",
                vec![
                    20, 600, HSBW, 100, VMOVETO, 10, 20, 30, 40, 50, 60, RRCURVETO, 10, 20, 30, 40,
                    VHCURVETO, 10, 20, 30, 40, HVCURVETO, CLOSEPATH,
                    // Drawing goes on from the current point.
                    5, 5, RLINETO, 30, HMOVETO, 7, 2, DIV, HLINETO, DOTSECTION, ENDCHAR,
                ],
            ),
            (
                "C",
                vec![
                    0, 700, HSBW, 0, 20, HSTEM, 0, 30, VSTEM, 10, 10, RMOVETO, 50, HLINETO, 4, 1,
                    3, OTHER, POP, CALLSUBR, 50, VLINETO, 0, 10, 100, 10, 200, 10, HSTEM3, 0, 10,
                    100, 10, 200, 10, VSTEM3, -50, HLINETO, CLOSEPATH, ENDCHAR,
                ],
            ),
            (
                "D",
                vec![
                    0, 800, HSBW, 100, 100, RMOVETO, 1, CALLSUBR, 50, 5, RMOVETO, 2, CALLSUBR, -40,
                    -5, RMOVETO, 2, CALLSUBR, 20, 0, RMOVETO, 2, CALLSUBR, 20, 0, RMOVETO, 2,
                    CALLSUBR, 20, 0, RMOVETO, 2, CALLSUBR, 20, 0, RMOVETO, 2, CALLSUBR, 10, 0,
                    RMOVETO, 2, CALLSUBR, 50, 200, 100, 0, CALLSUBR, 100, VLINETO, CLOSEPATH,
                    ENDCHAR,
                ],
            ),
            (
                "E",
                vec![5, 7, 900, 0, SBW, 100, HLINETO, 100, VLINETO, ENDCHAR],
            ),
        ]
    }

    fn font_with(
        clear_extra: &str,
        encoding: &str,
        glyphs: &[(&str, Vec<i32>)],
        subrs: &[Vec<i32>],
    ) -> Vec<u8> {
        let mut clear = format!("%!PS-AdobeFont-1.0: Test\n/FontName /TestFont def\n{clear_extra}/FontMatrix [0.001 0 0 0.001 0 0] readonly def\n/FontBBox {{-10 -20 900 700}} readonly def\n{encoding}currentdict end\ncurrentfile eexec\n").into_bytes();
        let mut private = b"\0\0\0\0dup /Private 8 dict dup begin\n/BlueValues [-10 0 500 510] def\n/OtherBlues [-200 -190] def\n/BlueScale .039625 def\n/StdHW [50] def\n/StdVW [80] def\n/StemSnapH [50 60] def\n/ForceBold true def\n/Erode {8.5 dup 3 -1 roll 0.1 mul exch 0.5 sub mul cvi sub dup mul 80 0 dtransform} def\n/lenIV 4 def\n".to_vec();
        private.extend_from_slice(format!("/Subrs {} array\n", subrs.len()).as_bytes());
        for (i, s) in subrs.iter().enumerate() {
            let mut body = vec![0u8; 4];
            body.extend_from_slice(&cs(s, OP));
            let enc = encrypt(&body, 4330);
            private.extend_from_slice(format!("dup {i} {} RD ", enc.len()).as_bytes());
            private.extend_from_slice(&enc);
            private.extend_from_slice(b" NP\n");
        }
        private.extend_from_slice(
            format!("ND\n2 index /CharStrings {} dict dup begin\n", glyphs.len()).as_bytes(),
        );
        for (name, tokens) in glyphs {
            let mut body = vec![0u8; 4];
            body.extend_from_slice(&cs(tokens, OP));
            let enc = encrypt(&body, 4330);
            private.extend_from_slice(format!("/{name} {} RD ", enc.len()).as_bytes());
            private.extend_from_slice(&enc);
            private.extend_from_slice(b" ND\n");
        }
        private.extend_from_slice(b"end\nend\nreadonly put\n");
        clear.extend_from_slice(&encrypt(&private, 55665));
        clear
    }

    const CUSTOM: &str = "/Encoding 256 array\n0 1 255 {1 index exch /.notdef put} for\ndup 65 /A put\ndup 66 /B put\ndup 67 /C put\ndup 68 /D put\ndup 97 /A put\ndup 200 /missing put\nreadonly def\n";

    fn font() -> Vec<u8> {
        font_with("", CUSTOM, &glyphs(), &subrs())
    }

    fn outline(table: &ttf_parser::cff::Table, name: &str) -> Vec<f32> {
        let gid = (0..table.number_of_glyphs())
            .map(GlyphId)
            .find(|g| table.glyph_name(*g) == Some(name))
            .unwrap();
        let mut path = Path::default();
        let _ = table.outline(gid, &mut path);
        path.0
    }

    #[test]
    fn glyphs_metrics_and_encoding_carry_over() {
        let cff = convert(&font(), None).expect("converted");
        let table = ttf_parser::cff::Table::parse(&cff).unwrap();
        assert_eq!(table.number_of_glyphs(), 7);
        let names: Vec<&str> = (0..7)
            .map(|g| table.glyph_name(GlyphId(g)).unwrap())
            .collect();
        // .notdef, the encoded glyphs by code, then the rest.
        assert_eq!(names, [".notdef", "A", "B", "C", "D", "space", "E"]);
        for (code, name) in [(65u8, "A"), (66, "B"), (68, "D"), (97, "A")] {
            assert_eq!(
                table.glyph_index(code).and_then(|g| table.glyph_name(g)),
                Some(name),
                "code {code}"
            );
        }
        for (gid, width) in [
            (0u16, 250),
            (1, 500),
            (2, 600),
            (3, 700),
            (4, 800),
            (6, 900),
        ] {
            assert_eq!(table.glyph_width(GlyphId(gid)), Some(width));
        }
        // The outline starts at the left side bearing.
        assert_eq!(
            outline(&table, "A"),
            [0.0, 60.0, 0.0, 1.0, 160.0, 0.0, 1.0, 160.0, 200.0, 1.0, 60.0, 200.0, 4.0]
        );
        // Curves in all three forms, a line after closepath (it goes on
        // from the current point) and the half unit `7 2 div` makes.
        assert_eq!(
            outline(&table, "B"),
            [
                0.0, 20.0, 100.0, 3.0, 30.0, 120.0, 60.0, 160.0, 110.0, 220.0, 3.0, 110.0, 230.0,
                130.0, 260.0, 170.0, 260.0, 3.0, 180.0, 260.0, 200.0, 290.0, 200.0, 330.0, 4.0,
                0.0, 200.0, 330.0, 1.0, 205.0, 335.0, 4.0, 0.0, 235.0, 335.0, 1.0, 238.5, 335.0,
                4.0
            ]
        );
        // Flex: the two curves it stands for, without the reference point.
        assert_eq!(
            outline(&table, "D"),
            [
                0.0, 100.0, 100.0, 3.0, 110.0, 100.0, 130.0, 100.0, 150.0, 100.0, 3.0, 170.0,
                100.0, 190.0, 100.0, 200.0, 100.0, 1.0, 200.0, 200.0, 4.0
            ]
        );
        // sbw: side bearing in both directions.
        assert_eq!(
            outline(&table, "E"),
            [0.0, 5.0, 7.0, 1.0, 105.0, 7.0, 1.0, 105.0, 107.0, 4.0]
        );
        assert!(outline(&table, "space").is_empty());
    }

    #[test]
    fn hints_become_stems_and_masks() {
        let parsed = parse(&font(), None).unwrap();
        let glyph = |n: &str| &parsed.glyphs.iter().find(|(g, _)| g == n).unwrap().1;
        // One group of hints: plain stem operators, no mask.
        let a = charstring(glyph("A")).unwrap();
        // width 500, hstem 0 20, vstem 50 60 (side bearing added), path.
        assert_eq!(&a[..10], [248, 136, 139, 159, 1, 189, 199, 3, 199, 22]);
        // Hint replacement: every stem declared once, in order, and a mask
        // before the path of each group.
        let c = charstring(glyph("C")).unwrap();
        assert!(c.contains(&18) && c.contains(&23), "hstemhm and vstemhm");
        assert_eq!(
            stems_of(&glyph("C").items, false),
            [
                (0, 10 * ONE),
                (0, 20 * ONE),
                (100 * ONE, 10 * ONE),
                (200 * ONE, 10 * ONE),
                (300 * ONE, 20 * ONE)
            ]
        );
        assert_eq!(c.iter().filter(|b| **b == 19).count(), 3, "{c:?}");
        // More stems than a Type 2 charstring holds: none at all.
        let mut many = Glyph {
            width: 0,
            items: Vec::new(),
        };
        for i in 0..100 {
            many.items.push(Item::Stem(false, i * 30 * ONE, 10 * ONE));
        }
        many.items.push(Item::Move(0, 0));
        assert_eq!(charstring(&many).unwrap(), [139, 139, 22, 14]);
        // 25 stems: more than one operator takes.
        many.items.drain(25..100);
        assert_eq!(
            charstring(&many)
                .unwrap()
                .iter()
                .filter(|b| **b == 1)
                .count(),
            2
        );
    }

    #[test]
    fn numbers_and_structures() {
        let t2 = |v: Fx| {
            let mut out = Vec::new();
            t2_num(&mut out, v).map(|_| out)
        };
        assert_eq!(t2(0).unwrap(), [139]);
        assert_eq!(t2(108 * ONE).unwrap(), [247, 0]);
        assert_eq!(t2(-108 * ONE).unwrap(), [251, 0]);
        assert_eq!(t2(2000 * ONE).unwrap(), [28, 7, 208]);
        assert_eq!(t2(ONE / 2).unwrap(), [255, 0, 0, 128, 0]);
        assert_eq!(t2(40_000 * ONE), None);
        assert_eq!(t2(40_000 * ONE + 1), None);
        let dict = |v: f64| {
            let mut out = Vec::new();
            dict_num(&mut out, v);
            out
        };
        assert_eq!(dict(0.0), [139]);
        assert_eq!(dict(500.0), [248, 136]);
        assert_eq!(dict(-500.0), [252, 136]);
        assert_eq!(dict(-20000.0), [28, 0xB1, 0xE0]);
        assert_eq!(dict(100000.0), [29, 0, 1, 0x86, 0xA0]);
        assert_eq!(dict(0.039625), [30, 0xA0, 0x39, 0x62, 0x5F]);
        assert_eq!(dict(-0.5), [30, 0xEA, 0x5F]);
        assert_eq!(dict(12.25), [30, 0x12, 0xA2, 0x5F]);
        assert_eq!(index(&[]), [0, 0]);
        assert_eq!(index(&[vec![7], vec![8, 9]]), [0, 2, 1, 1, 2, 4, 7, 8, 9]);
        assert_eq!(index(&[vec![0; 300]])[..7], [0, 1, 2, 0, 1, 1, 45]);
        assert_eq!(index(&[vec![0; 70_000]])[2], 3);
        assert_eq!(index(&[vec![0; 17_000_000]])[2], 4);
        assert_eq!(
            numbers_after(b"/StdHW [50] def /StdVWX 3 /StdVW 80 def", b"/StdVW"),
            Some(vec![80.0])
        );
        assert_eq!(
            numbers_after(b"/BlueValues {1 2.5} def", b"/BlueValues"),
            Some(vec![1.0, 2.5])
        );
        assert_eq!(numbers_after(b"/BlueValues [a] def", b"/BlueValues"), None);
        assert_eq!(numbers_after(b"/Other 1", b"/BlueValues"), None);
    }

    #[test]
    fn the_standard_encoding_and_a_font_matrix() {
        let data = font_with("", "/Encoding StandardEncoding def\n", &glyphs(), &subrs()).to_vec();
        let text = String::from_utf8_lossy(&data)
            .replace("[0.001 0 0 0.001 0 0]", "[0.0005 0 0 0.0005 0 0]");
        // (The replacement is in the clear part; the rest is binary.)
        let split = type1::find(&data, b"eexec").unwrap();
        let mut scaled =
            text.as_bytes()[..type1::find(text.as_bytes(), b"eexec").unwrap()].to_vec();
        scaled.extend_from_slice(&data[split..]);
        for data in [data, scaled] {
            let cff = convert(&data, None).expect("converted");
            let table = ttf_parser::cff::Table::parse(&cff).unwrap();
            assert_eq!(
                table.glyph_index(b'A').and_then(|g| table.glyph_name(g)),
                Some("A")
            );
            assert_eq!(
                table.glyph_index(b' ').and_then(|g| table.glyph_name(g)),
                Some("space")
            );
        }
    }

    #[test]
    fn what_is_not_converted() {
        let with = |name: &'static str, tokens: Vec<i32>| {
            let mut g = glyphs();
            g.push((name, tokens));
            g
        };
        let try_glyph =
            |tokens: Vec<i32>| convert(&font_with("", CUSTOM, &with("X", tokens), &subrs()), None);
        assert!(try_glyph(vec![0, 500, HSBW, ENDCHAR]).is_some());
        // An accented glyph made of two others.
        assert!(try_glyph(vec![0, 500, HSBW, 0, 10, 20, 65, 66, SEAC]).is_none());
        // No width, division by zero, unknown operators and subroutines.
        assert!(try_glyph(vec![ENDCHAR]).is_none());
        assert!(try_glyph(vec![0, 500, HSBW, 1, 0, DIV, HLINETO, ENDCHAR]).is_none());
        assert!(try_glyph(vec![0, 500, HSBW, OP + 2, ENDCHAR]).is_none());
        assert!(try_glyph(vec![0, 500, HSBW, 99, CALLSUBR, ENDCHAR]).is_none());
        assert!(try_glyph(vec![0, 500, HSBW, 1, 2, 2, 14, OTHER, ENDCHAR]).is_none());
        // Counter control is a hint only.
        assert!(try_glyph(vec![0, 500, HSBW, 1, 2, 2, 12, OTHER, ENDCHAR]).is_some());
        // A flex that is not one.
        assert!(try_glyph(vec![0, 500, HSBW, 1, CALLSUBR, ENDCHAR]).is_none());
        assert!(try_glyph(vec![
            0, 500, HSBW, 1, CALLSUBR, 50, 200, 100, 0, CALLSUBR, ENDCHAR
        ])
        .is_none());
        assert!(try_glyph(vec![0, 500, HSBW, 2, CALLSUBR, ENDCHAR]).is_none());
        // A coordinate no charstring number holds.
        assert!(try_glyph(vec![0, 500, HSBW, 40_000, HLINETO, ENDCHAR]).is_none());
        // Too few operands, a number cut short.
        assert!(try_glyph(vec![0, 500, HSBW, HLINETO, ENDCHAR]).is_none());
        assert!(interpret(&[255, 0], &BTreeMap::new()).is_none());
        assert!(interpret(&[247], &BTreeMap::new()).is_none());
        assert!(interpret(&[251], &BTreeMap::new()).is_none());
        assert!(interpret(&[12], &BTreeMap::new()).is_none());
        // A subroutine that calls itself.
        let mut looping = subrs();
        looping.push(vec![5, CALLSUBR, RETURN]);
        assert!(convert(
            &font_with(
                "",
                CUSTOM,
                &with("X", vec![0, 500, HSBW, 5, CALLSUBR, ENDCHAR]),
                &looping
            ),
            None
        )
        .is_none());
        // Multiple master fonts, fonts without glyphs, and what is no font.
        assert!(convert(
            &font_with("/WeightVector [0.5 0.5] def\n", CUSTOM, &glyphs(), &subrs()),
            None
        )
        .is_none());
        assert!(convert(&font_with("", CUSTOM, &[], &subrs()), None).is_none());
        assert!(convert(b"no font here", None).is_none());
        // The encrypted part as hex digits (PFA) is read as well.
        let binary = font();
        let split = type1::find(&binary, b"eexec").unwrap() + 6;
        let mut pfa = binary[..split].to_vec();
        for b in &binary[split..] {
            pfa.extend_from_slice(format!("{b:02X}").as_bytes());
        }
        assert_eq!(convert(&pfa, None), convert(&binary, None));
        // (CFF has no quadratic curves; the builder still has to take them.)
        let mut path = Path::default();
        ttf_parser::OutlineBuilder::quad_to(&mut path, 1.0, 2.0, 3.0, 4.0);
        assert_eq!(path.0, [2.0, 1.0, 2.0, 3.0, 4.0]);
        // A font without subroutines and without .notdef gets an empty one.
        let cff = convert(&font_with("", CUSTOM, &glyphs()[1..3], &[]), None).unwrap();
        assert_eq!(
            ttf_parser::cff::Table::parse(&cff)
                .unwrap()
                .number_of_glyphs(),
            3
        );
    }

    #[test]
    fn programs_in_a_document() {
        let mut doc = Document::with_version("1.7");
        let data = font();
        let file = doc.add_object(Stream::new(dictionary! { "Length1" => 10 }, data.clone()));
        let descriptor =
            doc.add_object(dictionary! { "Type" => "FontDescriptor", "FontFile" => file });
        let font_dict = doc.add_object(
            dictionary! { "Type" => "Font", "Subtype" => "Type1", "FontDescriptor" => descriptor },
        );
        // A multiple master instance and a broken program stay; a program
        // that was compressed already is converted like any other.
        let mm_file = doc.add_object(Stream::new(dictionary! {}, data.clone()));
        let mm_descriptor =
            doc.add_object(dictionary! { "Type" => "FontDescriptor", "FontFile" => mm_file });
        doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "MMType1", "FontDescriptor" => mm_descriptor });
        let broken = doc.add_object(Stream::new(dictionary! {}, b"%!PS-AdobeFont-1.0".to_vec()));
        let broken_descriptor =
            doc.add_object(dictionary! { "Type" => "FontDescriptor", "FontFile" => broken });
        let packed = doc.add_object(Object::Stream(util::flate_stream(
            Dictionary::new(),
            &font_with("", CUSTOM, &glyphs()[..1], &[]),
        )));
        doc.add_object(dictionary! { "Type" => "FontDescriptor", "FontFile" => packed });
        doc.add_object(
            dictionary! { "Type" => "FontDescriptor", "FontFile" => Object::Reference((999, 0)) },
        );
        doc.add_object(Object::Null);
        let (converted, saved) = convert_all(&mut doc);
        assert_eq!(converted, [file, packed]);
        let Some(Object::Stream(new)) = doc.objects.get(&file) else {
            panic!()
        };
        assert_eq!(
            new.dict.get(b"Subtype").unwrap().as_name().unwrap(),
            b"Type1C"
        );
        assert!(saved > data.len() - new.content.len());
        assert!(
            new.content.len() * 3 < data.len(),
            "{} of {}",
            new.content.len(),
            data.len()
        );
        assert!(ttf_parser::cff::Table::parse(&util::stream_data(new).unwrap()).is_some());
        let d = doc.objects.get(&descriptor).unwrap().as_dict().unwrap();
        assert!(
            !d.has(b"FontFile") && d.get(b"FontFile3").unwrap().as_reference().unwrap() == file
        );
        assert_eq!(
            doc.objects
                .get(&font_dict)
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"Subtype")
                .unwrap()
                .as_name()
                .unwrap(),
            b"Type1"
        );
        for kept in [mm_descriptor, broken_descriptor] {
            assert!(doc
                .objects
                .get(&kept)
                .unwrap()
                .as_dict()
                .unwrap()
                .has(b"FontFile"));
        }
    }
}
