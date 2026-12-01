//! Decoder for highly compressed tessellation (`PRC_TYPE_TESS_3D_Compressed`,
//! PRC WD 7.8.9): rebuilds points and triangles; normals are computed from
//! the result instead of being decoded.
//!
//! The mesh was written by walking from triangle to triangle over shared
//! edges. The first triangle of a connected piece stores its three points;
//! every further triangle stores only its third point, either as a
//! reference to a point that exists already or as three small integers: its
//! offset, in units of the tolerance, in a coordinate system spanned by the
//! triangle it was reached from.
//!
//! Sources: ISO/TC171/SC2 N570 (PRC working draft) 7.8.9 and annex, and the
//! description in US patent 8,207,965. Written from those texts; what they
//! leave open (which neighbour is "left", the direction of the axes, the
//! array layouts) was settled on real files.

use std::collections::{HashMap, HashSet};

use prc::prc_gen::PRC_TYPE_TESS_3D_Compressed;

use super::tess::{RawMesh, Tri, MAX_TRIANGLES};

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `Unitize` of the draft's annex: the length is the root of the squared
/// length rounded to single precision, and a vector shorter than
/// FLT_EPSILON has no direction. Writers build their local systems with
/// exactly this, and across a thin triangle the difference to a plain
/// double precision length decides where the next point lands.
fn unit(a: P) -> Option<P> {
    let l = if std::env::var_os("PRC_PLAINLEN").is_some() { dot(a, a).sqrt() } else { ((a[0] * a[0] + a[1] * a[1] + a[2] * a[2]) as f32 as f64).sqrt() };
    (l >= f32::EPSILON as f64 && l.is_finite()).then(|| [a[0] / l, a[1] / l, a[2] / l])
}

/// Y and Z for a unit X when the triangle gives none (`MakeOrthoRep` of the
/// draft's annex).
fn ortho(x: P) -> (P, P) {
    if std::env::var_os("PRC_ORTHO2").is_some() {
        let z = unit(cross([0.0, 1.0, 0.0], x)).or_else(|| unit(cross([1.0, 0.0, 0.0], x))).unwrap_or([0.0, 0.0, 1.0]);
        let y = unit(cross(z, x)).unwrap_or([0.0, 1.0, 0.0]);
        return (y, z);
    }
    let z = unit(cross(x, [0.0, 1.0, 0.0])).or_else(|| unit(cross(x, [1.0, 0.0, 0.0]))).unwrap_or([0.0, 0.0, 1.0]);
    let y = unit(cross(z, x)).unwrap_or([0.0, 1.0, 0.0]);
    (y, z)
}

/// Third point of a triangle entered through the edge `p`-`q` of a triangle
/// whose remaining corner is `o` (7.8.9.2).
fn across(pos: &[P], p: u32, q: u32, o: u32, d: P) -> P {
    let (vp, vq, vo) = (pos[p as usize], pos[q as usize], pos[o as usize]);
    let origin = [(vp[0] + vq[0]) * 0.5, (vp[1] + vq[1]) * 0.5, (vp[2] + vq[2]) * 0.5];
    // X runs from the point created later to the one created first.
    let (first, second) = if p < q { (vp, vq) } else { (vq, vp) };
    let Some(x) = unit(sub(first, second)) else {
        // A degenerate edge: no direction to work with.
        return [origin[0] + d[0], origin[1] + d[1], origin[2] + d[2]];
    };
    // Y points to the corner the triangle came from, Z completes the system.
    let z = unit(cross(x, sub(vo, origin)));
    let (y, z) = match z.and_then(|z| Some((unit(cross(z, x))?, z))) {
        Some(yz) => yz,
        None => ortho(x),
    };
    [
        origin[0] + d[0] * x[0] + d[1] * y[0] + d[2] * z[0],
        origin[1] + d[0] * x[1] + d[1] * y[1] + d[2] * z[1],
        origin[2] + d[0] * x[2] + d[1] * y[2] + d[2] * z[2],
    ]
}

const HAS_RIGHT: i8 = 0x1;
const HAS_LEFT: i8 = 0x2;

/// Triangles decoded ahead to settle an ambiguous triangle.
const LOOKAHEAD: usize = 96;

/// A triangle whose right neighbour is still to come. `swapped`: see
/// [`Decoder::ambiguous`].
#[derive(Clone, Copy)]
struct Pending {
    tri: [u32; 3],
    swapped: bool,
    /// Winding state of the triangle's face.
    flip: bool,
}

/// The part of the normal data that tells how a triangle is wound
/// (7.8.9.3, 7.8.9.4). Normals are stored per corner while the triangles
/// are walked: a bit field and two angles per stored normal. Only the bit
/// field is read here, and of it only the "triangle normal reversed" bit;
/// the rest is skipped in step.
///
/// Layout, settled on real files (it adds up to the last bit there):
/// - A planar face stores one normal, at the first corner of its first
///   triangle; its other corners store nothing.
/// - When a point is met first: one bit, "has several normals".
/// - A point that has normals already and has several: one bit, "is a
///   reference", then the index (one bit less than the point has
///   normals, at least one). A point with a single normal stores nothing
///   more.
/// - A stored normal: "triangle normal reversed", "x reversed",
///   "y reversed".
struct Normals<'a> {
    bits: &'a [bool],
    at: usize,
    planar: &'a [bool],
    /// Per triangle, for meshes whose normals are to be recalculated.
    reversed: &'a [bool],
    /// Per point: met before, has several normals, normals stored.
    seen: Vec<bool>,
    several: Vec<bool>,
    stored: Vec<u32>,
    planar_done: HashSet<i32>,
    /// Which reading of "reversed" keeps left and right as they are.
    base: bool,
    /// The bit field ran out: it is not laid out as expected.
    broken: bool,
    /// Experiment knobs.
    single_again: bool,
    width_mode: u32,
    planar_mode: u32,
    /// Normals stored (each has two angles).
    count: usize,
    visits: Vec<u32>,
    owners: Vec<Vec<P>>,
    face_normal: HashMap<i32, P>,
    msb: bool,
    use_hints: bool,
    bad_refs: usize,
    far_refs: usize,
    hint_min: f64,
    table: Vec<u32>,
    all_refs: usize,
    neg_refs: usize,
}

impl Normals<'_> {
    fn bit(&mut self) -> Option<bool> {
        let b = self.bits.get(self.at).copied();
        self.at += 1;
        if b.is_none() {
            self.broken = true;
        }
        b
    }

    /// Whether triangle `index` is stored as reversed; `None` when the file
    /// does not say for this triangle.
    fn winding(&mut self, tri: [u32; 3], index: usize, face: i32, points: usize, tn: P) -> Option<bool> {
        if !self.reversed.is_empty() {
            // Stored the other way round than the bit of a normal.
            return self.reversed.get(index).map(|r| !*r);
        }
        if self.broken || self.bits.is_empty() {
            return None;
        }
        if self.seen.len() < points {
            self.seen.resize(points, false);
            self.several.resize(points, false);
            self.stored.resize(points, 0);
            self.visits.resize(points, 0);
            self.owners.resize(points, Vec::new());
        }
        let planar = usize::try_from(face).ok().and_then(|f| self.planar.get(f)).copied().unwrap_or(false);
        let (first, second) = if tri[0] < tri[1] { (tri[0], tri[1]) } else { (tri[1], tri[0]) };
        // Normal of the corners in the order the file refers to.
        let tn = if tri[0] < tri[1] { tn } else { [-tn[0], -tn[1], -tn[2]] };
        let trace = std::env::var_os("PRC_TRACE").is_some();
        let mut reversed = None;
        // Normals this triangle shares with earlier ones (approximated by
        // the normal of the triangle they were stored with).
        let mut hint = [0.0f64; 3];
        let mut hints = 0;
        let first_of_planar = planar && self.planar_done.insert(face);
        if planar && !first_of_planar {
            if let Some(n) = self.face_normal.get(&face) {
                hint = *n;
                hints = 1;
            }
        } else {
            for v in [first, second, tri[2]] {
                let v = v as usize;
                let at0 = self.at;
                if !self.seen[v] {
                    self.several[v] = self.bit()?;
                    self.seen[v] = true;
                }
                let mut shared = None;
                if self.stored[v] > 0 {
                    if !self.several[v] {
                        if trace { eprintln!("   t{index} f{face}{} v{v}: single again at={at0}", if planar { "P" } else { "" }); }
                        shared = Some(0usize);
                    } else if self.bit()? {
                        let n = self.stored[v];
                        let width = match self.width_mode {
                            0 => n,
                            1 => 32 - (n - 1).leading_zeros(),
                            2 => 32 - n.leading_zeros(),
                            3 => (32 - (n - 1).leading_zeros()).max(1),
                            5 => (n - 1).max(1),
                            6 => n - 1,
                            7 => (n + 1) / 2,
                            8 => if n <= 2 { 1 } else { 32 - n.leading_zeros() },
                            11 => 1 + (32 - n.saturating_sub(2).leading_zeros()),
                            10 => self.table.get(n as usize - 1).copied().unwrap_or(32 - n.leading_zeros()),
                            9 => if n <= 4 { (n - 1).max(1) } else { 3 },
                            _ => ((2 * n + 1) / 3).max(1),
                        };
                        let forced = FORCED.with(|f| {
                            let mut f = f.borrow_mut();
                            if !f.2 { return Some(None); }
                            let k = f.1.len();
                            let w = f.0.get(k).copied();
                            f.1.push((n, 0));
                            w.map(Some)
                        });
                        let width = match forced {
                            Some(Some(w)) => w,
                            Some(None) => width,
                            None => { self.broken = true; return None; }
                        };
                        let mut idx = 0usize;
                        for i in 0..width {
                            let b = self.bit()? as usize;
                            if self.msb { idx = (idx << 1) | b } else { idx |= b << i.min(31) }
                        }
                        if trace { eprintln!("   t{index} f{face}{} v{v}: ref n={n} at={at0} bits {} sims {:?}", if planar { "P" } else { "" }, (at0..self.at).map(|i| if self.bits.get(i).copied().unwrap_or(false) { '1' } else { '0' }).collect::<String>(), self.owners[v].iter().map(|o| (dot(*o, tn) * 100.0).round() / 100.0).collect::<Vec<_>>()); }
                        if idx >= n as usize { self.bad_refs += 1; }
                        // Counted back from the normal stored last.
                        let idx = if std::env::var_os("PRC_FWD").is_some() { idx } else { (n as usize).wrapping_sub(1).wrapping_sub(idx) };
                        if std::env::var_os("PRC_DUMP").is_some() && !self.broken { let best = self.owners[v].iter().enumerate().max_by(|a, b| dot(*a.1, tn).abs().partial_cmp(&dot(*b.1, tn).abs()).unwrap()).map(|x| x.0).unwrap_or(9); let second = self.owners[v].iter().enumerate().filter(|x| x.0 != best).map(|x| dot(*x.1, tn).abs()).fold(0.0, f64::max); if second < 0.5 && dot(self.owners[v][best], tn).abs() > 0.95 { println!("n={n} best={best} bits {}", (at0 + 1..at0 + 1 + n as usize + 1).map(|i| if self.bits.get(i).copied().unwrap_or(false) { '1' } else { '0' }).collect::<String>()); } }
                        shared = Some(idx);
                    }
                }
                if let Some(idx) = shared {
                    if let Some(o) = self.owners[v].get(idx) {
                        hint = [hint[0] + o[0], hint[1] + o[1], hint[2] + o[2]];
                        hints += 1;
                        if self.several[v] { if dot(*o, tn).abs() < 0.5 { self.far_refs += 1; } }
                        if first_of_planar { self.face_normal.insert(face, *o); }
                    }
                } else {
                    let r = self.bit()?;
                    self.bit()?;
                    self.bit()?;
                    self.stored[v] += 1;
                    let own = if r { [-tn[0], -tn[1], -tn[2]] } else { tn };
                    self.owners[v].push(own);
                    self.count += 1;
                    if trace { eprintln!("   t{index} f{face}{} v{v}: new #{} several={} at={at0} bits {}", if planar { "P" } else { "" }, self.stored[v], self.several[v] as u8, (at0..self.at).map(|i| if self.bits.get(i).copied().unwrap_or(false) { '1' } else { '0' }).collect::<String>()); }
                    reversed.get_or_insert(r);
                    if first_of_planar { self.face_normal.insert(face, own); }
                }
                if first_of_planar {
                    break;
                }
            }
        }
        if let Some(r) = reversed {
            if hints > 0 {
                let d = dot(hint, tn);
                if d.abs() > 0.5 * hints as f64 {
                    self.all_refs += 1;
                    if (d < 0.0) != r { self.neg_refs += 1; }
                }
            }
        }
        if std::env::var_os("PRC_NOFLIP").is_some() {
            return None;
        }
        let planar_hint = planar && !first_of_planar;
        if reversed.is_none() && hints > 0 && (self.use_hints || (planar_hint && std::env::var_os("PRC_PHINT").is_some())) {
            let d = dot(hint, tn);
            if d.abs() > self.hint_min * hints as f64 {
                reversed = Some(d < 0.0);
            }
        }
        reversed
    }
}

struct Decoder<'a> {
    points: &'a [i32],
    is_ref: &'a [bool],
    refs: &'a [i32],
    status: &'a [i8],
    /// Face of every triangle.
    faces: &'a [i32],
    /// Triangles in the mesh.
    total: usize,
    tolerance: f64,
    f32pos: bool,
    // Cursors into the arrays above.
    pi: usize,
    fi: usize,
    ri: usize,
    pos: Vec<P>,
    tris: Vec<[u32; 3]>,
    stack: Vec<Pending>,
    /// Directed edges of the triangles so far: in a consistently oriented
    /// mesh every one occurs once.
    edges: HashSet<(u32, u32)>,
    /// Edges added since the last checkpoint (to undo a trial).
    added: Vec<(u32, u32)>,
    /// Faces whose winding is known: `true` = opposite to the triangles
    /// walked so far, so left and right trade places in them.
    flipped: HashMap<i32, bool>,
    /// Faces entered into `flipped` since the last checkpoint.
    guessed: Vec<i32>,
    /// Reads the winding of the triangles from the normal data.
    normals: Normals<'a>,
    /// Signs of a wrong turn: an edge used twice in the same direction, a
    /// triangle with a repeated corner, a triangle folded back onto the one
    /// it was reached from.
    faults: usize,
    /// The triangle to continue from, with its `swapped` state; `None` =
    /// the next triangle starts a new piece.
    cur: Option<([u32; 3], bool)>,
}

/// What a trial has to restore.
struct Checkpoint {
    pi: usize,
    fi: usize,
    ri: usize,
    pos: usize,
    tris: usize,
    stack: Vec<Pending>,
    added: usize,
    guessed: usize,
    faults: usize,
    cur: Option<([u32; 3], bool)>,
}

impl Decoder<'_> {
    /// Next entry of the point array as an offset in model units.
    fn offset(&mut self) -> Result<P, String> {
        let p = self.points.get(self.pi..self.pi + 3).ok_or("point array ends early")?;
        self.pi += 3;
        Ok([p[0] as f64 * self.tolerance, p[1] as f64 * self.tolerance, p[2] as f64 * self.tolerance])
    }

    /// The next point: a reference to an existing one, or a new one placed
    /// by `place` from the stored offset.
    fn point(&mut self, place: impl FnOnce(&[P], P) -> P) -> Result<u32, String> {
        let is_ref = *self.is_ref.get(self.fi).ok_or("reference flags end early")?;
        self.fi += 1;
        if is_ref {
            let r = *self.refs.get(self.ri).ok_or("point references end early")?;
            self.ri += 1;
            if r < 0 || r as usize >= self.pos.len() {
                return Err("point reference out of range".into());
            }
            Ok(r as u32)
        } else {
            let o = self.offset()?;
            let p = place(&self.pos, o);
            let p = if self.f32pos { [p[0] as f32 as f64, p[1] as f32 as f64, p[2] as f32 as f64] } else { p };
            if !p.iter().all(|v| v.is_finite()) {
                return Err("point out of range".into());
            }
            self.pos.push(p);
            Ok(self.pos.len() as u32 - 1)
        }
    }

    fn add(&mut self, tri: [u32; 3]) {
        if tri[0] == tri[1] || tri[1] == tri[2] || tri[0] == tri[2] {
            self.faults += 2;
        } else {
            for k in 0..3 {
                let e = (tri[k], tri[(k + 1) % 3]);
                if self.edges.insert(e) {
                    self.added.push(e);
                } else {
                    self.faults += 1;
                }
            }
        }
        self.tris.push(tri);
    }

    /// A triangle without area (its third point lies on the line of the
    /// other two, as happens where a tessellator closes a gap). The writer
    /// told left from right with the triangle's normal; without area that
    /// came out either way, and the file does not say which.
    fn ambiguous(&self, tri: [u32; 3]) -> bool {
        let [a, b, c] = tri.map(|i| self.pos[i as usize]);
        let (u, v) = (sub(b, a), sub(c, a));
        let n = cross(u, v);
        dot(n, n) <= 1e-16 * dot(u, u) * dot(v, v)
    }

    fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            pi: self.pi,
            fi: self.fi,
            ri: self.ri,
            pos: self.pos.len(),
            tris: self.tris.len(),
            stack: self.stack.clone(),
            added: self.added.len(),
            guessed: self.guessed.len(),
            faults: self.faults,
            cur: self.cur,
        }
    }

    fn restore(&mut self, c: Checkpoint) {
        self.pi = c.pi;
        self.fi = c.fi;
        self.ri = c.ri;
        self.pos.truncate(c.pos);
        self.tris.truncate(c.tris);
        self.stack = c.stack;
        for e in self.added.drain(c.added..) {
            self.edges.remove(&e);
        }
        for f in self.guessed.drain(c.guessed..) {
            self.flipped.remove(&f);
        }
        self.faults = c.faults;
        self.cur = c.cur;
    }

    /// Decodes one more triangle. `trial`: inside a look-ahead, where
    /// ambiguous triangles are taken as they come.
    fn step(&mut self, trial: bool) -> Result<(), String> {
        loop {
            let Some((tri, swapped)) = self.cur else {
                // First triangle of a connected piece: a point, the next
                // relative to it, the third relative to the middle of the
                // two.
                let v0 = self.point(|_, o| o)?;
                let v1 = self.point(|pos, o| {
                    let a = pos[v0 as usize];
                    [a[0] + o[0], a[1] + o[1], a[2] + o[2]]
                })?;
                let v2 = self.point(|pos, o| {
                    let (a, b) = (pos[v0 as usize], pos[v1 as usize]);
                    [(a[0] + b[0]) * 0.5 + o[0], (a[1] + b[1]) * 0.5 + o[1], (a[2] + b[2]) * 0.5 + o[2]]
                })?;
                return self.arrive([v0, v1, v2], trial, false);
            };
            let flags = self.status[self.tris.len() - 1];
            // Left first; a triangle with both neighbours waits on the
            // stack for its right one. For a `swapped` triangle the sides
            // trade places.
            let here = self.flipped.get(&self.faces[self.tris.len() - 1]).copied().unwrap_or(false);
            let (from, left, from_flip) = if flags & HAS_LEFT != 0 {
                if flags & HAS_RIGHT != 0 {
                    self.stack.push(Pending { tri, swapped, flip: here });
                }
                (tri, !swapped, here)
            } else if flags & HAS_RIGHT != 0 {
                (tri, swapped, here)
            } else {
                // Back to the last triangle that waits for its right
                // neighbour; one whose neighbour has been reached another
                // way in the meantime (its edge is taken) is done.
                let waiting = loop {
                    match self.stack.pop() {
                        Some(p) => {
                            let [a, b, c] = p.tri;
                            let edge = if p.swapped { (c, b) } else { (a, c) };
                            if !self.edges.contains(&edge) {
                                break Some(p);
                            }
                        }
                        None => break None,
                    }
                };
                match waiting {
                    Some(p) => (p.tri, p.swapped, p.flip),
                    None => {
                        self.cur = None; // the piece is complete
                        continue;
                    }
                }
            };
            let [a, b, c] = from;
            // The shared edge, in the direction the new triangle runs along
            // it, and the corner of `from` opposite to it.
            let (p, q, o) = if left { (c, b, a) } else { (a, c, b) };
            let d = self.point(|pos, off| across(pos, p, q, o, off))?;
            return self.arrive([p, q, d], trial, from_flip);
        }
    }

    /// Runs a trial from the current triangle with the given reading and
    /// returns the faults it met.
    fn trial(&mut self, tri: [u32; 3], face: Option<(i32, bool)>, swapped: bool) -> usize {
        let mark = self.checkpoint();
        if let Some((f, flip)) = face {
            self.flipped.insert(f, flip);
            self.guessed.push(f);
        }
        self.cur = Some((tri, swapped));
        for _ in 0..LOOKAHEAD {
            if self.tris.len() >= self.total {
                break;
            }
            if self.step(true).is_err() {
                self.faults += 1000;
                break;
            }
        }
        let faults = self.faults - mark.faults;
        self.restore(mark);
        faults
    }

    /// Adds a decoded triangle and settles how to continue from it.
    /// `inherited`: the winding state of the face it was reached from.
    fn arrive(&mut self, tri: [u32; 3], trial: bool, inherited: bool) -> Result<(), String> {
        self.add(tri);
        let index = self.tris.len() - 1;
        let face = self.faces[index];
        let flags = self.status[index];
        let leaf = flags & (HAS_LEFT | HAS_RIGHT) == 0 || self.tris.len() >= self.total;
        // The winding of a triangle is in the file where one of its
        // corners stores a normal; all triangles of a face are wound alike.
        let stored = if trial { None } else { { let [a, b, c] = tri.map(|i| self.pos[i as usize]); let tn = unit(cross(sub(b, a), sub(c, a))).unwrap_or([0.0; 3]); self.normals.winding(tri, index, face, self.pos.len(), tn) } };
        let flip = match stored {
            Some(reversed) => {
                // "Reversed" refers to the corners in the order: the two of
                // the shared edge by age, then the third.
                let flip = reversed ^ ((tri[0] > tri[1]) && std::env::var_os("PRC_NOORDER").is_none()) ^ self.normals.base;
                self.flipped.insert(face, flip);
                flip
            }
            None => match self.flipped.get(&face) {
                Some(f) => *f,
                None => {
                    // Not known yet: like the triangle before.
                    if !leaf {
                        self.flipped.insert(face, inherited);
                        self.guessed.push(face);
                    }
                    inherited
                }
            },
        };
        if !trial && std::env::var_os("PRC_TRACE").is_some() {
            eprintln!("t{index} {tri:?} st={flags} face={face} stored={stored:?} flip={flip} inherited={inherited} faults={} ambiguous={}", self.faults, self.ambiguous(tri));
        }
        self.cur = Some((tri, flip));
        if trial || leaf || !self.ambiguous(tri) || std::env::var_os("PRC_NOAMB").is_some() {
            return Ok(());
        }
        // A triangle without area: left and right as the face has them, or
        // traded?
        let keep = self.trial(tri, None, flip);
        let other = if keep == 0 { usize::MAX } else { self.trial(tri, None, !flip) };
        self.cur = Some((tri, if other < keep { !flip } else { flip }));
        Ok(())
    }
}

/// Points (without the origin) and triangles in the order they are stored,
/// and the number of irregular edges met.
pub(crate) fn decode_raw(t: &PRC_TYPE_TESS_3D_Compressed) -> Result<(Vec<P>, Vec<[u32; 3]>, usize), String> {
    let n = t.triangle_face_array.a.len();
    if n > MAX_TRIANGLES {
        return Err("too many triangles".into());
    }
    if t.edge_status_array.a.len() < n {
        return Err("edge status array too short".into());
    }
    let tolerance = t.tolerance.value;
    if !(tolerance.is_finite() && tolerance > 0.0) {
        return Err("invalid tolerance".into());
    }
    let mut r = Decoder {
        points: &t.point_array.a,
        is_ref: &t.point_is_reference_array.a,
        refs: &t.point_reference_array.a,
        status: &t.edge_status_array.a,
        faces: &t.triangle_face_array.a,
        total: n,
        tolerance: if std::env::var_os("PRC_F32TOL").is_some() { tolerance as f32 as f64 } else { tolerance },
        f32pos: std::env::var_os("PRC_F32POS").is_some(),
        pi: 0,
        fi: 0,
        ri: 0,
        pos: Vec::with_capacity(t.point_array.a.len() / 3),
        tris: Vec::with_capacity(n),
        stack: Vec::new(),
        edges: HashSet::with_capacity(n * 3),
        added: Vec::new(),
        flipped: HashMap::new(),
        guessed: Vec::new(),
        normals: Normals {
            bits: t.normal_binary_data.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]),
            at: 0,
            planar: t.is_face_planar.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]),
            reversed: t.normal_is_reversed.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]),
            seen: Vec::new(),
            several: Vec::new(),
            stored: Vec::new(),
            planar_done: HashSet::new(),
            base: std::env::var_os("PRC_BASE").is_some(),
            broken: false,
            single_again: std::env::var_os("PRC_SINGLE").is_some(),
            width_mode: std::env::var("PRC_W").ok().and_then(|s| s.parse().ok()).unwrap_or(4),
            planar_mode: std::env::var("PRC_PLANAR").ok().and_then(|s| s.parse().ok()).unwrap_or(0),
            count: 0,
            visits: Vec::new(),
            owners: Vec::new(),
            face_normal: HashMap::new(),
            msb: std::env::var_os("PRC_MSB").is_some(),
            use_hints: std::env::var_os("PRC_NOHINT").is_none(),
            bad_refs: 0,
            far_refs: 0,
            table: std::env::var("PRC_WT").ok().map(|s| s.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default(),
            hint_min: std::env::var("PRC_HT").ok().and_then(|s| s.parse().ok()).unwrap_or(1e-6),
            all_refs: 0,
            neg_refs: 0,
        },
        faults: 0,
        cur: None,
    };
    while r.tris.len() < n {
        r.step(false)?;
        // Nothing to undo outside a trial.
        r.added.clear();
        r.guessed.clear();
    }
    DEBUG.with(|d| d.set((r.normals.at, r.normals.bits.len(), r.normals.count * 2, t.normal_angle_array.as_ref().map(|a| a.a.len()).unwrap_or(0), r.normals.broken)));
    DEBUG2.with(|d| d.set((r.normals.bad_refs, r.normals.far_refs)));
    DEBUG3.with(|d| d.set((r.normals.all_refs, r.normals.neg_refs)));
    Ok((r.pos, r.tris, r.faults))
}

thread_local! {
    pub(crate) static DEBUG3: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    pub(crate) static DEBUG2: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    pub(crate) static EVENTS: std::cell::RefCell<Vec<(u32, [u8; 7], [u8; 7])>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Experiment: forced widths per reference event, and the events met (stored, visits).
    pub(crate) static FORCED: std::cell::RefCell<(Vec<u32>, Vec<(u32, u32)>, bool)> = const { std::cell::RefCell::new((Vec::new(), Vec::new(), false)) };
    /// Experiment: (bits read, bits there, angles expected, angles there, ran out).
    pub(crate) static DEBUG: std::cell::Cell<(usize, usize, usize, usize, bool)> = const { std::cell::Cell::new((0, 0, 0, 0, false)) };
}

pub(crate) fn decode(t: &PRC_TYPE_TESS_3D_Compressed) -> Result<RawMesh, String> {
    let faces = &t.triangle_face_array.a;
    let (pos, tris, faults) = decode_raw(t)?;

    // Points are stored relative to the origin of the tessellation.
    let origin: P = match &t.origin_array {
        Some(o) => [o[0].value as f64, o[1].value as f64, o[2].value as f64],
        None => [0.0; 3],
    };
    let origin = if origin.iter().all(|v| v.is_finite()) { origin } else { [0.0; 3] };

    // Style per face: one entry when a face is met first, or one per
    // triangle for a face with several styles (7.8.9.6).
    let styles = &t.line_attribute_array.a;
    let multiple = t.is_multiple_line_attribute_on_face.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]);
    let mut face_style: HashMap<i32, Option<u32>> = HashMap::new();
    let mut si = 0usize;
    let next_style = |si: &mut usize| -> Option<u32> {
        let v = *styles.get(*si)?;
        *si += 1;
        // Stored as index + 1; 0 = none.
        u32::try_from(v).ok()?.checked_sub(1)
    };
    let reversed = t.normal_is_reversed.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]);

    let mut mesh = RawMesh {
        positions: pos.iter().map(|p| [(p[0] + origin[0]) as f32, (p[1] + origin[1]) as f32, (p[2] + origin[2]) as f32]).collect(),
        crease_angle: t.crease_angle.as_ref().map(|c| c.value as f32).filter(|c| c.is_finite() && *c > 0.0 && *c < std::f32::consts::PI).unwrap_or(0.6),
        ..Default::default()
    };
    for (i, tri) in tris.iter().enumerate() {
        let face = faces[i];
        let style = if usize::try_from(face).ok().and_then(|f| multiple.get(f)).copied().unwrap_or(false) {
            next_style(&mut si)
        } else {
            *face_style.entry(face).or_insert_with(|| next_style(&mut si))
        };
        let mut p = *tri;
        if reversed.get(i).copied().unwrap_or(false) {
            p.swap(1, 2);
        }
        if p[0] != p[1] && p[1] != p[2] && p[0] != p[2] {
            mesh.tris.push(Tri { p, n: None, style });
        }
    }
    if faults > 0 {
        mesh.notes.push(format!("compressed mesh with {faults} irregular edges"));
    }
    Ok(mesh)
}
