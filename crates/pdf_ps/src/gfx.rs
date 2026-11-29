//! Graphics state, paths and their translation into PDF content streams.
//!
//! Device space is PDF default user space (points, origin bottom left), so
//! the initial matrix is the identity and page content needs no `cm`. Paths
//! are kept in device space. PostScript's clipping (which can grow again
//! through `grestore`, `cliprestore`, `initclip`) is mapped to PDF by keeping
//! at most one `q … Q` open: when the clip the program wants is not a
//! refinement of the one written, the level is closed and the whole clip
//! written again.

use std::collections::BTreeSet;
use std::rc::Rc;

use crate::interp::{err, unsupported, Interp, R};
use crate::obj::*;
use crate::ops::{cos_deg, pop_name, sin_deg};

pub type M = [f64; 6];
pub const IDENT: M = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `a` first, then `b`.
pub fn mul(a: &M, b: &M) -> M {
    [a[0] * b[0] + a[1] * b[2], a[0] * b[1] + a[1] * b[3], a[2] * b[0] + a[3] * b[2], a[2] * b[1] + a[3] * b[3], a[4] * b[0] + a[5] * b[2] + b[4], a[4] * b[1] + a[5] * b[3] + b[5]]
}

pub fn inv(m: &M) -> Option<M> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det.abs() < 1e-300 || !det.is_finite() {
        return None;
    }
    let (a, b, c, d) = (m[3] / det, -m[1] / det, -m[2] / det, m[0] / det);
    Some([a, b, c, d, -(m[4] * a + m[5] * c), -(m[4] * b + m[5] * d)])
}

pub fn tp(m: &M, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

pub fn td(m: &M, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y, m[1] * x + m[3] * y)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    M(f64, f64),
    L(f64, f64),
    C(f64, f64, f64, f64, f64, f64),
    Z,
}

pub struct ClipNode {
    pub parent: Clip,
    pub path: Vec<Seg>,
    pub eo: bool,
    pub depth: u32,
}

pub type Clip = Option<Rc<ClipNode>>;

fn clip_same(a: &Clip, b: &Clip) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Rc::ptr_eq(x, y),
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cs {
    Gray,
    Rgb,
    Cmyk,
    Indexed { base: Box<Cs>, hival: usize, lookup: Rc<Vec<u8>> },
    Pattern,
}

impl Cs {
    pub fn comps(&self) -> usize {
        match self {
            Cs::Gray | Cs::Indexed { .. } => 1,
            Cs::Rgb => 3,
            Cs::Cmyk => 4,
            Cs::Pattern => 0,
        }
    }
}

/// A colour as written to the content stream.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Gray(f64),
    Rgb(f64, f64, f64),
    Cmyk(f64, f64, f64, f64),
    Pattern(usize),
}

/// A glyph placed by `charpath`: painting such a path writes text.
#[derive(Clone)]
pub struct GlyphRun {
    pub font: usize,
    pub code: u32,
    /// Glyph space (one unit = the font size 1) to device space.
    pub mat: M,
    pub width: f64,
}

#[derive(Clone)]
pub struct GState {
    pub ctm: M,
    pub path: Vec<Seg>,
    pub cur: Option<(f64, f64)>,
    pub start: Option<(f64, f64)>,
    pub clip: Clip,
    pub clip_stack: Vec<Clip>,
    pub cs: Cs,
    pub color: Vec<f64>,
    pub pattern: Option<usize>,
    pub lw: f64,
    pub cap: i32,
    pub join: i32,
    pub miter: f64,
    pub dash: (Vec<f64>, f64),
    pub flat: f64,
    pub font: Option<Dict>,
    pub glyphs: Vec<GlyphRun>,
    /// Pushed by `save`: `grestore` does not pop it.
    pub barrier: bool,
}

impl GState {
    fn new() -> GState {
        GState { ctm: IDENT, path: Vec::new(), cur: None, start: None, clip: None, clip_stack: Vec::new(), cs: Cs::Gray, color: vec![0.0], pattern: None, lw: 1.0, cap: 0, join: 0, miter: 10.0, dash: (Vec::new(), 0.0), flat: 1.0, font: None, glyphs: Vec::new(), barrier: false }
    }
    pub fn paint(&self) -> R<Paint> {
        let c = &self.color;
        let g = |i: usize| c.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        Ok(match &self.cs {
            Cs::Gray => Paint::Gray(g(0)),
            Cs::Rgb => Paint::Rgb(g(0), g(1), g(2)),
            Cs::Cmyk => Paint::Cmyk(g(0), g(1), g(2), g(3)),
            Cs::Indexed { base, hival, lookup } => {
                let ix = (c.first().copied().unwrap_or(0.0).max(0.0) as usize).min(*hival);
                let n = base.comps();
                let v = |k: usize| lookup.get(ix * n + k).copied().unwrap_or(0) as f64 / 255.0;
                match **base {
                    Cs::Gray => Paint::Gray(v(0)),
                    Cs::Rgb => Paint::Rgb(v(0), v(1), v(2)),
                    Cs::Cmyk => Paint::Cmyk(v(0), v(1), v(2), v(3)),
                    _ => return unsupported("indexed colour space on this base"),
                }
            }
            Cs::Pattern => match self.pattern {
                Some(p) => Paint::Pattern(p),
                None => Paint::Gray(0.0),
            },
        })
    }
}

#[derive(Clone, PartialEq)]
struct Emitted {
    fill: Option<Paint>,
    stroke: Option<Paint>,
    lw: f64,
    cap: i32,
    join: i32,
    miter: f64,
    dash: (Vec<f64>, f64),
    tr: i32,
}

impl Emitted {
    fn new() -> Emitted {
        Emitted { fill: Some(Paint::Gray(0.0)), stroke: Some(Paint::Gray(0.0)), lw: 1.0, cap: 0, join: 0, miter: 10.0, dash: (Vec::new(), 0.0), tr: 0 }
    }
}

/// Text collected for one `BT … ET`.
pub struct TextRun {
    pub font: usize,
    pub wide: bool,
    pub mat: [f64; 4],
    pub origin: (f64, f64),
    inv: [f64; 4],
    /// Where the next glyph starts without adjustment, in text space.
    cursor: f64,
    out: Vec<u8>,
    open: bool,
    pub tr: i32,
}

/// One content stream being written.
pub struct Canvas {
    pub buf: Vec<u8>,
    in_q: bool,
    clip: Clip,
    st: Emitted,
    st_saved: Emitted,
    text: Option<TextRun>,
    pub fonts: BTreeSet<usize>,
    pub xobjs: BTreeSet<usize>,
    pub patterns: BTreeSet<usize>,
    pub marked: bool,
    /// Glyphs by direction of their baseline: right, up, left, down.
    pub directions: [u32; 4],
}

pub fn num(buf: &mut Vec<u8>, v: f64, decimals: u32) {
    if !v.is_finite() {
        buf.push(b'0');
        return;
    }
    let scale = 10i64.pow(decimals);
    let n = (v * scale as f64).round() as i64;
    if n < 0 {
        buf.push(b'-');
    }
    let n = n.unsigned_abs();
    let (int, mut frac) = (n / scale as u64, n % scale as u64);
    buf.extend_from_slice(int.to_string().as_bytes());
    if frac != 0 {
        buf.push(b'.');
        let mut digits = decimals;
        while frac % 10 == 0 {
            frac /= 10;
            digits -= 1;
        }
        let s = frac.to_string();
        for _ in s.len()..digits as usize {
            buf.push(b'0');
        }
        buf.extend_from_slice(s.as_bytes());
    }
}

fn nums(buf: &mut Vec<u8>, v: &[f64], decimals: u32) {
    for x in v {
        num(buf, *x, decimals);
        buf.push(b' ');
    }
}

pub fn write_path(buf: &mut Vec<u8>, path: &[Seg], m: Option<&M>) {
    let p = |x: f64, y: f64| match m {
        Some(m) => tp(m, x, y),
        None => (x, y),
    };
    let d = if m.is_some() { 4 } else { 3 };
    for s in path {
        match *s {
            Seg::M(x, y) => {
                let (x, y) = p(x, y);
                nums(buf, &[x, y], d);
                buf.extend_from_slice(b"m\n");
            }
            Seg::L(x, y) => {
                let (x, y) = p(x, y);
                nums(buf, &[x, y], d);
                buf.extend_from_slice(b"l\n");
            }
            Seg::C(a, b, c, e, f, g) => {
                let (a, b) = p(a, b);
                let (c, e) = p(c, e);
                let (f, g) = p(f, g);
                nums(buf, &[a, b, c, e, f, g], d);
                buf.extend_from_slice(b"c\n");
            }
            Seg::Z => buf.extend_from_slice(b"h\n"),
        }
    }
}

impl Canvas {
    pub fn new() -> Canvas {
        Canvas { buf: Vec::new(), in_q: false, clip: None, st: Emitted::new(), st_saved: Emitted::new(), text: None, fonts: BTreeSet::new(), xobjs: BTreeSet::new(), patterns: BTreeSet::new(), marked: false, directions: [0; 4] }
    }

    pub fn flush_text(&mut self) {
        if let Some(mut t) = self.text.take() {
            if t.open {
                t.out.push(b'>');
            }
            self.buf.extend_from_slice(b"BT\n");
            if t.tr != self.st.tr {
                self.buf.extend_from_slice(format!("{} Tr\n", t.tr).as_bytes());
                self.st.tr = t.tr;
            }
            self.buf.extend_from_slice(format!("/F{} 1 Tf\n", t.font).as_bytes());
            nums(&mut self.buf, &t.mat, 5);
            nums(&mut self.buf, &[t.origin.0, t.origin.1], 3);
            self.buf.extend_from_slice(b"Tm\n[");
            self.buf.extend_from_slice(&t.out);
            self.buf.extend_from_slice(b"] TJ\nET\n");
        }
    }

    fn close_q(&mut self) {
        if self.in_q {
            self.buf.extend_from_slice(b"Q\n");
            self.in_q = false;
            self.st = self.st_saved.clone();
            self.clip = None;
        }
    }

    fn sync_clip(&mut self, want: &Clip) {
        if clip_same(&self.clip, want) {
            return;
        }
        self.flush_text();
        // Is the written clip an ancestor of the wanted one?
        let base_depth = self.clip.as_ref().map_or(0, |c| c.depth);
        let mut chain: Vec<Rc<ClipNode>> = Vec::new();
        let mut at = want.clone();
        while let Some(n) = at {
            if n.depth <= base_depth {
                at = Some(n);
                break;
            }
            at = n.parent.clone();
            chain.push(n);
        }
        let refines = clip_same(&at, &self.clip) && want.is_some();
        if !refines {
            self.close_q();
            chain.clear();
            let mut at = want.clone();
            while let Some(n) = at {
                at = n.parent.clone();
                chain.push(n);
            }
        }
        if !chain.is_empty() && !self.in_q {
            self.buf.extend_from_slice(b"q\n");
            self.in_q = true;
            self.st_saved = self.st.clone();
        }
        for n in chain.iter().rev() {
            if n.path.is_empty() {
                // An empty clip path clips everything.
                self.buf.extend_from_slice(b"0 0 0 0 re\n");
            } else {
                write_path(&mut self.buf, &n.path, None);
            }
            self.buf.extend_from_slice(if n.eo { b"W* n\n" } else { b"W n\n" });
        }
        self.clip = want.clone();
    }

    fn paint_ops(buf: &mut Vec<u8>, p: &Paint, stroke: bool) {
        match p {
            Paint::Gray(g) => {
                num(buf, *g, 4);
                buf.extend_from_slice(if stroke { b" G\n" } else { b" g\n" });
            }
            Paint::Rgb(r, g, b) => {
                nums(buf, &[*r, *g, *b], 4);
                buf.extend_from_slice(if stroke { b"RG\n" } else { b"rg\n" });
            }
            Paint::Cmyk(c, m, y, k) => {
                nums(buf, &[*c, *m, *y, *k], 4);
                buf.extend_from_slice(if stroke { b"K\n" } else { b"k\n" });
            }
            Paint::Pattern(id) => {
                buf.extend_from_slice(format!("/Pattern {} /P{} {}\n", if stroke { "CS" } else { "cs" }, id, if stroke { "SCN" } else { "scn" }).as_bytes());
            }
        }
    }

    fn sync_fill(&mut self, p: &Paint) {
        if self.st.fill.as_ref() != Some(p) {
            self.flush_text();
            Self::paint_ops(&mut self.buf, p, false);
            if let Paint::Pattern(id) = p {
                self.patterns.insert(*id);
            }
            self.st.fill = Some(p.clone());
        }
    }

    fn sync_stroke(&mut self, p: &Paint) {
        if self.st.stroke.as_ref() != Some(p) {
            self.flush_text();
            Self::paint_ops(&mut self.buf, p, true);
            if let Paint::Pattern(id) = p {
                self.patterns.insert(*id);
            }
            self.st.stroke = Some(p.clone());
        }
    }

    fn sync_line(&mut self, lw: f64, cap: i32, join: i32, miter: f64, dash: &(Vec<f64>, f64)) {
        let same = (self.st.lw - lw).abs() < 1e-6 && self.st.cap == cap && self.st.join == join && (self.st.miter - miter).abs() < 1e-6 && self.st.dash == *dash;
        if same {
            return;
        }
        self.flush_text();
        if (self.st.lw - lw).abs() >= 1e-6 {
            num(&mut self.buf, lw, 4);
            self.buf.extend_from_slice(b" w\n");
            self.st.lw = lw;
        }
        if self.st.cap != cap {
            self.buf.extend_from_slice(format!("{cap} J\n").as_bytes());
            self.st.cap = cap;
        }
        if self.st.join != join {
            self.buf.extend_from_slice(format!("{join} j\n").as_bytes());
            self.st.join = join;
        }
        if (self.st.miter - miter).abs() >= 1e-6 {
            num(&mut self.buf, miter, 3);
            self.buf.extend_from_slice(b" M\n");
            self.st.miter = miter;
        }
        if self.st.dash != *dash {
            self.buf.push(b'[');
            nums(&mut self.buf, &dash.0, 3);
            self.buf.extend_from_slice(b"] ");
            num(&mut self.buf, dash.1, 3);
            self.buf.extend_from_slice(b" d\n");
            self.st.dash = dash.clone();
        }
    }

    /// Add one glyph at `origin` (device space). `mat` maps a text space
    /// with one unit per em to device space, `width` is the glyph's advance
    /// in that space.
    #[allow(clippy::too_many_arguments)]
    pub fn glyph(&mut self, clip: &Clip, paint: &Paint, font: usize, wide: bool, code: u32, mat: [f64; 4], origin: (f64, f64), width: f64, tr: i32, stroke: Option<(&Paint, f64)>) {
        let state_same = clip_same(&self.clip, clip) && (tr == 1 || self.st.fill.as_ref() == Some(paint)) && stroke.is_none_or(|(p, w)| self.st.stroke.as_ref() == Some(p) && (self.st.lw - w).abs() < 1e-6 && self.st.dash.0.is_empty());
        if !state_same {
            self.flush_text();
            self.sync_clip(clip);
            if tr != 1 {
                self.sync_fill(paint);
            }
            if let Some((p, w)) = stroke {
                self.sync_stroke(p);
                self.sync_line(w, self.st.cap, 1, self.st.miter, &(Vec::new(), 0.0));
            }
        }
        self.marked = true;
        self.fonts.insert(font);
        let quadrant = if mat[0].abs() >= mat[1].abs() { if mat[0] >= 0.0 { 0 } else { 2 } } else if mat[1] > 0.0 { 1 } else { 3 };
        self.directions[quadrant] += 1;
        let mut tx = 0.0;
        let fits = match &self.text {
            Some(t) if t.font == font && t.tr == tr && t.mat.iter().zip(&mat).all(|(a, b)| (a - b).abs() <= 1e-7 * (1.0 + a.abs())) => {
                let (dx, dy) = (origin.0 - t.origin.0, origin.1 - t.origin.1);
                tx = dx * t.inv[0] + dy * t.inv[2];
                let ty = dx * t.inv[1] + dy * t.inv[3];
                // On the same baseline, and not absurdly far (a TJ number
                // of that size helps nobody).
                ty.abs() < 0.0005 && (tx - t.cursor).abs() < 30.0 && t.out.len() < 6000
            }
            _ => false,
        };
        if !fits {
            self.flush_text();
            let det = mat[0] * mat[3] - mat[1] * mat[2];
            if det.abs() < 1e-12 {
                return;
            }
            let inv = [mat[3] / det, -mat[1] / det, -mat[2] / det, mat[0] / det];
            self.text = Some(TextRun { font, wide, mat, origin, inv, cursor: 0.0, out: Vec::new(), open: false, tr });
            tx = 0.0;
        }
        let t = self.text.as_mut().unwrap();
        let adj = ((tx - t.cursor) * 1000.0).round();
        if adj != 0.0 {
            if t.open {
                t.out.push(b'>');
                t.open = false;
            }
            t.out.extend_from_slice(format!("{}", -adj).as_bytes());
            t.cursor += adj / 1000.0;
        }
        if !t.open {
            t.out.push(b'<');
            t.open = true;
        }
        let hex = b"0123456789ABCDEF";
        if wide {
            t.out.push(hex[(code >> 12 & 15) as usize]);
            t.out.push(hex[(code >> 8 & 15) as usize]);
        }
        t.out.push(hex[(code >> 4 & 15) as usize]);
        t.out.push(hex[(code & 15) as usize]);
        t.cursor += width;
    }

    pub fn finish(&mut self) -> Vec<u8> {
        self.flush_text();
        self.close_q();
        std::mem::take(&mut self.buf)
    }
}

pub struct Page {
    pub width: f64,
    pub height: f64,
    /// Clockwise turn for display, in degrees.
    pub rotate: i32,
    pub content: Vec<u8>,
    pub fonts: BTreeSet<usize>,
    pub xobjs: BTreeSet<usize>,
    pub patterns: BTreeSet<usize>,
}

pub struct PatternRec {
    pub matrix: M,
    pub bbox: [f64; 4],
    pub xstep: f64,
    pub ystep: f64,
    pub tiling: i32,
    pub content: Vec<u8>,
    pub fonts: BTreeSet<usize>,
    pub xobjs: BTreeSet<usize>,
    pub patterns: BTreeSet<usize>,
}

struct SaveLevel {
    gs: GState,
    depth: usize,
}

pub struct Gfx {
    pub gs: GState,
    stack: Vec<GState>,
    saves: Vec<Option<SaveLevel>>,
    pub canvas: Canvas,
    pub pages: Vec<Page>,
    pub page_size: (f64, f64),
    pub page_device: Option<Dict>,
    pub patterns: Vec<PatternRec>,
    pub fonts: crate::text::Fonts,
    pub images: crate::image::Images,
}

impl Gfx {
    pub fn new() -> Gfx {
        Gfx { gs: GState::new(), stack: Vec::new(), saves: Vec::new(), canvas: Canvas::new(), pages: Vec::new(), page_size: (612.0, 792.0), page_device: None, patterns: Vec::new(), fonts: Default::default(), images: Default::default() }
    }

    fn init_graphics(&mut self) {
        let font = self.gs.font.take();
        let barrier = self.gs.barrier;
        self.gs = GState::new();
        self.gs.font = font;
        self.gs.barrier = barrier;
    }

    pub fn newpath(&mut self) {
        self.gs.path.clear();
        self.gs.cur = None;
        self.gs.start = None;
        self.gs.glyphs.clear();
    }

    pub fn user_cur(&self) -> R<(f64, f64)> {
        let (x, y) = self.gs.cur.ok_or(crate::interp::Flow::Err("nocurrentpoint", String::new()))?;
        let m = inv(&self.gs.ctm).ok_or(crate::interp::Flow::Err("undefinedresult", "matrix not invertible".into()))?;
        Ok(tp(&m, x, y))
    }

    pub fn moveto(&mut self, x: f64, y: f64) {
        let p = tp(&self.gs.ctm, x, y);
        // A moveto after a moveto replaces it.
        if let Some(Seg::M(..)) = self.gs.path.last() {
            self.gs.path.pop();
        }
        self.gs.path.push(Seg::M(p.0, p.1));
        self.gs.cur = Some(p);
        self.gs.start = Some(p);
        self.gs.glyphs.clear();
    }

    pub fn lineto(&mut self, x: f64, y: f64) -> R {
        if self.gs.cur.is_none() {
            return err("nocurrentpoint", "lineto");
        }
        let p = tp(&self.gs.ctm, x, y);
        self.gs.path.push(Seg::L(p.0, p.1));
        self.gs.cur = Some(p);
        self.gs.glyphs.clear();
        Ok(())
    }

    pub fn curveto(&mut self, v: &[f64]) -> R {
        if self.gs.cur.is_none() {
            return err("nocurrentpoint", "curveto");
        }
        let a = tp(&self.gs.ctm, v[0], v[1]);
        let b = tp(&self.gs.ctm, v[2], v[3]);
        let c = tp(&self.gs.ctm, v[4], v[5]);
        self.gs.path.push(Seg::C(a.0, a.1, b.0, b.1, c.0, c.1));
        self.gs.cur = Some(c);
        self.gs.glyphs.clear();
        Ok(())
    }

    pub fn closepath(&mut self) {
        if self.gs.cur.is_some() && !matches!(self.gs.path.last(), Some(Seg::Z)) {
            self.gs.path.push(Seg::Z);
            self.gs.cur = self.gs.start;
        }
    }

    /// Append an arc of the unit circle around (x, y), radius r, in user
    /// space, as Bézier curves.
    fn arc(&mut self, x: f64, y: f64, r: f64, a1: f64, a2: f64, ccw: bool) -> R {
        let (mut a1, mut a2) = (a1, a2);
        if ccw {
            while a2 < a1 {
                a2 += 360.0;
            }
        } else {
            while a2 > a1 {
                a2 -= 360.0;
            }
        }
        let (sx, sy) = (x + r * cos_deg(a1), y + r * sin_deg(a1));
        if self.gs.cur.is_some() {
            self.lineto(sx, sy)?;
        } else {
            self.moveto(sx, sy);
        }
        let total = a2 - a1;
        let n = (total.abs() / 90.0).ceil().max(1.0) as usize;
        let step = total / n as f64;
        for _ in 0..n {
            let b1 = a1 + step;
            let t = 4.0 / 3.0 * (step.to_radians() / 4.0).tan();
            let (c1, s1, c2, s2) = (cos_deg(a1), sin_deg(a1), cos_deg(b1), sin_deg(b1));
            self.curveto(&[x + r * (c1 - t * s1), y + r * (s1 + t * c1), x + r * (c2 + t * s2), y + r * (s2 - t * c2), x + r * c2, y + r * s2])?;
            a1 = b1;
        }
        Ok(())
    }

    pub fn rect_path(&mut self, x: f64, y: f64, w: f64, h: f64) -> R {
        self.moveto(x, y);
        self.lineto(x + w, y)?;
        self.lineto(x + w, y + h)?;
        self.lineto(x, y + h)?;
        self.closepath();
        Ok(())
    }

    fn do_clip(&mut self, eo: bool) {
        let depth = self.gs.clip.as_ref().map_or(0, |c| c.depth) + 1;
        self.gs.clip = Some(Rc::new(ClipNode { parent: self.gs.clip.clone(), path: self.gs.path.clone(), eo, depth }));
    }

    fn uniform_scale(&self) -> Option<f64> {
        let m = &self.gs.ctm;
        let (l1, l2) = (m[0] * m[0] + m[1] * m[1], m[2] * m[2] + m[3] * m[3]);
        let dot = m[0] * m[2] + m[1] * m[3];
        let tol = 1e-6 * (l1 + l2);
        if (l1 - l2).abs() <= tol && dot.abs() <= tol && l1 > 0.0 {
            Some(l1.sqrt())
        } else {
            None
        }
    }

    /// Depth of the graphics state stack.
    pub fn stack_depth(&self) -> usize {
        self.stack.len()
    }

    /// Drop graphics states a called procedure left behind.
    pub fn truncate_stack(&mut self, depth: usize) {
        self.stack.truncate(depth);
    }

    fn emit_glyphs(&mut self, glyphs: &[GlyphRun], clip: &Clip, fill: &Paint, tr: i32, stroke: Option<(&Paint, f64)>) {
        for g in glyphs {
            let wide = self.fonts.is_wide(g.font);
            self.canvas.glyph(clip, fill, g.font, wide, g.code, [g.mat[0], g.mat[1], g.mat[2], g.mat[3]], (g.mat[4], g.mat[5]), g.width, tr, stroke);
        }
    }

    /// Write a glyph outline stroke that found no fill to merge with.
    pub fn flush_pending(&mut self) {
        if let Some(p) = self.fonts.pending_stroke.take() {
            self.emit_glyphs(&p.glyphs, &p.clip, &p.paint, 1, Some((&p.paint, p.lw)));
        }
    }

    /// Paint an image or mask XObject whose unit square maps to device
    /// space by `m`. A mask is painted in `mask_paint`.
    pub fn paint_xobject(&mut self, id: usize, m: &M, mask_paint: Option<Paint>) {
        self.begin_paint();
        if let Some(p) = &mask_paint {
            self.canvas.sync_fill(p);
        }
        self.canvas.xobjs.insert(id);
        let b = &mut self.canvas.buf;
        b.extend_from_slice(b"q
");
        nums(b, m, 5);
        b.extend_from_slice(format!("cm
/Im{id} Do
Q
").as_bytes());
    }

    /// Take the canvas away for a pattern cell or a measuring run.
    pub fn swap_canvas(&mut self, c: Canvas) -> Canvas {
        self.flush_pending();
        std::mem::replace(&mut self.canvas, c)
    }

    pub fn begin_paint(&mut self) {
        self.flush_pending();
        self.canvas.flush_text();
        let clip = self.gs.clip.clone();
        self.canvas.sync_clip(&clip);
        self.canvas.marked = true;
    }

    pub fn fill(&mut self, eo: bool) -> R {
        if !self.gs.glyphs.is_empty() {
            let paint = self.gs.paint()?;
            let clip = self.gs.clip.clone();
            let glyphs = std::mem::take(&mut self.gs.glyphs);
            // Outline first, then fill, of the same glyphs (simulated bold):
            // one text object that fills and strokes.
            match self.fonts.pending_stroke.take() {
                Some(p) if clip_same(&p.clip, &clip) && p.glyphs.len() == glyphs.len() && p.glyphs.iter().zip(&glyphs).all(|(a, b)| a.font == b.font && a.code == b.code && a.mat == b.mat) => {
                    self.emit_glyphs(&glyphs, &clip, &paint, 2, Some((&p.paint, p.lw)));
                }
                other => {
                    self.fonts.pending_stroke = other;
                    self.flush_pending();
                    self.emit_glyphs(&glyphs, &clip, &paint, 0, None);
                }
            }
            self.newpath();
            return Ok(());
        }
        if self.gs.path.iter().any(|s| !matches!(s, Seg::M(..))) {
            let paint = self.gs.paint()?;
            self.begin_paint();
            self.canvas.sync_fill(&paint);
            write_path(&mut self.canvas.buf, &self.gs.path, None);
            self.canvas.buf.extend_from_slice(if eo { b"f*\n" } else { b"f\n" });
        }
        self.newpath();
        Ok(())
    }

    pub fn stroke(&mut self) -> R {
        if !self.gs.glyphs.is_empty() {
            // Outline of glyphs: text in stroke mode.
            let paint = self.gs.paint()?;
            let clip = self.gs.clip.clone();
            let scale = self.uniform_scale().unwrap_or_else(|| (self.gs.ctm[0] * self.gs.ctm[3] - self.gs.ctm[1] * self.gs.ctm[2]).abs().sqrt());
            let lw = self.gs.lw * scale;
            let glyphs = std::mem::take(&mut self.gs.glyphs);
            self.flush_pending();
            self.fonts.pending_stroke = Some(crate::text::PendingStroke { glyphs, paint, lw, clip });
            self.newpath();
            return Ok(());
        }
        if self.gs.path.iter().any(|s| !matches!(s, Seg::M(..))) {
            let paint = self.gs.paint()?;
            self.begin_paint();
            self.canvas.sync_stroke(&paint);
            match self.uniform_scale() {
                Some(s) => {
                    let dash = (self.gs.dash.0.iter().map(|d| d * s).collect::<Vec<_>>(), self.gs.dash.1 * s);
                    self.canvas.sync_line(self.gs.lw * s, self.gs.cap, self.gs.join, self.gs.miter, &dash);
                    write_path(&mut self.canvas.buf, &self.gs.path, None);
                    self.canvas.buf.extend_from_slice(b"S\n");
                }
                None => {
                    // The pen is not round in device space: stroke under
                    // the user matrix.
                    let Some(back) = inv(&self.gs.ctm) else {
                        self.newpath();
                        return Ok(());
                    };
                    self.canvas.sync_line(self.canvas.st.lw, self.gs.cap, self.gs.join, self.gs.miter, &self.canvas.st.dash.clone());
                    let b = &mut self.canvas.buf;
                    b.extend_from_slice(b"q\n");
                    nums(b, &self.gs.ctm, 6);
                    b.extend_from_slice(b"cm\n");
                    num(b, self.gs.lw, 4);
                    b.extend_from_slice(b" w\n[");
                    nums(b, &self.gs.dash.0, 4);
                    b.extend_from_slice(b"] ");
                    num(b, self.gs.dash.1, 4);
                    b.extend_from_slice(b" d\n");
                    write_path(b, &self.gs.path, Some(&back));
                    b.extend_from_slice(b"S\nQ\n");
                }
            }
        }
        self.newpath();
        Ok(())
    }

    pub fn finish_page(&mut self) {
        self.flush_pending();
        let content = self.canvas.finish();
        let c = std::mem::replace(&mut self.canvas, Canvas::new());
        // Show the page the way its text reads, as Ghostscript does: a
        // landscape page is a portrait sheet with turned content.
        let d = c.directions;
        let total: u32 = d.iter().sum();
        let rotate = if total > 0 {
            if d[1] * 2 > total {
                90
            } else if d[3] * 2 > total {
                270
            } else {
                0
            }
        } else {
            0
        };
        self.pages.push(Page { width: self.page_size.0, height: self.page_size.1, rotate, content, fonts: c.fonts, xobjs: c.xobjs, patterns: c.patterns });
    }

    fn bbox(path: &[Seg]) -> Option<[f64; 4]> {
        let mut b: Option<[f64; 4]> = None;
        let mut add = |x: f64, y: f64| {
            b = Some(match b {
                None => [x, y, x, y],
                Some(v) => [v[0].min(x), v[1].min(y), v[2].max(x), v[3].max(y)],
            })
        };
        for s in path {
            match *s {
                Seg::M(x, y) | Seg::L(x, y) => add(x, y),
                Seg::C(a, b2, c, d, e, f) => {
                    add(a, b2);
                    add(c, d);
                    add(e, f);
                }
                Seg::Z => {}
            }
        }
        b
    }
}

fn pop_matrix(i: &mut Interp) -> R<(M, Arr)> {
    let a = i.pop_arr()?;
    match a.nums() {
        Some(v) if v.len() == 6 => Ok(([v[0], v[1], v[2], v[3], v[4], v[5]], a)),
        _ => err("rangecheck", "matrix expected"),
    }
}

fn store_matrix(a: &Arr, m: &M) -> R {
    if a.len != 6 {
        return err("rangecheck", "matrix expected");
    }
    let mut d = a.data.borrow_mut();
    for (k, v) in m.iter().enumerate() {
        d[a.off + k] = Obj::real(*v);
    }
    Ok(())
}

fn matrix_obj(i: &mut Interp, m: &M) -> R<Obj> {
    i.new_arr(m.iter().map(|v| Obj::real(*v)).collect())
}

fn top_is_matrix(i: &Interp) -> bool {
    matches!(i.o.last(), Some(Obj { v: Val::Arr(a), .. }) if a.len == 6)
}

fn set_cs(i: &mut Interp, o: &Obj) -> R<Cs> {
    let by_name = |i: &Interp, s: Sym| -> R<Cs> {
        match i.names.get(s) {
            b"DeviceGray" => Ok(Cs::Gray),
            b"DeviceRGB" => Ok(Cs::Rgb),
            b"DeviceCMYK" => Ok(Cs::Cmyk),
            b"Pattern" => Ok(Cs::Pattern),
            other => unsupported(format!("colour space {}", String::from_utf8_lossy(other))),
        }
    };
    match &o.v {
        Val::Name(s) => by_name(i, *s),
        Val::Arr(a) if a.len >= 1 => {
            let Val::Name(s) = a.get(0).v else { return err("typecheck", "colour space") };
            if i.names.get(s) == b"Indexed" {
                if a.len != 4 {
                    return err("rangecheck", "Indexed colour space");
                }
                let base = set_cs(i, &a.get(1))?;
                if !matches!(base, Cs::Gray | Cs::Rgb | Cs::Cmyk) {
                    return unsupported("Indexed colour space on this base");
                }
                let Val::Int(hival) = a.get(2).v else { return err("typecheck", "Indexed hival") };
                if !(0..=255).contains(&hival) {
                    return err("rangecheck", "Indexed hival");
                }
                let Val::Str(lookup) = a.get(3).v else { return unsupported("Indexed colour space with a lookup procedure") };
                if lookup.len < (hival as usize + 1) * base.comps() {
                    return err("rangecheck", "Indexed lookup too short");
                }
                Ok(Cs::Indexed { base: Box::new(base), hival: hival as usize, lookup: Rc::new(lookup.to_vec()) })
            } else {
                by_name(i, s)
            }
        }
        _ => err("typecheck", "colour space"),
    }
}

fn set_color(i: &mut Interp, cs: Cs, color: Vec<f64>) {
    i.g.gs.cs = cs;
    i.g.gs.color = color;
    i.g.gs.pattern = None;
}

fn rect_operands(i: &mut Interp) -> R<Vec<[f64; 4]>> {
    match &i.peek(0)?.v {
        Val::Arr(a) => {
            let v = a.nums().ok_or(crate::interp::Flow::Err("typecheck", "rectangles".into()))?;
            i.pop()?;
            if v.len() % 4 != 0 {
                return err("rangecheck", "rectangles");
            }
            Ok(v.chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect())
        }
        Val::Str(_) => unsupported("rectangles as encoded number string"),
        _ => {
            let v = i.pop_nums(4)?;
            Ok(vec![[v[0], v[1], v[2], v[3]]])
        }
    }
}

pub fn register(it: &mut Interp) {
    // Graphics state stack.
    it.reg("gsave", |i| {
        if i.g.stack.len() >= i.limits.max_gsave_depth {
            return err("limitcheck", "gsave nested too deeply");
        }
        let mut copy = i.g.gs.clone();
        copy.barrier = false;
        let prev = std::mem::replace(&mut i.g.gs, copy);
        i.g.stack.push(prev);
        Ok(())
    });
    it.reg("grestore", |i| {
        match i.g.stack.last() {
            None => {}
            Some(top) if i.g.gs.barrier => {
                // The state `save` made: restore it, but keep it.
                let _ = top;
                if let Some(Some(l)) = i.g.saves.iter().rev().find(|l| l.as_ref().is_some_and(|l| l.depth == i.g.stack.len())) {
                    i.g.gs = l.gs.clone();
                    i.g.gs.barrier = true;
                }
            }
            Some(_) => i.g.gs = i.g.stack.pop().unwrap(),
        }
        Ok(())
    });
    it.reg("grestoreall", |i| {
        while !i.g.gs.barrier {
            match i.g.stack.pop() {
                Some(g) => i.g.gs = g,
                None => break,
            }
        }
        Ok(())
    });
    it.reg("save", |i| {
        if i.g.stack.len() >= i.limits.max_gsave_depth {
            return err("limitcheck", "save nested too deeply");
        }
        let mut copy = i.g.gs.clone();
        copy.barrier = true;
        let prev = std::mem::replace(&mut i.g.gs, copy.clone());
        i.g.stack.push(prev);
        i.g.saves.push(Some(SaveLevel { gs: copy, depth: i.g.stack.len() }));
        let id = i.g.saves.len() as u32 - 1;
        i.push(Obj::lit(Val::Save(id)))
    });
    it.reg("restore", |i| {
        let Val::Save(id) = i.pop()?.v else { return err("typecheck", "restore") };
        let Some(level) = i.g.saves.get_mut(id as usize).and_then(Option::take) else { return err("invalidrestore", "") };
        // Later saves are gone too.
        for l in i.g.saves.iter_mut().skip(id as usize + 1) {
            *l = None;
        }
        if level.depth == 0 || level.depth > i.g.stack.len() {
            return err("invalidrestore", "");
        }
        i.g.stack.truncate(level.depth);
        i.g.gs = i.g.stack.pop().unwrap();
        Ok(())
    });
    it.reg("initgraphics", |i| {
        i.g.init_graphics();
        Ok(())
    });

    // Line attributes.
    it.reg("setlinewidth", |i| {
        i.g.gs.lw = i.pop_num()?.abs();
        Ok(())
    });
    it.reg("currentlinewidth", |i| i.push_num(i.g.gs.lw));
    it.reg("setlinecap", |i| {
        let v = i.pop_int()?;
        if !(0..=2).contains(&v) {
            return err("rangecheck", "setlinecap");
        }
        i.g.gs.cap = v;
        Ok(())
    });
    it.reg("currentlinecap", |i| i.push(Obj::int(i.g.gs.cap)));
    it.reg("setlinejoin", |i| {
        let v = i.pop_int()?;
        if !(0..=2).contains(&v) {
            return err("rangecheck", "setlinejoin");
        }
        i.g.gs.join = v;
        Ok(())
    });
    it.reg("currentlinejoin", |i| i.push(Obj::int(i.g.gs.join)));
    it.reg("setmiterlimit", |i| {
        let v = i.pop_num()?;
        if v < 1.0 {
            return err("rangecheck", "setmiterlimit");
        }
        i.g.gs.miter = v;
        Ok(())
    });
    it.reg("currentmiterlimit", |i| i.push_num(i.g.gs.miter));
    it.reg("setdash", |i| {
        let phase = i.pop_num()?;
        let a = i.pop_arr()?;
        let v = a.nums().ok_or(crate::interp::Flow::Err("typecheck", "setdash".into()))?;
        if v.iter().any(|d| *d < 0.0) || (!v.is_empty() && v.iter().all(|d| *d == 0.0)) || v.len() > 64 {
            return err("rangecheck", "setdash");
        }
        i.g.gs.dash = (v, phase);
        Ok(())
    });
    it.reg("currentdash", |i| {
        let (d, p) = i.g.gs.dash.clone();
        let a = i.new_arr(d.into_iter().map(Obj::real).collect())?;
        i.push(a)?;
        i.push_num(p)
    });
    it.reg("setflat", |i| {
        i.g.gs.flat = i.pop_num()?;
        Ok(())
    });
    it.reg("currentflat", |i| i.push_num(i.g.gs.flat));
    for n in ["setstrokeadjust", "setoverprint", "setsmoothness", "settransfer", "setblackgeneration", "setundercolorremoval", "sethalftone", "setcolorrendering"] {
        it.reg(n, |i| {
            let o = i.pop()?;
            if i.names.get(i.current_op) == b"settransfer" {
                if let Val::Arr(a) = &o.v {
                    if a.len > 0 {
                        i.warn("A transfer function (brightness, contrast or negative print) was ignored.");
                    }
                }
            }
            Ok(())
        });
    }
    it.reg("setscreen", |i| i.pop_nums(2).and_then(|_| i.pop()).map(|_| ()).or_else(|_| Ok(())));
    it.reg("setcolorscreen", |i| {
        i.need(12)?;
        let n = i.o.len();
        i.o.truncate(n - 12);
        Ok(())
    });
    it.reg("setcolortransfer", |i| {
        i.need(4)?;
        let n = i.o.len();
        i.o.truncate(n - 4);
        Ok(())
    });
    it.reg("currentscreen", |i| {
        i.push_num(60.0)?;
        i.push_num(45.0)?;
        let p = i.new_arr(Vec::new())?;
        i.push(Obj { x: true, ..p })
    });
    for n in ["currenttransfer", "currentblackgeneration", "currentundercolorremoval"] {
        it.reg(n, |i| {
            let p = i.new_arr(Vec::new())?;
            i.push(Obj { x: true, ..p })
        });
    }
    for n in ["currentstrokeadjust", "currentoverprint"] {
        it.reg(n, |i| i.push(Obj::bool(false)));
    }
    it.reg("currenthalftone", |i| {
        let d = Dict::new(1);
        i.dput(&d, "HalftoneType", Obj::int(1));
        i.push(Obj::lit(Val::Dict(d)))
    });
    it.reg("currentsmoothness", |i| i.push_num(0.02));

    // Colour.
    it.reg("setgray", |i| {
        let g = i.pop_num()?;
        set_color(i, Cs::Gray, vec![g]);
        Ok(())
    });
    it.reg("setrgbcolor", |i| {
        let v = i.pop_nums(3)?;
        set_color(i, Cs::Rgb, v);
        Ok(())
    });
    it.reg("setcmykcolor", |i| {
        let v = i.pop_nums(4)?;
        set_color(i, Cs::Cmyk, v);
        Ok(())
    });
    it.reg("sethsbcolor", |i| {
        let v = i.pop_nums(3)?;
        let (h, s, b) = (v[0].clamp(0.0, 1.0), v[1].clamp(0.0, 1.0), v[2].clamp(0.0, 1.0));
        let h6 = (h * 6.0) % 6.0;
        let f = h6 - h6.floor();
        let (p, q, t) = (b * (1.0 - s), b * (1.0 - s * f), b * (1.0 - s * (1.0 - f)));
        let rgb = match h6.floor() as i32 {
            0 => [b, t, p],
            1 => [q, b, p],
            2 => [p, b, t],
            3 => [p, q, b],
            4 => [t, p, b],
            _ => [b, p, q],
        };
        set_color(i, Cs::Rgb, rgb.to_vec());
        Ok(())
    });
    it.reg("currentgray", |i| {
        let v = match i.g.gs.paint()? {
            Paint::Gray(g) => g,
            Paint::Rgb(r, g, b) => 0.3 * r + 0.59 * g + 0.11 * b,
            Paint::Cmyk(c, m, y, k) => 1.0 - (0.3 * c + 0.59 * m + 0.11 * y + k).min(1.0),
            Paint::Pattern(_) => 0.0,
        };
        i.push_num(v)
    });
    it.reg("currentrgbcolor", |i| {
        let v = match i.g.gs.paint()? {
            Paint::Gray(g) => [g, g, g],
            Paint::Rgb(r, g, b) => [r, g, b],
            Paint::Cmyk(c, m, y, k) => [1.0 - (c + k).min(1.0), 1.0 - (m + k).min(1.0), 1.0 - (y + k).min(1.0)],
            Paint::Pattern(_) => [0.0; 3],
        };
        for x in v {
            i.push_num(x)?;
        }
        Ok(())
    });
    it.reg("currentcmykcolor", |i| {
        let v = match i.g.gs.paint()? {
            Paint::Gray(g) => [0.0, 0.0, 0.0, 1.0 - g],
            Paint::Rgb(r, g, b) => {
                let k = (1.0 - r).min(1.0 - g).min(1.0 - b);
                [1.0 - r - k, 1.0 - g - k, 1.0 - b - k, k]
            }
            Paint::Cmyk(c, m, y, k) => [c, m, y, k],
            Paint::Pattern(_) => [0.0, 0.0, 0.0, 1.0],
        };
        for x in v {
            i.push_num(x)?;
        }
        Ok(())
    });
    it.reg("setcolorspace", |i| {
        let o = i.pop()?;
        let cs = set_cs(i, &o)?;
        let color = match &cs {
            Cs::Cmyk => vec![0.0, 0.0, 0.0, 1.0],
            c => vec![0.0; c.comps()],
        };
        set_color(i, cs, color);
        Ok(())
    });
    it.reg("currentcolorspace", |i| {
        let name = match &i.g.gs.cs {
            Cs::Gray => "DeviceGray",
            Cs::Rgb => "DeviceRGB",
            Cs::Cmyk => "DeviceCMYK",
            Cs::Indexed { .. } => "Indexed",
            Cs::Pattern => "Pattern",
        };
        let n = i.name_obj(name);
        let a = i.new_arr(vec![n])?;
        i.push(a)
    });
    it.reg("setcolor", |i| {
        if let Cs::Pattern = i.g.gs.cs {
            let d = i.pop_dict()?;
            let id = pattern_id(i, &d)?;
            i.g.gs.pattern = Some(id);
            return Ok(());
        }
        let n = i.g.gs.cs.comps();
        i.g.gs.color = i.pop_nums(n)?;
        Ok(())
    });
    it.reg("currentcolor", |i| {
        for v in i.g.gs.color.clone() {
            i.push_num(v)?;
        }
        Ok(())
    });
    it.reg("makepattern", op_makepattern);
    it.reg("setpattern", |i| {
        let d = i.pop_dict()?;
        let id = pattern_id(i, &d)?;
        i.g.gs.cs = Cs::Pattern;
        i.g.gs.color.clear();
        i.g.gs.pattern = Some(id);
        Ok(())
    });
    it.reg("shfill", |_| unsupported("shfill (smooth shading)"));
    it.reg("execform", |_| unsupported("execform"));

    // Coordinate system.
    it.reg("matrix", |i| {
        let m = matrix_obj(i, &IDENT)?;
        i.push(m)
    });
    it.reg("identmatrix", |i| {
        let a = i.pop_arr()?;
        store_matrix(&a, &IDENT)?;
        i.push(Obj::lit(Val::Arr(a)))
    });
    for n in ["defaultmatrix", "currentmatrix"] {
        it.reg(n, |i| {
            let a = i.pop_arr()?;
            let m = if i.names.get(i.current_op) == b"currentmatrix" { i.g.gs.ctm } else { IDENT };
            store_matrix(&a, &m)?;
            i.push(Obj::lit(Val::Arr(a)))
        });
    }
    it.reg("setmatrix", |i| {
        let (m, _) = pop_matrix(i)?;
        i.g.gs.ctm = m;
        Ok(())
    });
    it.reg("initmatrix", |i| {
        i.g.gs.ctm = IDENT;
        Ok(())
    });
    it.reg("translate", |i| transform_op(i, 2, |v| [1.0, 0.0, 0.0, 1.0, v[0], v[1]]));
    it.reg("scale", |i| transform_op(i, 2, |v| [v[0], 0.0, 0.0, v[1], 0.0, 0.0]));
    it.reg("rotate", |i| transform_op(i, 1, |v| [cos_deg(v[0]), sin_deg(v[0]), -sin_deg(v[0]), cos_deg(v[0]), 0.0, 0.0]));
    it.reg("concat", |i| {
        let (m, _) = pop_matrix(i)?;
        i.g.gs.ctm = mul(&m, &i.g.gs.ctm);
        Ok(())
    });
    it.reg("concatmatrix", |i| {
        let out = i.pop_arr()?;
        let (b, _) = pop_matrix(i)?;
        let (a, _) = pop_matrix(i)?;
        store_matrix(&out, &mul(&a, &b))?;
        i.push(Obj::lit(Val::Arr(out)))
    });
    it.reg("invertmatrix", |i| {
        let out = i.pop_arr()?;
        let (m, _) = pop_matrix(i)?;
        let Some(r) = inv(&m) else { return err("undefinedresult", "matrix not invertible") };
        store_matrix(&out, &r)?;
        i.push(Obj::lit(Val::Arr(out)))
    });
    it.reg("transform", |i| point_op(i, false, false));
    it.reg("dtransform", |i| point_op(i, true, false));
    it.reg("itransform", |i| point_op(i, false, true));
    it.reg("idtransform", |i| point_op(i, true, true));

    // Path construction.
    it.reg("newpath", |i| {
        i.g.newpath();
        Ok(())
    });
    it.reg("currentpoint", |i| {
        let (x, y) = i.g.user_cur()?;
        i.push_num(x)?;
        i.push_num(y)
    });
    it.reg("moveto", |i| {
        let v = i.pop_nums(2)?;
        i.g.moveto(v[0], v[1]);
        Ok(())
    });
    it.reg("rmoveto", |i| {
        let v = i.pop_nums(2)?;
        let (x, y) = i.g.user_cur()?;
        i.g.moveto(x + v[0], y + v[1]);
        Ok(())
    });
    it.reg("lineto", |i| {
        let v = i.pop_nums(2)?;
        i.g.lineto(v[0], v[1])
    });
    it.reg("rlineto", |i| {
        let v = i.pop_nums(2)?;
        let (x, y) = i.g.user_cur()?;
        i.g.lineto(x + v[0], y + v[1])
    });
    it.reg("curveto", |i| {
        let v = i.pop_nums(6)?;
        i.g.curveto(&v)
    });
    it.reg("rcurveto", |i| {
        let v = i.pop_nums(6)?;
        let (x, y) = i.g.user_cur()?;
        i.g.curveto(&[x + v[0], y + v[1], x + v[2], y + v[3], x + v[4], y + v[5]])
    });
    it.reg("closepath", |i| {
        i.g.closepath();
        Ok(())
    });
    it.reg("arc", |i| {
        let v = i.pop_nums(5)?;
        i.g.arc(v[0], v[1], v[2], v[3], v[4], true)
    });
    it.reg("arcn", |i| {
        let v = i.pop_nums(5)?;
        i.g.arc(v[0], v[1], v[2], v[3], v[4], false)
    });
    it.reg("arct", |i| arct(i, false));
    it.reg("arcto", |i| arct(i, true));
    it.reg("flattenpath", |_| Ok(()));
    it.reg("pathbbox", |i| {
        let Some(b) = Gfx::bbox(&i.g.gs.path) else { return err("nocurrentpoint", "pathbbox") };
        let Some(back) = inv(&i.g.gs.ctm) else { return err("undefinedresult", "pathbbox") };
        let c = [tp(&back, b[0], b[1]), tp(&back, b[2], b[1]), tp(&back, b[0], b[3]), tp(&back, b[2], b[3])];
        let xs = c.iter().map(|p| p.0);
        let ys = c.iter().map(|p| p.1);
        let v = [xs.clone().fold(f64::MAX, f64::min), ys.clone().fold(f64::MAX, f64::min), xs.fold(f64::MIN, f64::max), ys.fold(f64::MIN, f64::max)];
        for x in v {
            i.push_num(x)?;
        }
        Ok(())
    });
    for n in ["strokepath", "reversepath", "pathforall", "upath", "ufill", "ustroke", "ueofill", "uappend", "infill", "instroke"] {
        it.reg(n, |i| unsupported(i.names.text(i.current_op)));
    }

    // Clipping.
    it.reg("clip", |i| {
        i.g.do_clip(false);
        Ok(())
    });
    it.reg("eoclip", |i| {
        i.g.do_clip(true);
        Ok(())
    });
    it.reg("initclip", |i| {
        i.g.gs.clip = None;
        Ok(())
    });
    it.reg("clipsave", |i| {
        if i.g.gs.clip_stack.len() >= i.limits.max_gsave_depth {
            return err("limitcheck", "clipsave nested too deeply");
        }
        let c = i.g.gs.clip.clone();
        i.g.gs.clip_stack.push(c);
        Ok(())
    });
    it.reg("cliprestore", |i| {
        // Like grestore, it keeps the last saved clip when the stack of this
        // graphics state is empty.
        if let Some(c) = i.g.gs.clip_stack.pop() {
            i.g.gs.clip = c;
        }
        Ok(())
    });
    it.reg("clippath", |i| {
        i.g.newpath();
        let (w, h) = i.g.page_size;
        let mut b = [0.0, 0.0, w, h];
        let mut at = i.g.gs.clip.clone();
        let mut single: Option<Vec<Seg>> = None;
        let mut count = 0;
        while let Some(n) = at {
            if let Some(nb) = Gfx::bbox(&n.path) {
                b = [b[0].max(nb[0]), b[1].max(nb[1]), b[2].min(nb[2]), b[3].min(nb[3])];
            }
            count += 1;
            single = Some(n.path.clone());
            at = n.parent.clone();
        }
        if count == 1 {
            let p = single.unwrap();
            i.g.gs.cur = p.iter().rev().find_map(|s| match *s {
                Seg::M(x, y) | Seg::L(x, y) | Seg::C(_, _, _, _, x, y) => Some((x, y)),
                Seg::Z => None,
            });
            i.g.gs.start = i.g.gs.cur;
            i.g.gs.path = p;
        } else {
            // Several clips: their common bounding box (exact for the
            // rectangles programs ask this for).
            let p = vec![Seg::M(b[0], b[1]), Seg::L(b[2], b[1]), Seg::L(b[2], b[3]), Seg::L(b[0], b[3]), Seg::Z];
            i.g.gs.path = p;
            i.g.gs.cur = Some((b[0], b[1]));
            i.g.gs.start = i.g.gs.cur;
        }
        Ok(())
    });
    it.reg("rectclip", |i| {
        let rects = rect_operands(i)?;
        i.g.newpath();
        for r in rects {
            i.g.rect_path(r[0], r[1], r[2], r[3])?;
        }
        i.g.do_clip(false);
        i.g.newpath();
        Ok(())
    });

    // Painting.
    it.reg("fill", |i| i.g.fill(false));
    it.reg("eofill", |i| i.g.fill(true));
    it.reg("stroke", |i| i.g.stroke());
    it.reg("rectfill", |i| {
        let rects = rect_operands(i)?;
        let saved = (std::mem::take(&mut i.g.gs.path), i.g.gs.cur, i.g.gs.start, std::mem::take(&mut i.g.gs.glyphs));
        for r in rects {
            i.g.rect_path(r[0], r[1], r[2], r[3])?;
        }
        let r = i.g.fill(false);
        (i.g.gs.path, i.g.gs.cur, i.g.gs.start, i.g.gs.glyphs) = saved;
        r
    });
    it.reg("rectstroke", |i| {
        let m = if top_is_matrix(i) && i.o.len() >= 2 && !matches!(i.o[i.o.len() - 2].v, Val::Int(_) | Val::Real(_)) || (top_is_matrix(i) && i.o.len() >= 5 && i.o[i.o.len() - 5..i.o.len() - 1].iter().all(|o| o.num().is_some())) { Some(pop_matrix(i)?.0) } else { None };
        let rects = rect_operands(i)?;
        let saved = (std::mem::take(&mut i.g.gs.path), i.g.gs.cur, i.g.gs.start, std::mem::take(&mut i.g.gs.glyphs));
        let ctm = i.g.gs.ctm;
        for r in rects {
            i.g.rect_path(r[0], r[1], r[2], r[3])?;
        }
        if let Some(m) = m {
            i.g.gs.ctm = mul(&m, &ctm);
        }
        let r = i.g.stroke();
        i.g.gs.ctm = ctm;
        (i.g.gs.path, i.g.gs.cur, i.g.gs.start, i.g.gs.glyphs) = saved;
        r
    });

    // Device.
    it.reg("showpage", |i| {
        if i.g.pages.len() >= i.limits.max_pages {
            return Err(crate::interp::Flow::Fatal(crate::PsError::Limit(format!("more than {} pages", i.limits.max_pages))));
        }
        i.g.finish_page();
        i.g.init_graphics();
        Ok(())
    });
    it.reg("erasepage", |i| {
        drop(i.g.swap_canvas(Canvas::new()));
        Ok(())
    });
    it.reg("copypage", |_| unsupported("copypage"));
    it.reg("nulldevice", |_| unsupported("nulldevice"));
    it.reg("setpagedevice", |i| {
        let d = i.pop_dict()?;
        let pd = page_device(i);
        for (k, v) in d.entries() {
            i.dict_put(&pd, k, v)?;
        }
        if let Some(Obj { v: Val::Arr(a), .. }) = i.dget(&d, "PageSize") {
            match a.nums() {
                Some(v) if v.len() == 2 && v[0] > 0.0 && v[1] > 0.0 && v[0] <= 200_000.0 && v[1] <= 200_000.0 => i.g.page_size = (v[0], v[1]),
                _ => return err("rangecheck", "PageSize"),
            }
        }
        i.g.init_graphics();
        Ok(())
    });
    it.reg("currentpagedevice", |i| {
        let pd = page_device(i);
        let (w, h) = i.g.page_size;
        let a = i.new_arr(vec![Obj::real(w), Obj::real(h)])?;
        i.dput(&pd, "PageSize", a);
        i.push(Obj::lit(Val::Dict(pd)))
    });
}

fn page_device(i: &mut Interp) -> Dict {
    if i.g.page_device.is_none() {
        let d = Dict::new(16);
        let res = Obj::lit(Val::Arr(Arr::new(vec![Obj::real(600.0), Obj::real(600.0)])));
        i.dput(&d, "HWResolution", res);
        i.g.page_device = Some(d);
    }
    i.g.page_device.clone().unwrap()
}

fn transform_op(i: &mut Interp, n: usize, f: fn(&[f64]) -> M) -> R {
    if top_is_matrix(i) {
        let a = i.pop_arr()?;
        let v = i.pop_nums(n)?;
        store_matrix(&a, &f(&v))?;
        return i.push(Obj::lit(Val::Arr(a)));
    }
    let v = i.pop_nums(n)?;
    i.g.gs.ctm = mul(&f(&v), &i.g.gs.ctm);
    Ok(())
}

fn point_op(i: &mut Interp, delta: bool, inverse: bool) -> R {
    let m = if top_is_matrix(i) { pop_matrix(i)?.0 } else { i.g.gs.ctm };
    let v = i.pop_nums(2)?;
    let m = if inverse {
        match inv(&m) {
            Some(m) => m,
            None => return err("undefinedresult", "matrix not invertible"),
        }
    } else {
        m
    };
    let (x, y) = if delta { td(&m, v[0], v[1]) } else { tp(&m, v[0], v[1]) };
    i.push_num(x)?;
    i.push_num(y)
}

fn arct(i: &mut Interp, push_tangents: bool) -> R {
    let v = i.pop_nums(5)?;
    let (x0, y0) = i.g.user_cur()?;
    let (x1, y1, x2, y2, r) = (v[0], v[1], v[2], v[3], v[4]);
    let (dx0, dy0, dx2, dy2) = (x0 - x1, y0 - y1, x2 - x1, y2 - y1);
    let (l0, l2) = ((dx0 * dx0 + dy0 * dy0).sqrt(), (dx2 * dx2 + dy2 * dy2).sqrt());
    let mut tangents = [x1, y1, x1, y1];
    if l0 == 0.0 || l2 == 0.0 {
        i.g.lineto(x1, y1)?;
    } else {
        let (ux0, uy0, ux2, uy2) = (dx0 / l0, dy0 / l0, dx2 / l2, dy2 / l2);
        let cosang = (ux0 * ux2 + uy0 * uy2).clamp(-1.0, 1.0);
        let half = cosang.acos() / 2.0;
        if half.sin().abs() < 1e-9 || half.tan().abs() < 1e-9 {
            i.g.lineto(x1, y1)?;
        } else {
            let dist = r / half.tan();
            let (t1x, t1y, t2x, t2y) = (x1 + ux0 * dist, y1 + uy0 * dist, x1 + ux2 * dist, y1 + uy2 * dist);
            let cross = ux0 * uy2 - uy0 * ux2;
            // Centre: along the bisector.
            let (bx, by) = (ux0 + ux2, uy0 + uy2);
            let bl = (bx * bx + by * by).sqrt();
            let cdist = r / half.sin();
            let (cx, cy) = (x1 + bx / bl * cdist, y1 + by / bl * cdist);
            let a1 = (t1y - cy).atan2(t1x - cx).to_degrees();
            let a2 = (t2y - cy).atan2(t2x - cx).to_degrees();
            i.g.lineto(t1x, t1y)?;
            i.g.arc(cx, cy, r, a1, a2, cross < 0.0)?;
            tangents = [t1x, t1y, t2x, t2y];
        }
    }
    if push_tangents {
        for t in tangents {
            i.push_num(t)?;
        }
    }
    Ok(())
}

fn pattern_id(i: &mut Interp, d: &Dict) -> R<usize> {
    match i.dget(d, ".pattern") {
        Some(Obj { v: Val::Int(id), .. }) => Ok(id as usize),
        _ => err("typecheck", "not a pattern made by makepattern"),
    }
}

fn op_makepattern(i: &mut Interp) -> R {
    let (m, _) = pop_matrix(i)?;
    let src = i.pop_dict()?;
    let ptype = i.dget_num(&src, "PatternType").unwrap_or(0.0) as i32;
    if ptype != 1 {
        return unsupported(format!("pattern type {ptype}"));
    }
    if i.dget_num(&src, "PaintType").unwrap_or(1.0) as i32 != 1 {
        return unsupported("uncoloured tiling patterns");
    }
    let bbox = match i.dget(&src, "BBox") {
        Some(Obj { v: Val::Arr(a), .. }) => match a.nums() {
            Some(v) if v.len() == 4 => [v[0], v[1], v[2], v[3]],
            _ => return err("rangecheck", "pattern BBox"),
        },
        _ => return err("undefined", "pattern BBox"),
    };
    let (xstep, ystep) = (i.dget_num(&src, "XStep").unwrap_or(0.0), i.dget_num(&src, "YStep").unwrap_or(0.0));
    if xstep == 0.0 || ystep == 0.0 {
        return err("rangecheck", "pattern step");
    }
    let Some(proc) = i.dget(&src, "PaintProc") else { return err("undefined", "PaintProc") };
    // The instance is a copy of the dictionary.
    let inst = Dict::new(src.len() + 2);
    for (k, v) in src.entries() {
        i.dict_put(&inst, k, v)?;
    }
    if i.g.patterns.len() >= i.limits.max_resources {
        return Err(crate::interp::Flow::Fatal(crate::PsError::Limit("too many patterns".into())));
    }
    // Run the PaintProc once into a stream of its own.
    let matrix = mul(&m, &i.g.gs.ctm);
    let saved_canvas = i.g.swap_canvas(Canvas::new());
    let saved_gs = std::mem::replace(&mut i.g.gs, GState::new());
    let saved_stack = std::mem::take(&mut i.g.stack);
    i.g.gs.font = saved_gs.font.clone();
    i.push(Obj::lit(Val::Dict(inst.clone())))?;
    let r = i.call(&proc);
    i.g.flush_pending();
    let content = i.g.canvas.finish();
    let c = std::mem::replace(&mut i.g.canvas, saved_canvas);
    i.g.gs = saved_gs;
    i.g.stack = saved_stack;
    r?;
    let id = i.g.patterns.len();
    let tiling = i.dget_num(&src, "TilingType").unwrap_or(1.0) as i32;
    i.g.patterns.push(PatternRec { matrix, bbox, xstep, ystep, tiling, content, fonts: c.fonts, xobjs: c.xobjs, patterns: c.patterns });
    i.dput(&inst, ".pattern", Obj::int(id as i32));
    i.push(Obj::lit(Val::Dict(inst)))
}

#[allow(dead_code)]
fn unused(i: &mut Interp) -> R<Sym> {
    pop_name(i)
}
