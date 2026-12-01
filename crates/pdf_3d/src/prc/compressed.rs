//! Decoder for highly compressed tessellation (`PRC_TYPE_TESS_3D_Compressed`,
//! PRC WD 7.8.9): rebuilds points and triangles. Normals are computed from
//! the result (crease angle) instead of being decoded.
//!
//! The writer walked the mesh from triangle to triangle over shared edges.
//! The first triangle of a connected piece stores its three points; every
//! further triangle stores only its third point, either as a reference to an
//! existing point or as three small integers: its offset, in units of the
//! tolerance, in a coordinate system spanned by the triangle it was reached
//! from. Two flags per triangle say whether it has an untreated left and/or
//! right neighbour; the walk goes left first and keeps the right neighbour on
//! a stack.
//!
//! Sources: ISO/TC171/SC2 N570 (PRC working draft) 7.8.9 and the
//! description in US patent 8,207,965 (Adobe; listed as expired by Google
//! Patents). Written from those texts. What they leave open was settled on
//! real files and is noted where it is used:
//!
//! - Local system for a new point: origin in the middle of the shared edge,
//!   X from the newer to the older of its points, Z = X × (third point of
//!   the triangle reached from − origin), Y = Z × X (towards that point).
//! - "Left" and "right" refer to the triangle's winding: for a triangle
//!   wound `(a, b, c)` around its normal and entered over `a`–`b`, the left
//!   neighbour shares `b`–`c`, the right one `a`–`c`.
//! - The winding that decides left and right is the winding of the
//!   surface, carried from triangle to triangle. A triangle without area
//!   is the exception: the writer took its winding from a normal that is
//!   only rounding noise, so either way is possible; the decoder tries both
//!   and keeps the one under which the following triangles fit (see
//!   [`Decoder::decide`]).
//! - Meshes without normals (`must_recalculate_normals`) store the winding
//!   of every triangle in `normal_is_reversed`.
//! - Normal bit field (needed to stay in step and to check the result):
//!   per triangle the corners in the order older edge point, newer edge
//!   point, third point; a point met first stores "has several normals";
//!   a point without a normal yet, or with several that stores a new one,
//!   stores "reversed", "x reversed", "y reversed" (and two angles); a
//!   point with several normals first stores "is a reference" and then the
//!   index in `bits(n − 1)` bits (`GetNumberOfBitsUsedToStoreUnsignedInteger`
//!   of the draft, n = normals stored so far); a point with a single
//!   normal stores nothing more. A planar face stores one normal, at the
//!   first corner of its first triangle; its other corners store nothing.

use std::collections::HashMap;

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

/// `Unitize` of the draft's annex: the length is taken in single precision
/// and a vector shorter than FLT_EPSILON has no direction. The writer built
/// its local systems with it.
fn unitize(a: P) -> Option<P> {
    let l = (dot(a, a) as f32 as f64).sqrt();
    (l >= f32::EPSILON as f64 && l.is_finite()).then(|| [a[0] / l, a[1] / l, a[2] / l])
}

/// Y and Z for a unit X when the triangle gives none (`MakeOrthoRep` of the
/// draft's annex).
fn make_ortho_rep(x: P) -> (P, P) {
    let z = unitize(cross(x, [0.0, 1.0, 0.0])).or_else(|| unitize(cross(x, [1.0, 0.0, 0.0]))).unwrap_or([0.0, 0.0, 1.0]);
    let y = unitize(cross(z, x)).unwrap_or([0.0, 1.0, 0.0]);
    (y, z)
}

/// Position of a point stored as offset `d` across the edge `p`–`q` of a
/// triangle whose third point is `o` (7.8.9.2).
fn across(pos: &[P], p: u32, q: u32, o: u32, d: P) -> P {
    if F32POS.with(|f| f.get()) {
        return across32(pos, p, q, o, d);
    }
    let (vp, vq, vo) = (pos[p as usize], pos[q as usize], pos[o as usize]);
    let origin = [(vp[0] + vq[0]) * 0.5, (vp[1] + vq[1]) * 0.5, (vp[2] + vq[2]) * 0.5];
    let (older, newer) = match XMODE.with(|m| m.get()) {
        1 => (vp, vq),
        2 => (vq, vp),
        _ => if p < q { (vp, vq) } else { (vq, vp) },
    };
    let Some(x) = unitize(sub(older, newer)) else {
        // An edge without length: no direction to work with.
        return [origin[0] + d[0], origin[1] + d[1], origin[2] + d[2]];
    };
    let (y, z) = match unitize(cross(x, sub(vo, origin))).and_then(|z| Some((unitize(cross(z, x))?, z))) {
        Some(yz) => yz,
        None => {
            ORTHOCOUNT.with(|c| c.set(c.get() + 1));
            let (y, z) = make_ortho_rep(x);
            if ORTHO2.with(|f| f.get()) { ([-y[0], -y[1], -y[2]], [-z[0], -z[1], -z[2]]) } else { (y, z) }
        }
    };
    [
        origin[0] + d[0] * x[0] + d[1] * y[0] + d[2] * z[0],
        origin[1] + d[0] * x[1] + d[1] * y[1] + d[2] * z[1],
        origin[2] + d[0] * x[2] + d[1] * y[2] + d[2] * z[2],
    ]
}

fn across32(pos: &[P], p: u32, q: u32, o: u32, d: P) -> P {
    type Q = [f32; 3];
    let c = |a: P| -> Q { [a[0] as f32, a[1] as f32, a[2] as f32] };
    let sub = |a: Q, b: Q| -> Q { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] };
    let cross = |a: Q, b: Q| -> Q { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] };
    let unit = |a: Q| -> Option<Q> { let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt(); (l >= f32::EPSILON).then(|| [a[0] / l, a[1] / l, a[2] / l]) };
    let (vp, vq, vo) = (c(pos[p as usize]), c(pos[q as usize]), c(pos[o as usize]));
    let origin = [(vp[0] + vq[0]) * 0.5, (vp[1] + vq[1]) * 0.5, (vp[2] + vq[2]) * 0.5];
    let (older, newer) = if p < q { (vp, vq) } else { (vq, vp) };
    let d = [d[0] as f32, d[1] as f32, d[2] as f32];
    let Some(x) = unit(sub(older, newer)) else { return [(origin[0] + d[0]) as f64, (origin[1] + d[1]) as f64, (origin[2] + d[2]) as f64] };
    let (y, z) = match unit(cross(x, sub(vo, origin))).and_then(|z| Some((unit(cross(z, x))?, z))) { Some(yz) => yz, None => { let (y, z) = make_ortho_rep([x[0] as f64, x[1] as f64, x[2] as f64]); (c(y), c(z)) } };
    [
        (origin[0] + d[0] * x[0] + d[1] * y[0] + d[2] * z[0]) as f64,
        (origin[1] + d[0] * x[1] + d[1] * y[1] + d[2] * z[1]) as f64,
        (origin[2] + d[0] * x[2] + d[1] * y[2] + d[2] * z[2]) as f64,
    ]
}

/// `GetNumberOfBitsUsedToStoreUnsignedInteger` of the draft.
fn bits_for(value: u32) -> u32 {
    let (mut bits, mut limit) = (1u32, 1u64);
    while u64::from(value) > limit {
        limit *= 2;
        bits += 1;
    }
    bits
}

const HAS_RIGHT: i8 = 0x1;
const HAS_LEFT: i8 = 0x2;

/// A triangle whose sine of the corner at its older edge point is below
/// this has no reliable winding of its own (see [`Decoder::decide`]).
const FLAT_SINE: f64 = 1e-4;

/// Triangles decoded ahead to settle the winding of a triangle without
/// area.
const LOOKAHEAD: usize = 48;

/// Weights of the signs of a wrong turn, used to compare readings.
const FAULT_SELF: usize = 20;
const FAULT_INDEX: usize = 5;
const FAULT_BITS: usize = 50;
const FAULT_PLANE: usize = 2;
const FAULT_WINDING: usize = 1;
const FAULT_FOLD: usize = 1;
const FAULT_ERROR: usize = 1000;

/// A decoded triangle: `s` wound like the surface, `c` wound as the writer
/// walked on from it (they differ only for triangles without area).
#[derive(Clone, Copy, Debug)]
struct Node {
    s: [u32; 3],
    c: [u32; 3],
    face: i32,
}

/// Normal state of a point: bit 31 met before, bit 30 has several normals,
/// the rest the number of normals stored.
const SEEN: u32 = 1 << 31;
const SEVERAL: u32 = 1 << 30;
const COUNT: u32 = SEVERAL - 1;

/// What a trial changed, to undo it.
#[derive(Default)]
struct Journal {
    on: bool,
    /// Points whose normal state changed: (point, old state).
    point_state: Vec<(u32, u32)>,
    /// Stack: entries popped (in order) and number pushed.
    popped: Vec<Node>,
    pushed: usize,
    /// Pending right edges: (key, old value).
    pending: Vec<(u64, Option<u32>)>,
    /// Planar faces changed: (face, old entry).
    planes: Vec<(i32, Option<Option<P>>)>,
}

struct Checkpoint {
    pi: usize,
    fi: usize,
    ri: usize,
    bi: usize,
    points: usize,
    tris: usize,
    stack: usize,
    faults: usize,
    agree: usize,
    disagree: usize,
    broken: bool,
    cur: Option<Node>,
}

struct Decoder<'a> {
    t: &'a PRC_TYPE_TESS_3D_Compressed,
    points: &'a [i32],
    is_ref: &'a [bool],
    refs: &'a [i32],
    status: &'a [i8],
    faces: &'a [i32],
    planar: &'a [bool],
    normal_bits: &'a [bool],
    /// Winding per triangle for meshes without normals.
    reversed: &'a [bool],
    tolerance: f64,
    total: usize,
    // Cursors into the arrays above.
    pi: usize,
    fi: usize,
    ri: usize,
    bi: usize,
    pos: Vec<P>,
    /// Triangles wound like the surface, in stored order.
    tris: Vec<[u32; 3]>,
    state: Vec<u32>,
    stack: Vec<Node>,
    /// Right edges of the triangles on the stack, by edge key: how many
    /// entries wait for it (low bits) and whether a triangle has reached it
    /// another way (bit 31).
    pending: HashMap<u64, u32>,
    /// Planar faces met so far (their normal bits are read) and their
    /// normal, wound like the surface, once a triangle with area gave one.
    planes: HashMap<i32, Option<P>>,
    cur: Option<Node>,
    /// Weighted signs of a wrong turn (see the `FAULT_` constants).
    faults: usize,
    /// Triangles with area whose stored normal agrees / disagrees with the
    /// winding carried over. A file is consistent either way (some writers
    /// wind against their normals); a mix is a sign of a wrong turn.
    agree: usize,
    disagree: usize,
    /// The normal bit field ran out.
    broken: bool,
    journal: Journal,
    /// Triangles whose winding was settled by trying both.
    pub decided: usize,
    /// Dev aid: triangle range to describe on stderr.
    trace: Option<(usize, usize)>,
}

const TAKEN: u32 = 1 << 31;

fn edge_key(a: u32, b: u32) -> u64 {
    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
    (u64::from(hi) << 32) | u64::from(lo)
}

impl Decoder<'_> {
    fn checkpoint(&mut self) -> Checkpoint {
        self.journal = Journal { on: true, ..Default::default() };
        Checkpoint {
            pi: self.pi,
            fi: self.fi,
            ri: self.ri,
            bi: self.bi,
            points: self.pos.len(),
            tris: self.tris.len(),
            stack: self.stack.len(),
            faults: self.faults,
            agree: self.agree,
            disagree: self.disagree,
            broken: self.broken,
            cur: self.cur,
        }
    }

    fn restore(&mut self, c: Checkpoint) {
        let j = std::mem::take(&mut self.journal);
        for (k, old) in j.pending.into_iter().rev() {
            match old {
                Some(v) => {
                    self.pending.insert(k, v);
                }
                None => {
                    self.pending.remove(&k);
                }
            }
        }
        for (f, old) in j.planes.into_iter().rev() {
            match old {
                Some(v) => {
                    self.planes.insert(f, v);
                }
                None => {
                    self.planes.remove(&f);
                }
            }
        }
        for (v, old) in j.point_state.into_iter().rev() {
            if let Some(s) = self.state.get_mut(v as usize) {
                *s = old;
            }
        }
        self.stack.truncate(self.stack.len() - j.pushed);
        self.stack.extend(j.popped.into_iter().rev());
        debug_assert_eq!(self.stack.len(), c.stack);
        self.pi = c.pi;
        self.fi = c.fi;
        self.ri = c.ri;
        self.bi = c.bi;
        self.pos.truncate(c.points);
        self.state.truncate(c.points);
        self.tris.truncate(c.tris);
        self.faults = c.faults;
        self.agree = c.agree;
        self.disagree = c.disagree;
        self.broken = c.broken;
        self.cur = c.cur;
    }

    fn set_state(&mut self, v: u32, new: u32) {
        let old = std::mem::replace(&mut self.state[v as usize], new);
        if self.journal.on {
            self.journal.point_state.push((v, old));
        }
    }

    fn push(&mut self, n: Node) {
        let [a, _, c] = n.c;
        let k = edge_key(a, c);
        let old = self.pending.get(&k).copied();
        if self.journal.on {
            self.journal.pending.push((k, old));
            self.journal.pushed += 1;
        }
        self.pending.insert(k, old.map_or(1, |v| (v & !TAKEN) + 1 | (v & TAKEN)));
        self.stack.push(n);
    }

    fn pop(&mut self) -> Option<(Node, bool)> {
        let n = self.stack.pop()?;
        if self.journal.on {
            if self.journal.pushed > 0 {
                // Popping an entry pushed in this trial: it is simply gone.
                self.journal.pushed -= 1;
            } else {
                self.journal.popped.push(n);
            }
        }
        let [a, _, c] = n.c;
        let k = edge_key(a, c);
        let old = self.pending.get(&k).copied();
        let taken = old.is_some_and(|v| v & TAKEN != 0);
        if self.journal.on {
            self.journal.pending.push((k, old));
        }
        match old {
            Some(v) if (v & !TAKEN) > 1 => {
                self.pending.insert(k, v - 1);
            }
            _ => {
                self.pending.remove(&k);
            }
        }
        Some((n, taken))
    }

    /// Marks the edges of a new triangle as reached.
    fn reach(&mut self, tri: [u32; 3]) {
        if self.pending.is_empty() {
            return;
        }
        for k in 0..3 {
            let key = edge_key(tri[k], tri[(k + 1) % 3]);
            if let Some(v) = self.pending.get(&key).copied() {
                if v & TAKEN == 0 {
                    if self.journal.on {
                        self.journal.pending.push((key, Some(v)));
                    }
                    self.pending.insert(key, v | TAKEN);
                }
            }
        }
    }

    fn bit(&mut self) -> bool {
        match self.normal_bits.get(self.bi) {
            Some(b) => {
                self.bi += 1;
                *b
            }
            None => {
                if !self.broken {
                    self.broken = true;
                    self.faults += FAULT_BITS;
                }
                false
            }
        }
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
            let p = self.points.get(self.pi..self.pi + 3).ok_or("point array ends early")?;
            self.pi += 3;
            let d = [p[0] as f64 * self.tolerance, p[1] as f64 * self.tolerance, p[2] as f64 * self.tolerance];
            let q = place(&self.pos, d);
            let q = if POS32.with(|f| f.get()) { q.map(|v| v as f32 as f64) } else { q };
            if !q.iter().all(|v| v.is_finite()) {
                return Err("point out of range".into());
            }
            self.pos.push(q);
            self.state.push(0);
            Ok(self.pos.len() as u32 - 1)
        }
    }

    /// Whether the next point is a reference to `p` or `q`.
    fn next_ref_on_edge(&self, p: u32, q: u32) -> bool {
        if !self.is_ref.get(self.fi).copied().unwrap_or(false) {
            return false;
        }
        match self.refs.get(self.ri) {
            Some(&r) => r == p as i32 || r == q as i32,
            None => false,
        }
    }

    fn is_planar(&self, face: i32) -> bool {
        usize::try_from(face).ok().and_then(|f| self.planar.get(f)).copied().unwrap_or(false)
    }

    /// Reads the normal bits of a triangle with corners `f` (older edge
    /// point), `s` (newer edge point), `t`; returns the "reversed" bit of
    /// the first normal stored, if any.
    fn normals(&mut self, face: i32, corners: [u32; 3]) -> Option<bool> {
        if self.normal_bits.is_empty() {
            return None;
        }
        let planar = self.is_planar(face);
        if planar {
            if self.planes.contains_key(&face) {
                return None;
            }
            self.set_plane(face, None);
        }
        let mut reversed = None;
        for v in corners {
            let mut st = self.state[v as usize];
            if st & SEEN == 0 {
                st |= SEEN;
                if self.bit() {
                    st |= SEVERAL;
                }
            }
            let n = st & COUNT;
            let stores = if n == 0 {
                true
            } else if st & SEVERAL == 0 {
                false
            } else if self.bit() {
                // A reference to one of the n normals of the point.
                let mut index = 0u32;
                for i in 0..bits_for(n - 1) {
                    index |= u32::from(self.bit()) << i.min(31);
                }
                if index >= n {
                    self.faults += FAULT_INDEX;
                }
                false
            } else {
                true
            };
            if stores {
                let r = self.bit();
                self.bit();
                self.bit();
                reversed.get_or_insert(r);
                st = (st & !COUNT) | ((n + 1).min(COUNT));
            }
            if st != self.state[v as usize] {
                self.set_state(v, st);
            }
            if planar {
                break;
            }
        }
        reversed
    }

    fn set_plane(&mut self, face: i32, normal: Option<P>) {
        let old = self.planes.insert(face, normal);
        if self.journal.on {
            self.journal.planes.push((face, old));
        }
    }

    fn sine(&self, tri: [u32; 3]) -> f64 {
        let [a, b, c] = tri.map(|i| self.pos[i as usize]);
        let (u, w) = (sub(b, a), sub(c, a));
        let n = cross(u, w);
        let d = dot(u, u) * dot(w, w);
        if d > 0.0 { (dot(n, n) / d).sqrt() } else { 0.0 }
    }

    /// Unit normal of a triangle wound as given, if it has one.
    fn normal_of(&self, tri: [u32; 3]) -> Option<P> {
        let [a, b, c] = tri.map(|i| self.pos[i as usize]);
        let n = cross(sub(b, a), sub(c, a));
        let l = dot(n, n).sqrt();
        (l > 0.0 && l.is_finite()).then(|| [n[0] / l, n[1] / l, n[2] / l])
    }

    /// Decodes one more triangle; in a trial (`trial`), triangles without
    /// area keep the surface's winding instead of being tried both ways.
    fn step(&mut self, trial: bool) -> Result<(), String> {
        let index = self.tris.len();
        // Where the next triangle is entered: the shared edge, the third
        // point of the triangle it is reached from, and that triangle.
        let mut entry = None;
        if let Some(cur) = self.cur {
            let flags = self.status[index - 1];
            let [a, b, c] = cur.c;
            if flags & HAS_LEFT != 0 {
                if flags & HAS_RIGHT != 0 {
                    self.push(cur);
                }
                entry = Some((b, c, a, cur));
                // A point already on the edge cannot be the third one: the
                // triangle is walked the other way (around duplicated or
                // non-manifold triangles the surface's winding does not
                // tell).
                if self.next_ref_on_edge(b, c) && !self.next_ref_on_edge(a, c) {
                    let other = Node { s: cur.s, c: [b, a, c], face: cur.face };
                    if flags & HAS_RIGHT != 0 {
                        self.pop();
                        self.push(other);
                    }
                    entry = Some((a, c, b, other));
                    self.cur = Some(other);
                }
            } else if flags & HAS_RIGHT != 0 {
                entry = Some((a, c, b, cur));
                if self.next_ref_on_edge(a, c) && !self.next_ref_on_edge(b, c) {
                    let other = Node { s: cur.s, c: [b, a, c], face: cur.face };
                    entry = Some((b, c, a, other));
                    self.cur = Some(other);
                }
            } else {
                // Back to the last triangle that waits for its right
                // neighbour; one whose neighbour was reached another way in
                // the meantime is done.
                while let Some((n, taken)) = self.pop() {
                    if !taken {
                        let [a, b, c] = n.c;
                        entry = Some((a, c, b, n));
                        break;
                    }
                }
            }
        }
        let face = self.faces[index];
        let s = match entry {
            None => {
                // First triangle of a connected piece: a point, the next
                // relative to it, the third relative to the middle of the
                // two.
                let v0 = self.point(|_, d| d)?;
                let v1 = self.point(|pos, d| {
                    let a = pos[v0 as usize];
                    [a[0] + d[0], a[1] + d[1], a[2] + d[2]]
                })?;
                let v2 = self.point(|pos, d| {
                    let (a, b) = (pos[v0 as usize], pos[v1 as usize]);
                    [(a[0] + b[0]) * 0.5 + d[0], (a[1] + b[1]) * 0.5 + d[1], (a[2] + b[2]) * 0.5 + d[2]]
                })?;
                [v0, v1, v2]
            }
            Some((p, q, o, from)) => {
                let (pi0, fi0) = (self.pi, self.fi);
                let d = self.point(|pos, off| across(pos, p, q, o, off))?;
                if !trial && self.pi > pi0 && from.face == face && self.is_planar(face) && PLANEV.with(|v| v.get()) {
                    if let Some(Some(n)) = self.planes.get(&face).copied() {
                        let base = self.pos[from.s[0] as usize];
                        let dist = dot(sub(self.pos[d as usize], base), n).abs() / self.tolerance;
                        let pd = from.s.iter().map(|&v| dot(sub(self.pos[v as usize], base), n).abs() / self.tolerance).fold(0.0, f64::max);
                        if dist > 3.0 && pd < 2.0 {
                            let (vp, vq, vo) = (self.pos[p as usize], self.pos[q as usize], self.pos[o as usize]);
                            let x = sub(vp, vq);
                            let w = sub(vo, [(vp[0] + vq[0]) * 0.5, (vp[1] + vq[1]) * 0.5, (vp[2] + vq[2]) * 0.5]);
                            let sn = (dot(cross(x, w), cross(x, w)) / (dot(x, x) * dot(w, w))).sqrt();
                            eprintln!("PLANEOFF t{index} face {face} dist {dist:.1} parent-dist {pd:.1} frame-sine {sn:.3} edge-len {:.1} off {:?}", dot(x, x).sqrt() / self.tolerance, &self.points[pi0..pi0 + 3]);
                        }
                    }
                }
                if !trial && self.pi > pi0 && from.face == face && self.is_planar(face) {
                    let z = self.points[pi0 + 2].unsigned_abs() as usize;
                    let (vp, vq, vo) = (self.pos[p as usize], self.pos[q as usize], self.pos[o as usize]);
                    let x = sub(vp, vq);
                    let w = sub(vo, [(vp[0] + vq[0]) * 0.5, (vp[1] + vq[1]) * 0.5, (vp[2] + vq[2]) * 0.5]);
                    let sn = (dot(cross(x, w), cross(x, w)) / (dot(x, x) * dot(w, w))).sqrt();
                    let b = if sn < 0.05 { 0 } else if sn < 0.2 { 1 } else if sn < 0.5 { 2 } else { 3 };
                    ZSTAT.with(|zz| zz.borrow_mut()[b][z.min(4)] += 1);
                    let _ = fi0;
                }
                if d == p || d == q || d == o {
                    self.faults += FAULT_SELF;
                }
                // Wound like the surface: the shared edge runs the other way
                // than in the triangle it was reached from.
                let fs = from.s;
                let forward = (0..3).any(|k| fs[k] == p && fs[(k + 1) % 3] == q);
                if forward { [q, p, d] } else { [p, q, d] }
            }
        };
        let [a, b, t] = s;
        let (f, sp) = (a.min(b), a.max(b));
        // Winding relative to (older edge point, newer edge point, third).
        let surface_rev = a > b;
        let stored = if self.reversed.is_empty() {
            self.normals(face, [f, sp, t])
        } else {
            // Stored the other way round than the bit of a normal.
            self.reversed.get(index).map(|r| !*r)
        };
        let flat = self.sine([f, sp, t]) < FLAT_SINE;
        let mut srev = surface_rev;
        if !self.reversed.is_empty() {
            // Meshes without normals: the file gives the winding.
            srev = stored.unwrap_or(surface_rev);
        } else if entry.is_none() {
            // A new piece takes its winding from its normal, or from the
            // plane of its face.
            if let Some(r) = stored {
                srev = r;
            } else if let (Some(Some(n)), Some(g)) = (self.planes.get(&face).copied(), self.normal_of([f, sp, t])) {
                let d = dot(n, g);
                if d.abs() > 0.5 {
                    srev = d < 0.0;
                }
            }
        } else if !flat {
            if let Some(r) = stored {
                if r == surface_rev {
                    self.agree += 1;
                } else {
                    self.disagree += 1;
                }
            }
        }
        let s = if srev { [sp, f, t] } else { [f, sp, t] };
        // A triangle folded back onto the one it was reached from.
        if let Some((_, _, _, from)) = entry {
            if !flat && self.sine(from.s) >= FLAT_SINE {
                if let (Some(a), Some(b)) = (self.normal_of(from.s), self.normal_of(s)) {
                    if dot(a, b) < -0.7 {
                        self.faults += FAULT_FOLD;
                    }
                }
            }
        }
        // Planar faces: every triangle in the plane of the first one.
        if self.is_planar(face) && !flat {
            if let Some(g) = self.normal_of(s) {
                match self.planes.get(&face).copied() {
                    Some(Some(n)) => {
                        let d = dot(n, g);
                        if d.abs() < 0.9 {
                            self.faults += FAULT_PLANE;
                        } else if d < 0.0 && self.reversed.is_empty() {
                            self.faults += FAULT_WINDING;
                        }
                    }
                    _ => self.set_plane(face, Some(g)),
                }
            }
        }
        if !trial && self.trace.is_some_and(|(lo, hi)| index >= lo && index <= hi) {
            let pl = self.is_planar(face);
            let pn = self.planes.get(&face).copied().flatten();
            let g = self.normal_of(s);
            eprintln!(
                "t{index} st={} face {face}{} entry {:?} S {:?} stored {:?} sin {:.1e} plane-dot {} faults {}",
                self.status[index],
                if pl { "P" } else { "" },
                entry.map(|e| (e.0, e.1, e.2)),
                s,
                stored,
                self.sine([f, sp, t]),
                match (pn, g) { (Some(n), Some(g)) => format!("{:.3}", dot(n, g)), _ => "-".into() },
                self.faults
            );
        }
        self.reach(s);
        self.tris.push(s);
        let node = Node { s, c: s, face };
        self.cur = Some(node);
        let flags = self.status[index];
        let leaf = flags & (HAS_LEFT | HAS_RIGHT) == 0 || self.tris.len() >= self.total;
        if !leaf && !trial && self.reversed.is_empty() {
            if entry.is_none() {
                self.decide_start(node);
            } else if flat {
                self.decide(node);
            }
        }
        if !trial && FORCE.with(|f| f.borrow().contains(&index)) {
            let [a, b, c] = self.cur.map(|n| n.c).unwrap_or(s);
            self.cur = Some(Node { s, c: [b, a, c], face });
        }
        Ok(())
    }

    /// Settles the winding the writer walked on with from a triangle without
    /// area: its own reading, or the opposite. Both are tried for a stretch
    /// of triangles; the one with fewer signs of a wrong turn wins, the
    /// surface's winding on a tie.
    fn decide(&mut self, node: Node) {
        let [a, b, c] = node.s;
        let other = Node { s: node.s, c: [b, a, c], face: node.face };
        let keep = self.trial(node);
        if keep == 0 {
            return;
        }
        let flip = self.trial(other);
        self.decided += 1;
        if self.trace.is_some_and(|(lo, hi)| self.tris.len() > lo && self.tris.len() <= hi + 1) {
            eprintln!("  decide t{}: keep {keep} flip {flip}", self.tris.len() - 1);
        }
        if flip < keep {
            self.cur = Some(other);
        }
    }

    /// Settles the winding of the first triangle of a connected piece. Its
    /// normal gives the winding of most files, but some writers wind
    /// against their normals; both are tried as in [`Decoder::decide`].
    fn decide_start(&mut self, node: Node) {
        let [a, b, c] = node.s;
        let other = Node { s: [b, a, c], c: [b, a, c], face: node.face };
        let keep = self.trial(node);
        if keep == 0 {
            return;
        }
        // The plane of the face, if this triangle gave it, turns along.
        let plane = self.planes.get(&node.face).copied();
        let mine = self.normal_of(node.s);
        let turned = matches!((plane, mine), (Some(Some(p)), Some(m)) if p == m);
        if turned {
            self.planes.insert(node.face, self.normal_of(other.s));
        }
        let flip = self.trial(other);
        self.decided += 1;
        if self.trace.is_some_and(|(lo, hi)| self.tris.len() > lo && self.tris.len() <= hi + 1) {
            eprintln!("  start t{}: keep {keep} flip {flip}", self.tris.len() - 1);
        }
        if flip < keep {
            self.cur = Some(other);
            if let Some(t) = self.tris.last_mut() {
                *t = other.s;
            }
        } else if turned {
            self.planes.insert(node.face, mine);
        }
    }

    fn trial(&mut self, node: Node) -> usize {
        let mark = self.checkpoint();
        self.cur = Some(node);
        let mut faults = 0;
        for _ in 0..LOOKAHEAD {
            if self.tris.len() >= self.total {
                break;
            }
            if self.step(true).is_err() {
                faults += FAULT_ERROR;
                break;
            }
        }
        faults += self.faults - mark.faults;
        faults += (self.agree - mark.agree).min(self.disagree - mark.disagree);
        self.restore(mark);
        faults
    }
}

/// The result of decoding: points (relative to the origin of the
/// tessellation), triangles in stored order wound like the surface, and
/// diagnostics.
pub(crate) struct Decoded {
    pub pos: Vec<P>,
    pub tris: Vec<[u32; 3]>,
    /// Weighted signs of a wrong turn met (0 for a clean decode).
    pub faults: usize,
    /// Normal bits read and present.
    pub bits: (usize, usize),
    /// Triangles without area whose winding was settled by trying both.
    pub decided: usize,
}

thread_local! {
    /// Dev aid, see [`super::debug_trace_compressed`].
    pub(crate) static TRACE: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
    pub(crate) static ZSTAT: std::cell::RefCell<[[usize; 5]; 4]> = const { std::cell::RefCell::new([[0; 5]; 4]) };
    pub(crate) static POS32: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static XMODE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    pub(crate) static PLANEV: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static ORTHOCOUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static ORTHO2: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static F32POS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Dev aid: triangles whose walking winding is flipped.
    pub(crate) static FORCE: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn decode_raw(t: &PRC_TYPE_TESS_3D_Compressed) -> Result<Decoded, String> {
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
    let reversed: &[bool] = if t.must_recalculate_normals.value {
        t.normal_is_reversed.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[])
    } else {
        &[]
    };
    let mut d = Decoder {
        t,
        points: &t.point_array.a,
        is_ref: &t.point_is_reference_array.a,
        refs: &t.point_reference_array.a,
        status: &t.edge_status_array.a,
        faces: &t.triangle_face_array.a,
        planar: t.is_face_planar.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]),
        normal_bits: if t.must_recalculate_normals.value { &[] } else { t.normal_binary_data.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]) },
        reversed,
        tolerance,
        total: n,
        pi: 0,
        fi: 0,
        ri: 0,
        bi: 0,
        pos: Vec::with_capacity(t.point_array.a.len() / 3),
        tris: Vec::with_capacity(n),
        state: Vec::with_capacity(t.point_array.a.len() / 3),
        stack: Vec::new(),
        pending: HashMap::new(),
        planes: HashMap::new(),
        cur: None,
        faults: 0,
        agree: 0,
        disagree: 0,
        broken: false,
        journal: Journal::default(),
        decided: 0,
        trace: TRACE.with(|t| t.get()),
    };
    let _ = d.t;
    while d.tris.len() < n {
        d.step(false)?;
    }
    // Wind like the normals of the file, so that computed normals face the
    // same way.
    if d.disagree > d.agree {
        for t in &mut d.tris {
            t.swap(0, 1);
        }
    }
    let faults = d.faults + d.agree.min(d.disagree);
    d.faults = faults;
    Ok(Decoded { faults: d.faults, bits: (d.bi, d.normal_bits.len()), decided: d.decided, pos: d.pos, tris: d.tris })
}

pub(crate) fn decode(t: &PRC_TYPE_TESS_3D_Compressed) -> Result<RawMesh, String> {
    let faces = &t.triangle_face_array.a;
    let raw = decode_raw(t)?;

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

    let mut mesh = RawMesh {
        positions: raw.pos.iter().map(|p| [(p[0] + origin[0]) as f32, (p[1] + origin[1]) as f32, (p[2] + origin[2]) as f32]).collect(),
        crease_angle: t.crease_angle.as_ref().map(|c| c.value as f32).filter(|c| c.is_finite() && *c > 0.0 && *c < std::f32::consts::PI).unwrap_or(0.6),
        ..Default::default()
    };
    for (i, p) in raw.tris.iter().enumerate() {
        let face = faces[i];
        let style = if usize::try_from(face).ok().and_then(|f| multiple.get(f)).copied().unwrap_or(false) {
            next_style(&mut si)
        } else {
            *face_style.entry(face).or_insert_with(|| next_style(&mut si))
        };
        if p[0] != p[1] && p[1] != p[2] && p[0] != p[2] {
            mesh.tris.push(Tri { p: *p, n: None, style });
        }
    }
    if raw.faults > 0 {
        mesh.notes.push(format!("compressed mesh decoded with irregularities (score {})", raw.faults));
    }
    Ok(mesh)
}
