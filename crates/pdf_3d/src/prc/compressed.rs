//! Decoder for highly compressed tessellation (`PRC_TYPE_TESS_3D_Compressed`,
//! PRC WD 7.8.9): rebuilds points and triangles. The stored normals are
//! decoded as far as the walk needs them (which way a triangle faces);
//! the normals of the mesh shown are computed from the result (crease
//! angle).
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
//! Sources: ISO/TC171/SC2 N570 (PRC working draft) 7.8.9 and annex, and the
//! description in US patent 8,207,965 (Adobe; listed as expired by Google
//! Patents). Written from those texts. What they leave open was settled on
//! sample files and is noted where it is used:
//!
//! - Local system for a new point: origin in the middle of the shared edge,
//!   X from the newer to the older of its points, Z = X × (third point of
//!   the triangle reached from − origin), Y = Z × X (towards that point).
//! - "Left" and "right" refer to the triangle's winding: for a triangle
//!   wound `(a, b, c)` and entered over `a`–`b`, the left neighbour shares
//!   `b`–`c`, the right one `a`–`c`.
//! - Left and right follow the normal of the source triangle (7.8.9.1), and
//!   that is what the "reversed" bit of a stored normal says: whether the
//!   triangle (older edge point, newer edge point, third point) is wound
//!   against its normal. A triangle that stores a normal is turned by that
//!   bit; some writers wind all their triangles against the normals, so
//!   both readings of the bit are tried per mesh. A triangle without a
//!   normal of its own takes the winding carried over the shared edge.
//!   Where the winding is open (triangles without area, a first triangle
//!   without a normal), the decoder tries both ways and keeps the one
//!   under which the following triangles fit (see [`Decoder::decide`]).
//! - Meshes without normals (`must_recalculate_normals`) store the winding
//!   of every triangle in `normal_is_reversed`.
//! - Normal bit field: per triangle the corners in the order older edge
//!   point, newer edge point, third point; a point met first stores "has
//!   several normals"; a point without a normal yet, or with several that
//!   stores a new one, stores "reversed", "x reversed", "y reversed" (and
//!   two angles); a point with several normals first stores "is a
//!   reference" and then the index in `bits(n − 1)` bits
//!   (`GetNumberOfBitsUsedToStoreUnsignedInteger` of the draft, n = normals
//!   stored so far); a point with a single normal stores nothing more. A
//!   planar face stores one normal, at the first corner of its first
//!   triangle; its other corners store nothing.
//! - A stored normal is two angles in a system of its triangle (7.8.9.4):
//!   X along an edge at the corner nearest to a right angle (second minus
//!   first point, third minus second, or first minus third), Z the normal
//!   of (older edge point, newer edge point, third point), turned over
//!   when "reversed" says so, Y = Z × X. The first angle is the azimuth
//!   from X, the second the elevation above the triangle's plane, both
//!   between 0 and a right angle in steps of 2^bits − 1; "x reversed" and
//!   "y reversed" give the quadrant. The parser hands the angles out
//!   sign-extended from their bit width.
//!
//! The writer rebuilds every point from the previous ones. Where a point
//! is placed across the edge of a thin triangle, a difference in the last
//! bit of the arithmetic grows from step to step, in some meshes by more
//! than sixteen orders of magnitude; such a mesh only comes out right with
//! the writer's arithmetic bit for bit, which the texts do not pin down
//! (the length of a vector is taken as the annex gives it, see
//! [`length`]). [`verify`] therefore decodes a mesh several times with
//! the sums rounded in different orders: a mesh whose points do not move
//! does not depend on those bits and is right, any other is not shown.
//! Measured on a model that exists with plain and with compressed
//! tessellation (`examples/prc_compare`).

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

/// `Unitize` of the draft's annex: the length is taken from the squared
/// length rounded to single precision, and a vector shorter than
/// FLT_EPSILON has no direction.
fn unitize(a: P) -> Option<P> {
    let l = length(a);
    (l >= f32::EPSILON as f64 && l.is_finite()).then(|| [a[0] / l, a[1] / l, a[2] / l])
}

/// `PrcPt::Length` of the draft's annex, step by step: the writer does not
/// call `sqrt` but runs Newton's iteration on the squared length rounded
/// to single precision, started from that value with its exponent halved,
/// until the value repeats (at most 100 steps, else there is no length).
/// The result differs from `sqrt` in the last bit for about one vector in
/// four, and the points of the following triangles are built on it.
fn length(a: P) -> f64 {
    let sum = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]) as f32;
    let squared = sum as f64;
    let mut bits = sum.to_bits();
    let exponent = (bits >> 23) & 0xff;
    if exponent > 127 {
        bits = (bits & !(0xff << 23)) | (((exponent - 127) / 2 + 127) << 23);
    }
    let mut x0 = f32::from_bits(bits) as f64;
    for _ in 0..100 {
        let xi = 0.5 * (x0 + squared / x0);
        if xi == x0 {
            return xi;
        }
        x0 = xi;
    }
    -1.0
}

/// Y and Z for a unit X when the triangle gives none (`MakeOrthoRep` of the
/// draft's annex).
fn make_ortho_rep(x: P) -> (P, P) {
    let z = unitize(cross(x, [0.0, 1.0, 0.0])).or_else(|| unitize(cross(x, [1.0, 0.0, 0.0]))).unwrap_or([0.0, 0.0, 1.0]);
    let y = unitize(cross(z, x)).unwrap_or([0.0, 1.0, 0.0]);
    (y, z)
}

/// Ways to round the sums of [`across`]: 0 is the reading of the draft,
/// the others give the same point but for the last bits (see [`verify`]).
const ROUNDINGS: u8 = 4;

/// Position of a point stored as offset `d` across the edge `p`–`q` of a
/// triangle whose third point is `o` (7.8.9.2).
fn across(pos: &[P], p: u32, q: u32, o: u32, d: P, rounding: u8) -> P {
    let (vp, vq, vo) = (pos[p as usize], pos[q as usize], pos[o as usize]);
    let (older, newer) = if p < q { (vp, vq) } else { (vq, vp) };
    let origin = if rounding == 3 {
        [older[0] + (newer[0] - older[0]) * 0.5, older[1] + (newer[1] - older[1]) * 0.5, older[2] + (newer[2] - older[2]) * 0.5]
    } else {
        [(vp[0] + vq[0]) * 0.5, (vp[1] + vq[1]) * 0.5, (vp[2] + vq[2]) * 0.5]
    };
    let Some(x) = unitize(sub(older, newer)) else {
        // An edge without length: no direction to work with.
        return [origin[0] + d[0], origin[1] + d[1], origin[2] + d[2]];
    };
    let (y, z) = match unitize(cross(x, sub(vo, origin))).and_then(|z| Some((unitize(cross(z, x))?, z))) {
        Some(yz) => yz,
        None => make_ortho_rep(x),
    };
    [0, 1, 2].map(|k| {
        let (tx, ty, tz) = (d[0] * x[k], d[1] * y[k], d[2] * z[k]);
        match rounding {
            1 | 3 => origin[k] + ((tx + ty) + tz),
            2 => ((origin[k] + tz) + ty) + tx,
            _ => ((origin[k] + tx) + ty) + tz,
        }
    })
}

/// A stored normal from its angles in the system of the triangle `f`,
/// `s`, `t` (older edge point, newer edge point, third point; see the
/// module text).
fn normal_from_angles([f, s, t]: [P; 3], reversed: bool, x_reversed: bool, y_reversed: bool, azimuth: f64, elevation: f64) -> Option<P> {
    let unit = |v: P| {
        let l = dot(v, v).sqrt();
        (l > 0.0 && l.is_finite()).then(|| [v[0] / l, v[1] / l, v[2] / l])
    };
    let neg = |v: P| [-v[0], -v[1], -v[2]];
    let (v1, v2, v3) = (unit(sub(s, f))?, unit(sub(t, f))?, unit(sub(t, s))?);
    // The corner nearest to a right angle: smallest |cos|.
    let (c1, c2, c3) = (dot(v1, v2).abs(), dot(v3, v1).abs(), dot(v2, v3).abs());
    let x = if c1 < c2 && c1 < c3 {
        v1
    } else if c2 < c3 {
        v3
    } else {
        neg(v2)
    };
    let z = unit(cross(v1, v2))?;
    let z = if reversed { neg(z) } else { z };
    let y = cross(z, x);
    let (mut nx, mut ny, nz) = (elevation.cos() * azimuth.cos(), elevation.cos() * azimuth.sin(), elevation.sin());
    if x_reversed {
        nx = -nx;
    }
    if y_reversed {
        ny = -ny;
    }
    unit([nx * x[0] + ny * y[0] + nz * z[0], nx * x[1] + ny * y[1] + nz * z[1], nx * x[2] + ny * y[2] + nz * z[2]])
}

/// Smallest height of a triangle.
fn height_of([a, b, c]: [P; 3]) -> f64 {
    let (u, v, w) = (sub(b, a), sub(c, a), sub(c, b));
    let n = cross(u, v);
    let longest = dot(u, u).max(dot(v, v)).max(dot(w, w));
    if longest > 0.0 { (dot(n, n) / longest).sqrt() } else { 0.0 }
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
/// this has no reliable winding of its own.
const FLAT_SINE: f64 = 1e-4;

/// A triangle lower than this many tolerances has no reliable winding
/// either: every point is rounded by up to one tolerance.
const FLAT_HEIGHT: f64 = 2.0;

/// Triangles decoded ahead to settle an open winding.
const LOOKAHEAD: usize = 48;

/// Weights of the signs of a wrong turn, used to compare readings.
const FAULT_SELF: usize = 20;
const FAULT_INDEX: usize = 5;
const FAULT_BITS: usize = 50;
const FAULT_PLANE: usize = 2;
const FAULT_WINDING: usize = 1;
const FAULT_FOLD: usize = 1;
const FAULT_NORMAL: usize = 3;
const FAULT_ERROR: usize = 1000;

/// A decoded triangle: `s` wound like the surface, `c` wound as the writer
/// walked on from it (they differ only where the winding was open).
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

/// Marks a pending right edge that a triangle has reached another way.
const TAKEN: u32 = 1 << 31;

/// Signs of a wrong turn met while decoding.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stats {
    /// A third point on the shared edge, or equal to the corner the
    /// triangle was reached from.
    pub self_refs: usize,
    /// Normal references beyond the normals of the point.
    pub bad_indices: usize,
    /// The normal bit field ran out.
    pub bits_out: bool,
    /// Triangles with area whose stored normal agrees / disagrees with the
    /// winding carried over (a file is consistent either way: some writers
    /// wind against their normals).
    pub agree: usize,
    pub disagree: usize,
    /// Triangles folded back onto the one they were reached from.
    pub folds: usize,
    /// Triangles of a planar face out of its plane.
    pub off_plane: usize,
    /// Triangles of a planar face wound against it.
    pub plane_winding: usize,
    /// Windings settled by trying both.
    pub decided: usize,
    /// ... of which both readings went on equally well: no evidence for
    /// the one taken.
    pub ties: usize,
    /// Triangles that use normals stored earlier and face the other way
    /// than those normals say.
    pub normal_faults: usize,
    /// Meshes without normals: triangles too low to have a reliable
    /// winding from which the walk went on (nothing to check the turn
    /// against).
    pub blind_turns: usize,
}

impl Stats {
    /// Weighted score used to compare readings.
    fn score(&self) -> usize {
        self.self_refs * FAULT_SELF
            + self.bad_indices * FAULT_INDEX
            + if self.bits_out { FAULT_BITS } else { 0 }
            + self.agree.min(self.disagree)
            + self.folds * FAULT_FOLD
            + self.off_plane * FAULT_PLANE
            + self.plane_winding * FAULT_WINDING
            + self.normal_faults * FAULT_NORMAL
    }
}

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
    /// Planar faces that got their stored normal.
    face_normals: Vec<i32>,
}

struct Checkpoint {
    pi: usize,
    fi: usize,
    ri: usize,
    bi: usize,
    ai: usize,
    normals: usize,
    points: usize,
    tris: usize,
    stack: usize,
    stats: Stats,
    cur: Option<Node>,
}

struct Decoder<'a> {
    points: &'a [i32],
    is_ref: &'a [bool],
    refs: &'a [i32],
    status: &'a [i8],
    faces: &'a [i32],
    planar: &'a [bool],
    normal_bits: &'a [bool],
    /// Winding per triangle for meshes without normals.
    reversed: &'a [bool],
    /// The writer winds its triangles against the stored normals.
    turn: bool,
    /// How [`across`] rounds.
    rounding: u8,
    /// Stored normals: two angles each, in steps of `angle_step`, cut to
    /// `angle_mask`.
    angles: &'a [i16],
    angle_step: f64,
    angle_mask: u16,
    ai: usize,
    /// Decoded normals (a null vector where the triangle gave no system),
    /// per point the ones stored for it, in order, and the one of every
    /// planar face met.
    normal: Vec<P>,
    point_normals: Vec<Vec<u32>>,
    face_normal: HashMap<i32, P>,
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
    /// another way ([`TAKEN`]).
    pending: HashMap<u64, u32>,
    /// Planar faces met so far (their normal bits are read) and their
    /// normal, wound like the surface, once a triangle with area gave one.
    planes: HashMap<i32, Option<P>>,
    cur: Option<Node>,
    stats: Stats,
    journal: Journal,
}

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
            ai: self.ai,
            normals: self.normal.len(),
            points: self.pos.len(),
            tris: self.tris.len(),
            stack: self.stack.len(),
            stats: self.stats,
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
            if let Some(l) = self.point_normals.get_mut(v as usize) {
                l.truncate((old & COUNT) as usize);
            }
        }
        for f in j.face_normals {
            self.face_normal.remove(&f);
        }
        self.stack.truncate(self.stack.len().saturating_sub(j.pushed));
        self.stack.extend(j.popped.into_iter().rev());
        debug_assert_eq!(self.stack.len(), c.stack);
        self.pi = c.pi;
        self.fi = c.fi;
        self.ri = c.ri;
        self.bi = c.bi;
        self.ai = c.ai;
        self.normal.truncate(c.normals);
        self.pos.truncate(c.points);
        self.state.truncate(c.points);
        self.point_normals.truncate(c.points);
        self.tris.truncate(c.tris);
        self.stats = c.stats;
        self.cur = c.cur;
    }

    fn set_state(&mut self, v: u32, new: u32) {
        let old = std::mem::replace(&mut self.state[v as usize], new);
        if self.journal.on {
            self.journal.point_state.push((v, old));
        }
    }

    fn set_plane(&mut self, face: i32, normal: Option<P>) {
        let old = self.planes.insert(face, normal);
        if self.journal.on {
            self.journal.planes.push((face, old));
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
        self.pending.insert(k, old.map_or(1, |v| ((v & !TAKEN) + 1) | (v & TAKEN)));
        self.stack.push(n);
    }

    /// The last triangle on the stack, and whether its right neighbour has
    /// been reached another way.
    fn pop(&mut self) -> Option<(Node, bool)> {
        let n = self.stack.pop()?;
        if self.journal.on {
            if self.journal.pushed > 0 {
                // Pushed in this trial: simply gone again.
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
                self.stats.bits_out = true;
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
            if !q.iter().all(|v| v.is_finite()) {
                return Err("point out of range".into());
            }
            self.pos.push(q);
            self.state.push(0);
            self.point_normals.push(Vec::new());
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

    /// Reads the normals of a triangle with corners older edge point, newer
    /// edge point, third point. Returns the "reversed" bit of the first
    /// normal stored, if any, and else whether the triangle faces against
    /// the normals it uses again (`None`: it has no usable normal).
    fn normals(&mut self, face: i32, corners: [u32; 3]) -> (Option<bool>, Option<bool>) {
        if self.normal_bits.is_empty() {
            return (None, None);
        }
        let geom = self.normal_of(corners);
        let against = |n: Option<P>| Some(dot(n?, geom?) < 0.0);
        let planar = self.is_planar(face);
        if planar {
            if self.planes.contains_key(&face) {
                // One normal for the whole face, stored with its first
                // triangle.
                return (None, against(self.face_normal.get(&face).copied()));
            }
            self.set_plane(face, None);
        }
        let mut reversed = None;
        let mut known: Option<P> = None;
        for v in corners {
            let mut st = self.state[v as usize];
            if st & SEEN == 0 {
                st |= SEEN;
                if self.bit() {
                    st |= SEVERAL;
                }
            }
            let n = st & COUNT;
            let mut used = None;
            let stores = if n == 0 {
                true
            } else if st & SEVERAL == 0 {
                used = Some(0);
                false
            } else if self.bit() {
                // A reference to one of the n normals of the point.
                let mut index = 0u32;
                for i in 0..bits_for(n - 1) {
                    index |= u32::from(self.bit()) << i.min(31);
                }
                if index >= n {
                    self.stats.bad_indices += 1;
                } else {
                    used = Some(index as usize);
                }
                false
            } else {
                true
            };
            if known.is_none() {
                if let Some(i) = used {
                    known = self.point_normals[v as usize].get(i).map(|k| self.normal[*k as usize]).filter(|n| dot(*n, *n) > 0.0);
                }
            }
            if stores {
                let r = self.bit();
                let (x_reversed, y_reversed) = (self.bit(), self.bit());
                reversed.get_or_insert(r);
                let normal = self.stored_normal(corners, r, x_reversed, y_reversed).unwrap_or([0.0; 3]);
                self.point_normals[v as usize].push(self.normal.len() as u32);
                self.normal.push(normal);
                if planar && dot(normal, normal) > 0.0 {
                    self.face_normal.insert(face, normal);
                    if self.journal.on {
                        self.journal.face_normals.push(face);
                    }
                }
                st = (st & !COUNT) | (n + 1).min(COUNT);
            }
            if st != self.state[v as usize] {
                self.set_state(v, st);
            }
            if planar {
                break;
            }
        }
        (reversed, if reversed.is_none() { against(known) } else { None })
    }

    /// The next stored normal, from its two angles in the system of the
    /// triangle (see the module text).
    fn stored_normal(&mut self, corners: [u32; 3], reversed: bool, x_reversed: bool, y_reversed: bool) -> Option<P> {
        let (mask, step) = (self.angle_mask, self.angle_step);
        let angles = self.angles.get(self.ai..self.ai + 2).map(|a| [(a[0] as u16 & mask) as f64 * step, (a[1] as u16 & mask) as f64 * step]);
        self.ai += 2;
        let [azimuth, elevation] = angles?;
        normal_from_angles(corners.map(|i| self.pos[i as usize]), reversed, x_reversed, y_reversed, azimuth, elevation)
    }

    /// Sine of the corner at the first point.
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

    /// Decodes one more triangle. In a trial (`trial`), open windings take
    /// the surface's winding instead of being tried both ways.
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
                    let other = Node { c: [b, a, c], ..cur };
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
                    let other = Node { c: [b, a, c], ..cur };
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
        let face = *self.faces.get(index).ok_or("face array ends early")?;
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
                let rounding = self.rounding;
                let d = self.point(|pos, off| across(pos, p, q, o, off, rounding))?;
                if d == p || d == q || d == o {
                    self.stats.self_refs += 1;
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
        let (stored, used) = if self.reversed.is_empty() {
            self.normals(face, [f, sp, t])
        } else {
            // Stored the other way round than the bit of a normal.
            (self.reversed.get(index).map(|r| !*r), None)
        };
        // Without area, or so low that rounding the points to the tolerance
        // can have turned it over: its normal says nothing about the
        // winding the writer saw.
        let flat = self.sine([f, sp, t]) < FLAT_SINE || height_of([f, sp, t].map(|i| self.pos[i as usize])) < FLAT_HEIGHT * self.tolerance;
        let mut srev = surface_rev;
        // The file does not say how the triangle is wound: tried both ways
        // below.
        let mut open = entry.is_none() || flat;
        if !self.reversed.is_empty() {
            // Meshes without normals: the file gives the winding.
            srev = stored.unwrap_or(surface_rev);
        } else if let (Some(r), false) = (stored, flat) {
            // The stored normal says how the triangle is wound, and with
            // that which neighbour is the left one.
            let r = r ^ self.turn;
            if entry.is_some() {
                if r == surface_rev {
                    self.stats.agree += 1;
                } else {
                    self.stats.disagree += 1;
                }
            }
            srev = r;
            open = false;
        } else if let (Some(r), false, true) = (used, flat, entry.is_some()) {
            // No normal of its own: the winding carried over stands, and
            // the normals it uses again should agree with it.
            if (r ^ self.turn) != surface_rev {
                self.stats.normal_faults += 1;
            }
        } else if entry.is_none() {
            if let (Some(r), false) = (used, flat) {
                srev = r ^ self.turn;
            }
            // A new piece without a normal of its own: the plane of its
            // face, if known.
            if let (Some(Some(n)), Some(g)) = (self.planes.get(&face).copied(), self.normal_of([f, sp, t])) {
                let d = dot(n, g);
                if d.abs() > 0.5 {
                    srev = d < 0.0;
                }
            }
        }
        let s = if srev { [sp, f, t] } else { [f, sp, t] };
        // A triangle folded back onto the one it was reached from.
        if let Some((_, _, _, from)) = entry {
            if !flat && self.sine(from.s) >= FLAT_SINE {
                if let (Some(a), Some(b)) = (self.normal_of(from.s), self.normal_of(s)) {
                    if dot(a, b) < -0.7 {
                        self.stats.folds += 1;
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
                            self.stats.off_plane += 1;
                        } else if d < 0.0 && self.reversed.is_empty() {
                            self.stats.plane_winding += 1;
                        }
                    }
                    _ => self.set_plane(face, Some(g)),
                }
            }
        }
        self.reach(s);
        self.tris.push(s);
        let node = Node { s, c: s, face };
        self.cur = Some(node);
        let flags = self.status[index];
        let leaf = flags & (HAS_LEFT | HAS_RIGHT) == 0 || self.tris.len() >= self.total;
        if !leaf && !trial && self.reversed.is_empty() && open {
            self.decide(node, entry.is_none());
        }
        if !leaf && flat && !self.reversed.is_empty() {
            self.stats.blind_turns += 1;
        }
        Ok(())
    }

    /// Settles an open winding: the first triangle of a piece that stores
    /// no normal, or a triangle without area (the writer took its winding
    /// from a normal that is only rounding noise). Both readings are tried
    /// for a stretch of triangles; the one with fewer signs of a wrong
    /// turn wins, the first on a tie.
    fn decide(&mut self, node: Node, start: bool) {
        let [a, b, c] = node.s;
        let other = if start { Node { s: [b, a, c], c: [b, a, c], face: node.face } } else { Node { c: [b, a, c], ..node } };
        let keep = self.trial(node);
        // At a piece start the plane of the face, if this triangle gave
        // it, turns along.
        let mine = self.normal_of(node.s);
        let turned = start && matches!((self.planes.get(&node.face).copied(), mine), (Some(Some(p)), Some(m)) if p == m);
        if turned {
            self.planes.insert(node.face, self.normal_of(other.s));
        }
        let flip = self.trial(other);
        self.stats.decided += 1;
        if flip == keep {
            self.stats.ties += 1;
        }
        if flip < keep {
            self.cur = Some(other);
            if start {
                if let Some(t) = self.tris.last_mut() {
                    *t = other.s;
                }
            }
        } else if turned {
            self.planes.insert(node.face, mine);
        }
    }

    fn trial(&mut self, node: Node) -> usize {
        let mark = self.checkpoint();
        let before = mark.stats.score();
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
        faults += self.stats.score().saturating_sub(before);
        self.restore(mark);
        faults
    }
}

/// The result of decoding: points (relative to the origin of the
/// tessellation), triangles in stored order wound like the stored normals,
/// and what was met on the way.
pub(crate) struct Decoded {
    pub pos: Vec<P>,
    pub tris: Vec<[u32; 3]>,
    pub stats: Stats,
    /// Normal bits read and present.
    pub bits: (usize, usize),
    /// Normal angles read (two per stored normal) and present.
    pub angles: (usize, usize),
    /// The triangles were turned by the stored normals read the other way
    /// round.
    turn: bool,
}

pub(crate) fn decode_raw(t: &PRC_TYPE_TESS_3D_Compressed) -> Result<Decoded, String> {
    // Most writers wind their triangles like the stored normals; the bit
    // read the other way round is only tried when that goes wrong.
    let straight = decode_as(t, false, 0);
    if let Ok(d) = &straight {
        if d.data_adds_up() && d.stats.self_refs == 0 && d.stats.disagree <= d.stats.agree {
            return straight;
        }
    }
    let turned = decode_as(t, true, 0);
    match (&straight, &turned) {
        (Ok(a), Ok(b)) => {
            let better = (b.data_adds_up(), std::cmp::Reverse(b.stats.score())) > (a.data_adds_up(), std::cmp::Reverse(a.stats.score()));
            if better { turned } else { straight }
        }
        (Err(_), Ok(_)) => turned,
        _ => straight,
    }
}

impl Decoded {
    /// The normal data of the mesh was used up exactly.
    fn data_adds_up(&self) -> bool {
        !self.stats.bits_out && self.bits.0 == self.bits.1 && (self.angles.1 == 0 || self.angles.0 == self.angles.1)
    }
}

fn decode_as(t: &PRC_TYPE_TESS_3D_Compressed, turn: bool, rounding: u8) -> Result<Decoded, String> {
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
    let recalc = t.must_recalculate_normals.value;
    let angle_bits = t.normal_angle_number_of_bits.as_ref().map_or(10, |b| (b.value as u32).clamp(1, 16));
    let angle_mask = ((1u32 << angle_bits) - 1) as u16;
    let mut d = Decoder {
        points: &t.point_array.a,
        is_ref: &t.point_is_reference_array.a,
        refs: &t.point_reference_array.a,
        status: &t.edge_status_array.a,
        faces: &t.triangle_face_array.a,
        planar: t.is_face_planar.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]),
        normal_bits: if recalc { &[] } else { t.normal_binary_data.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]) },
        reversed: if recalc { t.normal_is_reversed.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]) } else { &[] },
        turn,
        rounding,
        angles: if recalc { &[] } else { t.normal_angle_array.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]) },
        angle_step: std::f64::consts::FRAC_PI_2 / angle_mask as f64,
        angle_mask,
        ai: 0,
        normal: Vec::new(),
        point_normals: Vec::new(),
        face_normal: HashMap::new(),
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
        stats: Stats::default(),
        journal: Journal::default(),
    };
    while d.tris.len() < n {
        d.step(false)?;
    }
    // Wind like the normals of the file, so that computed normals face the
    // same way.
    if turn {
        for t in &mut d.tris {
            t.swap(0, 1);
        }
    }
    let angles = if recalc { 0 } else { t.normal_angle_array.as_ref().map_or(0, |a| a.a.len()) };
    Ok(Decoded { bits: (d.bi, d.normal_bits.len()), angles: (d.ai, angles), turn, stats: d.stats, pos: d.pos, tris: d.tris })
}

/// Why a decoded mesh is not trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unverified {
    /// The normal bit field or the normal angles do not add up: a wrong
    /// turn somewhere.
    NormalData,
    /// A point reference does not fit its triangle, or a normal reference
    /// its point.
    References,
    /// Triangles face against the normals stored for their points.
    Normals,
    /// A mesh without normals turns at triangles without a reliable
    /// winding.
    BlindTurns,
    /// A winding was tried both ways and nothing told the readings apart.
    Undecided,
    /// A planar face is not planar.
    Planes,
    /// The points depend on the last bits of the arithmetic.
    Unstable,
}

/// Largest distance, in tolerances, by which a point may move between
/// readings of the arithmetic. The error against the writer's own points
/// is of the same size, far below what can be seen.
const STABLE_WITHIN: f64 = 0.25;

/// Checks a decoded mesh: the file's own data must add up, and the points
/// must not depend on how the sums are rounded (see the module text).
pub(crate) fn verify(t: &PRC_TYPE_TESS_3D_Compressed, d: &Decoded) -> Result<(), Unverified> {
    if !d.data_adds_up() {
        return Err(Unverified::NormalData);
    }
    if d.stats.self_refs > 0 || d.stats.bad_indices > 0 {
        return Err(Unverified::References);
    }
    // In a mesh decoded right no triangle faces against the normals it
    // takes over from its neighbours; one decoded wrong has many.
    if d.stats.normal_faults > 0 {
        return Err(Unverified::Normals);
    }
    if d.stats.blind_turns > 0 {
        return Err(Unverified::BlindTurns);
    }
    if d.stats.ties > 0 {
        return Err(Unverified::Undecided);
    }
    // Meshes not built from faces flag anything as planar.
    if t.has_faces.value && !planes_flat(t, d) {
        return Err(Unverified::Planes);
    }
    let limit = STABLE_WITHIN * t.tolerance.value;
    for rounding in 1..ROUNDINGS {
        let Ok(other) = decode_as(t, d.turn, rounding) else { return Err(Unverified::Unstable) };
        if other.pos.len() != d.pos.len() || other.tris.len() != d.tris.len() {
            return Err(Unverified::Unstable);
        }
        let moved = d.pos.iter().zip(&other.pos).any(|(a, b)| {
            let v = sub(*a, *b);
            let far = dot(v, v).sqrt();
            far.is_nan() || far > limit
        });
        if moved {
            return Err(Unverified::Unstable);
        }
    }
    Ok(())
}

/// Every planar face lies in a slab a few tolerances thick (the writer
/// keeps every point within the tolerance of its true place).
fn planes_flat(t: &PRC_TYPE_TESS_3D_Compressed, d: &Decoded) -> bool {
    let planar = t.is_face_planar.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]);
    if !planar.iter().any(|p| *p) {
        return true;
    }
    let tol = t.tolerance.value;
    let faces = &t.triangle_face_array.a;
    // Area weighted normal and centroid per planar face.
    let mut acc: HashMap<i32, (P, P, f64)> = HashMap::new();
    for (i, tri) in d.tris.iter().enumerate() {
        let f = faces[i];
        if !usize::try_from(f).ok().and_then(|f| planar.get(f)).copied().unwrap_or(false) {
            continue;
        }
        let [a, b, c] = tri.map(|v| d.pos[v as usize]);
        let n = cross(sub(b, a), sub(c, a));
        let e = acc.entry(f).or_insert(([0.0; 3], [0.0; 3], 0.0));
        for k in 0..3 {
            e.0[k] += n[k];
            e.1[k] += a[k] + b[k] + c[k];
        }
        e.2 += 3.0;
    }
    let plane: HashMap<i32, (P, P)> = acc
        .into_iter()
        .filter_map(|(f, (n, c, cnt))| {
            let l = dot(n, n).sqrt();
            (l > 0.0 && l.is_finite()).then(|| (f, ([n[0] / l, n[1] / l, n[2] / l], [c[0] / cnt, c[1] / cnt, c[2] / cnt])))
        })
        .collect();
    for (i, tri) in d.tris.iter().enumerate() {
        if let Some((n, c)) = plane.get(&faces[i]) {
            for v in tri {
                if dot(sub(d.pos[*v as usize], *c), *n).abs() > 5.0 * tol {
                    return false;
                }
            }
        }
    }
    true
}

/// Decodes and checks a compressed tessellation for the viewer.
pub(crate) fn decode(t: &PRC_TYPE_TESS_3D_Compressed) -> Result<RawMesh, String> {
    let raw = decode_raw(t)?;
    verify(t, &raw).map_err(|e| format!("compressed mesh not verified: {e:?}"))?;
    Ok(to_mesh(t, &raw))
}

fn to_mesh(t: &PRC_TYPE_TESS_3D_Compressed, raw: &Decoded) -> RawMesh {
    let faces = &t.triangle_face_array.a;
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
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_for_matches_the_draft() {
        // GetNumberOfBitsUsedToStoreUnsignedInteger: 1 bit up to 1, then
        // one more per doubling.
        let expect = [(0, 1), (1, 1), (2, 2), (3, 3), (4, 3), (5, 4), (8, 4), (9, 5), (16, 5), (17, 6)];
        for (v, b) in expect {
            assert_eq!(bits_for(v), b, "bits_for({v})");
        }
    }

    #[test]
    fn length_is_newtons_iteration_of_the_annex() {
        // Exact where the square root is.
        assert_eq!(length([3.0, 4.0, 0.0]), 5.0);
        assert_eq!(length([0.0, 0.0, 1.0]), 1.0);
        assert_eq!(length([0.0, 2.0, 0.0]), 2.0);
        // No length: the iteration never settles on a value.
        assert_eq!(length([0.0; 3]), -1.0);
        assert!(unitize([0.0; 3]).is_none());
        // Else the square root of the sum rounded to single precision, at
        // most one step of a double away, and not always the same.
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64 * 200.0 - 100.0
        };
        let (mut differ, n) = (0usize, 20_000usize);
        for _ in 0..n {
            let v = [next(), next(), next()];
            let root = ((dot(v, v) as f32) as f64).sqrt();
            let l = length(v);
            assert!((l - root).abs() <= root * 2.3e-16, "{v:?}: {l:e} vs {root:e}");
            differ += usize::from(l != root);
        }
        assert!(differ > n / 20 && differ < n / 2, "{differ} of {n} differ from sqrt");
    }

    #[test]
    fn stored_normals_are_azimuth_and_elevation_in_the_triangle() {
        use std::f64::consts::FRAC_PI_2;
        // Right angle at the first point: X along the first edge, Z the
        // triangle's normal, Y = Z × X.
        let tri = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 3.0, 0.0]];
        let close = |a: Option<P>, b: P| a.is_some_and(|a| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-12));
        // The elevation of a right angle is the normal of the triangle
        // (a planar face stores 0 and all bits set), turned over by
        // "reversed".
        assert!(close(normal_from_angles(tri, false, false, false, 0.0, FRAC_PI_2), [0.0, 0.0, 1.0]));
        assert!(close(normal_from_angles(tri, true, false, false, 0.0, FRAC_PI_2), [0.0, 0.0, -1.0]));
        // In the plane: azimuth 0 is X, a right angle is Y; the bits mirror.
        assert!(close(normal_from_angles(tri, false, false, false, 0.0, 0.0), [1.0, 0.0, 0.0]));
        assert!(close(normal_from_angles(tri, false, true, false, 0.0, 0.0), [-1.0, 0.0, 0.0]));
        assert!(close(normal_from_angles(tri, false, false, false, FRAC_PI_2, 0.0), [0.0, 1.0, 0.0]));
        assert!(close(normal_from_angles(tri, false, false, true, FRAC_PI_2, 0.0), [0.0, -1.0, 0.0]));
        // Turned over, Y turns with Z.
        assert!(close(normal_from_angles(tri, true, false, false, FRAC_PI_2, 0.0), [0.0, -1.0, 0.0]));
        // Right angle at the second point: X runs from the second to the
        // third point.
        let tri = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 3.0, 0.0]];
        assert!(close(normal_from_angles(tri, false, false, false, 0.0, 0.0), [0.0, 1.0, 0.0]));
        // ... at the third: from the third to the first.
        let tri = [[0.0, 0.0, 0.0], [2.0, 2.0, 0.0], [0.0, 2.0, 0.0]];
        assert!(close(normal_from_angles(tri, false, false, false, 0.0, 0.0), [0.0, -1.0, 0.0]));
        // No triangle, no normal.
        assert!(normal_from_angles([[0.0; 3]; 3], false, false, false, 0.0, 0.0).is_none());
    }

    #[test]
    fn low_triangles_have_no_reliable_winding() {
        // Height 1 over a base of 10: the smallest of the three heights.
        let h = height_of([[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [3.0, 1.0, 0.0]]);
        assert!((h - 1.0).abs() < 1e-12, "{h}");
        assert_eq!(height_of([[1.0; 3]; 3]), 0.0);
    }

    #[test]
    fn roundings_agree_but_for_the_last_bits() {
        let pos = vec![[0.1, 0.2, 0.3], [2.7, 0.4, -0.9], [1.3, 1.9, 0.2]];
        let base = across(&pos, 0, 1, 2, [0.37, -1.21, 0.05], 0);
        for rounding in 1..ROUNDINGS {
            let p = across(&pos, 0, 1, 2, [0.37, -1.21, 0.05], rounding);
            assert!((0..3).all(|k| (p[k] - base[k]).abs() < 1e-14), "{rounding}: {p:?} vs {base:?}");
        }
    }

    #[test]
    fn frame_places_the_point_across_the_edge() {
        // Edge from (0,0,0) (older) to (2,0,0), third point above it at
        // (1,1,0). A point stored as (0, -1, 0) lies mirrored below the
        // edge: Y points to the third point.
        let pos = vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [1.0, 1.0, 0.0]];
        let p = across(&pos, 0, 1, 2, [0.0, -1.0, 0.0], 0);
        assert!((p[0] - 1.0).abs() < 1e-12 && (p[1] + 1.0).abs() < 1e-12 && p[2].abs() < 1e-12, "{p:?}");
        // X runs from the newer point to the older one.
        let p = across(&pos, 0, 1, 2, [0.5, 0.0, 0.0], 0);
        assert!((p[0] - 0.5).abs() < 1e-12, "{p:?}");
    }

    #[test]
    fn degenerate_frame_falls_back() {
        // The third point on the edge: MakeOrthoRep gives the axes.
        let pos = vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
        let p = across(&pos, 0, 1, 2, [0.0, 0.0, 1.0], 0);
        assert!(p.iter().all(|v| v.is_finite()));
        assert!(((p[0] - 1.0).powi(2) + p[1].powi(2) + p[2].powi(2) - 1.0).abs() < 1e-9);
    }
}
