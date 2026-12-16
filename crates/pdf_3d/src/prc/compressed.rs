//! Decoder for highly compressed tessellation (`PRC_TYPE_TESS_3D_Compressed`,
//! ISO 14739-1 7.8.9): rebuilds points, triangles and normals.
//!
//! The writer walked the mesh from triangle to triangle over shared edges.
//! The first triangle of a connected piece stores its three points; every
//! further triangle stores only its third point, either as a reference to an
//! existing point or as three small integers: its offset, in units of the
//! tolerance, in a coordinate system spanned by the triangle it was reached
//! from. Two flags per triangle say whether its right and its left edge have
//! an untreated neighbour; which edge is the right one depends on which way
//! the triangle faces, and that follows from the normal decoded for its
//! first corner. Normals are two angles in a system of their own triangle.
//!
//! Every point is built from points decoded before, and the choice of the
//! next edge is the sign of an inner product, so a mesh only comes out
//! right when the arithmetic is the writer's, bit for bit: over thin
//! triangles a difference in the last bit grows by sixteen orders of
//! magnitude within sixty points. What has to be reproduced:
//!
//! - double precision, no fused multiply-add, sums in the order written;
//! - points are absolute: the first point of a piece is the origin of the
//!   tessellation plus its offset, not an offset to which the origin is
//!   added at the end;
//! - the length of a vector is `PrcPt::Length` of the standard's "Basis
//!   pseudo code" ([`length`]), an iteration on the squared length rounded
//!   to single precision, not a square root;
//! - sine and cosine of the normal angles are the four-term series of the
//!   standard, each power formed by repeated multiplication ([`sine`]).
//!
//! Sources: ISO/TC171/SC2 N570 (PRC working draft) 7.8.9 and annex, and the
//! corrections to ISO 14739-1 that the PDF Association collects in its
//! public issue tracker (pdf-association/pdf-issues #727 with the
//! "Decompression Implementation Outline" revised 3 December 2026, #773,
//! #869, #870), which three independent readers follow with identical
//! results. This file is written from those texts; the sections of the
//! outline are named where they are implemented. The parser hands the
//! normal angles out sign-extended from their bit width.
//!
//! Measured against a model that exists with plain and with compressed
//! tessellation (`examples/prc_compare`, `docs/prc-viewing.md` section 4).

use std::collections::{HashMap, HashSet};

use prc::prc_gen::PRC_TYPE_TESS_3D_Compressed;

use super::tess::{RawMesh, Tri, MAX_TRIANGLES};

type P = [f64; 3];

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn neg(a: P) -> P {
    [-a[0], -a[1], -a[2]]
}

fn scale(a: P, s: f64) -> P {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `PrcPt::Length` of the standard: Newton's iteration on the squared
/// length rounded to single precision, started from that value with its
/// exponent halved, until the value repeats (at most 100 steps, else there
/// is no length and the result is -1). It differs from `sqrt` in the last
/// bit for about one vector in four.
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

/// `PrcPt::Unitize`: divided by [`length`]; a vector shorter than
/// FLT_EPSILON, or without a length, has no direction.
fn unitize(a: P) -> Option<P> {
    let l = length(a);
    (l >= f32::EPSILON as f64 && l.is_finite()).then(|| [a[0] / l, a[1] / l, a[2] / l])
}

/// `MakeOrthoRep` of the standard: Y and Z for a unit X when the triangle
/// gives none. Other trial axes would give another valid system, so it has
/// to be these.
fn make_ortho_rep(x: P) -> Option<(P, P)> {
    // On its own copy of X, made unit once more.
    let x = unitize(x)?;
    let z = unitize(cross(x, [0.0, 1.0, 0.0])).or_else(|| unitize(cross(x, [1.0, 0.0, 0.0])))?;
    let y = unitize(cross(z, x))?;
    Some((y, z))
}

/// `GetNumberOfBitsUsedToStoreUnsignedInteger` of the standard (not the
/// number of bits of `value`: 1 for 0 and 1, 2 for 2, 3 for 3 and 4).
fn bits_for(value: u32) -> u32 {
    let (mut bits, mut limit) = (1u32, 1u64);
    while u64::from(value) > limit {
        limit *= 2;
        bits += 1;
    }
    bits
}

/// Sine of an angle in [0, π/2] by the standard's four-term series (outline
/// section 4). The order of the operations is part of the definition: a
/// normal exactly perpendicular to a triangle decides by its last bit which
/// way the triangle faces.
fn sine(x: f64) -> f64 {
    if x > std::f64::consts::FRAC_PI_4 {
        return cosine(std::f64::consts::FRAC_PI_2 - x);
    }
    x - ((x * x * x) / 6.0) + ((x * x * x * x * x) / 120.0) - ((x * x * x * x * x * x * x) / 5040.0)
}

/// Cosine, as [`sine`] (outline section 5).
fn cosine(x: f64) -> f64 {
    if x > std::f64::consts::FRAC_PI_4 {
        return sine(std::f64::consts::FRAC_PI_2 - x);
    }
    1.0 - ((x * x) / 2.0) + ((x * x * x * x) / 24.0) - ((x * x * x * x * x * x) / 720.0)
}

/// How far the angle between two vectors is from a right angle
/// (`PrcPt::AngleBetween`: both made unit again, an inner product within
/// 1e-12 of ±1 taken as ±1).
fn off_right_angle(a: P, b: P) -> f64 {
    let (Some(a), Some(b)) = (unitize(a), unitize(b)) else {
        return std::f64::consts::FRAC_PI_2;
    };
    let mut d = dot(a, b);
    if d > 1.0 - 1e-12 {
        d = 1.0;
    } else if d < -1.0 + 1e-12 {
        d = -1.0;
    }
    (d.acos().abs() - std::f64::consts::FRAC_PI_2).abs()
}

/// The point stored as `offset` (already in units of length) across the
/// edge `a`–`b` (`a` decoded first) of a triangle whose third point is
/// `far` (outline section 11): origin in the middle of the edge, X from `b`
/// to `a`, Z normal to the triangle, Y towards `far`.
fn apex_from_edge(a: P, b: P, far: P, offset: P) -> P {
    let o = scale(add(a, b), 0.5);
    // `Unitize` leaves a vector without length as it is.
    let x = sub(a, b);
    let x = unitize(x).unwrap_or(x);
    let frame = unitize(cross(sub(far, o), x)).and_then(|z| Some((unitize(cross(z, x))?, z)));
    let (mut y, mut z) = match frame {
        Some(yz) => yz,
        // The far point lies on the line of the edge.
        None => match make_ortho_rep(x) {
            Some((_, z)) => (unitize(cross(z, x)).unwrap_or([0.0; 3]), z),
            None => ([0.0; 3], [0.0; 3]),
        },
    };
    if dot(y, sub(o, far)) > 0.0 {
        y = neg(y);
        z = neg(z);
    }
    add(add(add(o, scale(x, offset[0])), scale(y, offset[1])), scale(z, offset[2]))
}

/// A stored normal from its two angles in the system of its triangle
/// (outline section 3): X along an edge at the corner nearest to a right
/// angle, Z the normal of the triangle (turned over by `reversed`),
/// Y = Z × X; `x_reversed` and `y_reversed` mirror the axes. The first
/// angle is the azimuth from X, the second the elevation above the plane.
fn normal_from_angles(tri: [P; 3], reversed: bool, x_reversed: bool, y_reversed: bool, azimuth: f64, elevation: f64) -> Option<P> {
    // `Unitize` leaves a vector without length as it is.
    let unit = |v: P| unitize(v).unwrap_or(v);
    let (v1, v2, v3) = (unit(sub(tri[1], tri[0])), unit(sub(tri[2], tri[0])), unit(sub(tri[2], tri[1])));
    let (t1, t2, t3) = (off_right_angle(v1, v2), off_right_angle(v3, neg(v1)), off_right_angle(neg(v2), neg(v3)));
    let (mut x, z) = if t1 < t2 && t1 < t3 {
        (v1, cross(v1, v2))
    } else if t2 < t3 {
        (v3, cross(neg(v3), v1))
    } else {
        (neg(v2), cross(v2, v3))
    };
    let mut z = match unitize(z) {
        Some(z) => z,
        None => make_ortho_rep(x).map_or(z, |yz| yz.1),
    };
    if reversed {
        z = neg(z);
    }
    let mut y = unit(cross(z, x));
    if x_reversed {
        x = neg(x);
    }
    if y_reversed {
        y = neg(y);
    }
    let (cos_t, sin_t, cos_p, sin_p) = (cosine(azimuth), sine(azimuth), cosine(elevation), sine(elevation));
    let n = unit(add(add(scale(x, cos_t * cos_p), scale(y, sin_t * cos_p)), scale(z, sin_p)));
    (dot(n, n) > 0.0).then_some(n)
}

const HAS_RIGHT: i8 = 0x1;
const HAS_LEFT: i8 = 0x2;

/// An edge waiting for the triangle on its other side: its points (`a`
/// decoded before `b`) and the third point of the triangle that pushed it.
#[derive(Clone, Copy)]
struct Edge {
    a: u32,
    b: u32,
    far: u32,
}

fn edge_key(a: u32, b: u32) -> u64 {
    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
    (u64::from(hi) << 32) | u64::from(lo)
}

/// Normals stored for a point.
#[derive(Clone, Default)]
enum PointNormals {
    #[default]
    None,
    Single(u32),
    Several(Vec<u32>),
}

/// How much of each stored array the decoder used, and how much there is.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Used {
    pub points: (usize, usize),
    pub flags: (usize, usize),
    pub references: (usize, usize),
    pub normal_bits: (usize, usize),
    pub angles: (usize, usize),
    /// Connected pieces (first triangle and restarts).
    pub pieces: usize,
    /// Normal references beyond the normals of their point (corrupt data).
    pub bad_normal_references: usize,
}

/// The result of decoding: absolute points, triangles in stored order wound
/// counter-clockwise about their normals, and the normals.
pub(crate) struct Decoded {
    pub pos: Vec<P>,
    pub tris: Vec<[u32; 3]>,
    /// Decoded normals (a null vector where a triangle gave no system) and,
    /// per triangle, the normal of each corner; empty when the mesh stores
    /// none.
    pub normals: Vec<P>,
    pub tri_normals: Vec<[u32; 3]>,
    pub used: Used,
}

struct Decoder<'a> {
    points: &'a [i32],
    is_ref: &'a [bool],
    refs: &'a [i32],
    faces: &'a [i32],
    planar: &'a [bool],
    normal_bits: &'a [bool],
    angles: &'a [i16],
    angle_step: f64,
    angle_mask: u16,
    tolerance: f64,
    origin: P,
    // Cursors into the arrays above.
    pi: usize,
    fi: usize,
    ri: usize,
    bi: usize,
    ai: usize,
    pos: Vec<P>,
    normals: Vec<P>,
    point_normals: Vec<PointNormals>,
    face_normal: HashMap<i32, u32>,
    stack: Vec<Edge>,
    /// Edges without a neighbour, to recognise an earlier push of the same
    /// edge.
    processed: HashSet<u64>,
    used: Used,
}

impl Decoder<'_> {
    fn flag(&mut self) -> Result<bool, String> {
        let f = *self.is_ref.get(self.fi).ok_or("reference flags end early")?;
        self.fi += 1;
        Ok(f)
    }

    fn reference(&mut self) -> Result<u32, String> {
        let r = *self.refs.get(self.ri).ok_or("point references end early")?;
        self.ri += 1;
        if r < 0 || r as usize >= self.pos.len() {
            return Err("point reference out of range".into());
        }
        Ok(r as u32)
    }

    /// The next stored offset, in units of length.
    fn offset(&mut self) -> Result<P, String> {
        let p = self.points.get(self.pi..self.pi + 3).ok_or("point array ends early")?;
        self.pi += 3;
        Ok([p[0] as f64 * self.tolerance, p[1] as f64 * self.tolerance, p[2] as f64 * self.tolerance])
    }

    fn push_point(&mut self, p: P) -> Result<u32, String> {
        if !p.iter().all(|v| v.is_finite()) {
            return Err("point out of range".into());
        }
        self.pos.push(p);
        self.point_normals.push(PointNormals::None);
        Ok(self.pos.len() as u32 - 1)
    }

    fn bit(&mut self) -> Result<bool, String> {
        let b = *self.normal_bits.get(self.bi).ok_or("normal bits end early")?;
        self.bi += 1;
        Ok(b)
    }

    /// The first triangle of a piece (outline section 9): each point is an
    /// existing one or a new one, the first from the origin, the second
    /// from the first, the third from the middle of the two. The very first
    /// triangle has three new points and no flags.
    fn seed(&mut self, flags: [bool; 3]) -> Result<[u32; 3], String> {
        self.used.pieces += 1;
        let v0 = if flags[0] {
            self.reference()?
        } else {
            let d = self.offset()?;
            self.push_point(add(self.origin, d))?
        };
        let v1 = if flags[1] {
            self.reference()?
        } else {
            let d = self.offset()?;
            self.push_point(add(self.pos[v0 as usize], d))?
        };
        let v2 = if flags[2] {
            self.reference()?
        } else {
            let d = self.offset()?;
            let middle = scale(add(self.pos[v0 as usize], self.pos[v1 as usize]), 0.5);
            self.push_point(add(middle, d))?
        };
        Ok(if v0 > v1 { [v1, v0, v2] } else { [v0, v1, v2] })
    }

    /// The next edge with an untreated neighbour (outline section 8).
    fn pop(&mut self, opened_by_previous: usize) -> Option<Edge> {
        let mut e = self.stack.pop()?;
        if opened_by_previous == 0 {
            while self.processed.contains(&edge_key(e.a, e.b)) {
                e = self.stack.pop()?;
            }
        }
        Some(e)
    }

    /// Pushes the forward edges of a triangle that have a neighbour, right
    /// before left, so that the left one is treated first (outline section
    /// 7). Which one is the right edge depends on which way the triangle
    /// faces.
    fn open_edges(&mut self, tri: [u32; 3], reversed: bool, status: i8) -> usize {
        let mut right = Edge { a: tri[1], b: tri[2], far: tri[0] };
        let mut left = Edge { a: tri[0], b: tri[2], far: tri[1] };
        if reversed {
            std::mem::swap(&mut right, &mut left);
        }
        for e in [&mut right, &mut left] {
            if e.a > e.b {
                std::mem::swap(&mut e.a, &mut e.b);
            }
        }
        let (has_right, has_left) = (status & HAS_RIGHT != 0, status & HAS_LEFT != 0);
        if has_right {
            self.stack.push(right);
        } else {
            self.processed.insert(edge_key(right.a, right.b));
        }
        if has_left {
            self.stack.push(left);
        } else {
            self.processed.insert(edge_key(left.a, left.b));
        }
        usize::from(has_right) + usize::from(has_left)
    }

    /// A new normal of `point`, decoded in the system of the triangle
    /// (outline section 3).
    fn next_normal(&mut self, tri: [u32; 3]) -> Result<u32, String> {
        let (reversed, x_reversed, y_reversed) = (self.bit()?, self.bit()?, self.bit()?);
        let a = self.angles.get(self.ai..self.ai + 2).ok_or("normal angles end early")?;
        let (azimuth, elevation) = ((a[0] as u16 & self.angle_mask) as f64 * self.angle_step, (a[1] as u16 & self.angle_mask) as f64 * self.angle_step);
        self.ai += 2;
        let normal = normal_from_angles(tri.map(|i| self.pos[i as usize]), reversed, x_reversed, y_reversed, azimuth, elevation).unwrap_or([0.0; 3]);
        self.normals.push(normal);
        Ok(self.normals.len() as u32 - 1)
    }

    /// The normal of one corner of a triangle (outline section 2).
    fn corner_normal(&mut self, face: i32, tri: [u32; 3], corner: usize) -> Result<Option<u32>, String> {
        let planar = usize::try_from(face).ok().and_then(|f| self.planar.get(f)).copied().unwrap_or(false);
        if planar {
            // One normal for the whole face, found at its first triangle.
            if let Some(n) = self.face_normal.get(&face) {
                return Ok(Some(*n));
            }
            if corner > 0 {
                return Ok(None);
            }
        }
        let point = tri[corner] as usize;
        let normal = match std::mem::take(&mut self.point_normals[point]) {
            PointNormals::None => {
                let several = self.bit()?;
                let n = self.next_normal(tri)?;
                self.point_normals[point] = if several { PointNormals::Several(vec![n]) } else { PointNormals::Single(n) };
                n
            }
            PointNormals::Single(n) => {
                self.point_normals[point] = PointNormals::Single(n);
                n
            }
            PointNormals::Several(mut list) => {
                let n = if self.bit()? {
                    // A reference, counted back from the last normal.
                    let count = list.len() as u32;
                    let mut read = 0u32;
                    for i in 0..bits_for(count - 1) {
                        read |= u32::from(self.bit()?) << i.min(31);
                    }
                    if read >= count {
                        self.used.bad_normal_references += 1;
                        read = count - 1;
                    }
                    list[(count - 1 - read) as usize]
                } else {
                    let n = self.next_normal(tri)?;
                    list.push(n);
                    n
                };
                self.point_normals[point] = PointNormals::Several(list);
                n
            }
        };
        if planar {
            self.face_normal.insert(face, normal);
        }
        Ok(Some(normal))
    }

    /// Whether the triangle as decoded is wound against the normal of its
    /// first corner (outline section 6). An inner product of zero is "not
    /// reversed".
    fn reversed(&self, tri: [u32; 3], normal: Option<u32>) -> bool {
        let Some(normal) = normal else { return false };
        let [a, b, c] = tri.map(|i| self.pos[i as usize]);
        let middle = scale(add(a, b), 0.5);
        let winding = cross(sub(c, middle), sub(b, a));
        dot(winding, self.normals[normal as usize]) < 0.0
    }
}

pub(crate) fn decode_raw(t: &PRC_TYPE_TESS_3D_Compressed) -> Result<Decoded, String> {
    let n = t.triangle_face_array.a.len();
    if n > MAX_TRIANGLES {
        return Err("too many triangles".into());
    }
    // One entry per triangle, or three (only the first is used).
    let status = &t.edge_status_array.a;
    if status.len() < n {
        return Err("edge status array too short".into());
    }
    let tolerance = t.tolerance.value;
    if !(tolerance.is_finite() && tolerance > 0.0) {
        return Err("invalid tolerance".into());
    }
    let origin: P = match &t.origin_array {
        Some(o) => [o[0].value as f64, o[1].value as f64, o[2].value as f64],
        None => [0.0; 3],
    };
    if !origin.iter().all(|v| v.is_finite()) {
        return Err("invalid origin".into());
    }
    let recalc = t.must_recalculate_normals.value;
    let winding_reversed = if recalc { t.normal_is_reversed.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]) } else { &[] };
    let angle_bits = t.normal_angle_number_of_bits.as_ref().map_or(10, |b| (b.value as u32).clamp(1, 16));
    let angle_mask = ((1u32 << angle_bits) - 1) as u16;
    let mut d = Decoder {
        points: &t.point_array.a,
        is_ref: &t.point_is_reference_array.a,
        refs: &t.point_reference_array.a,
        faces: &t.triangle_face_array.a,
        planar: t.is_face_planar.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]),
        normal_bits: if recalc { &[] } else { t.normal_binary_data.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]) },
        angles: if recalc { &[] } else { t.normal_angle_array.as_ref().map(|a| a.a.as_slice()).unwrap_or(&[]) },
        angle_step: std::f64::consts::FRAC_PI_2 / angle_mask as f64,
        angle_mask,
        tolerance,
        origin,
        pi: 0,
        fi: 0,
        ri: 0,
        bi: 0,
        ai: 0,
        pos: Vec::with_capacity(t.point_array.a.len() / 3),
        normals: Vec::new(),
        point_normals: Vec::with_capacity(t.point_array.a.len() / 3),
        face_normal: HashMap::new(),
        stack: Vec::new(),
        processed: HashSet::new(),
        used: Used::default(),
    };
    let mut tris = Vec::with_capacity(n);
    let mut tri_normals = Vec::with_capacity(if recalc { 0 } else { n });
    // The triangle before, which way it faces, and how many edges it opened.
    let mut previous: Option<([u32; 3], bool)> = None;
    for k in 0..n {
        let opened = match previous {
            Some((tri, reversed)) => d.open_edges(tri, reversed, status[k - 1]),
            None => 0,
        };
        let tri = if k == 0 {
            // No flags are read for the very first triangle; they follow
            // from index 3.
            d.fi = 3.min(d.is_ref.len());
            d.seed([false; 3])?
        } else {
            match d.pop(opened) {
                Some(e) => {
                    let apex = if d.flag()? {
                        d.reference()?
                    } else {
                        let offset = d.offset()?;
                        d.push_point(apex_from_edge(d.pos[e.a as usize], d.pos[e.b as usize], d.pos[e.far as usize], offset))?
                    };
                    [e.a, e.b, apex]
                }
                None => {
                    let flags = [d.flag()?, d.flag()?, d.flag()?];
                    d.seed(flags)?
                }
            }
        };
        let reversed = if recalc {
            winding_reversed.get(k).copied().unwrap_or(false)
        } else {
            let face = d.faces[k];
            let first = d.corner_normal(face, tri, 0)?;
            let second = d.corner_normal(face, tri, 1)?;
            let third = d.corner_normal(face, tri, 2)?;
            // A planar face has one normal, that of its first corner.
            let (second, third) = (second.or(first), third.or(first));
            let reversed = d.reversed(tri, first);
            if let (Some(a), Some(b), Some(c)) = (first, second, third) {
                tri_normals.push(if reversed { [a, b, c] } else { [a, c, b] });
            } else {
                tri_normals.push([u32::MAX; 3]);
            }
            reversed
        };
        // A triangle that is not reversed is put out with its second and
        // third corner exchanged: counter-clockwise about its normal.
        tris.push(if reversed { tri } else { [tri[0], tri[2], tri[1]] });
        previous = Some((tri, reversed));
    }
    d.used.points = (d.pi, d.points.len());
    d.used.flags = (d.fi, d.is_ref.len());
    d.used.references = (d.ri, d.refs.len());
    d.used.normal_bits = (d.bi, d.normal_bits.len());
    d.used.angles = (d.ai, d.angles.len());
    Ok(Decoded { pos: d.pos, tris, normals: d.normals, tri_normals, used: d.used })
}

/// Why a decoded mesh is not trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unverified {
    /// Stored points, reference flags or references are left over: the
    /// walk took a wrong turn somewhere.
    Points,
    /// The normal bit field or the normal angles are not used up.
    NormalData,
    /// A normal reference beyond the normals of its point.
    References,
}

/// Checks a decoded mesh against the file: every stored array has to be
/// used up exactly. The decoder reads five arrays in step; after a wrong
/// turn they run apart.
pub(crate) fn verify(d: &Decoded) -> Result<(), Unverified> {
    let u = &d.used;
    if u.points.0 != u.points.1 || u.flags.0 != u.flags.1 || u.references.0 != u.references.1 {
        return Err(Unverified::Points);
    }
    if u.normal_bits.0 != u.normal_bits.1 || u.angles.0 != u.angles.1 {
        return Err(Unverified::NormalData);
    }
    if u.bad_normal_references > 0 {
        return Err(Unverified::References);
    }
    Ok(())
}

/// Decodes and checks a compressed tessellation for the viewer.
pub(crate) fn decode(t: &PRC_TYPE_TESS_3D_Compressed) -> Result<RawMesh, String> {
    let raw = decode_raw(t)?;
    verify(&raw).map_err(|e| format!("compressed mesh not verified: {e:?}"))?;
    Ok(to_mesh(t, &raw))
}

fn to_mesh(t: &PRC_TYPE_TESS_3D_Compressed, raw: &Decoded) -> RawMesh {
    let faces = &t.triangle_face_array.a;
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
        positions: raw.pos.iter().map(|p| [p[0] as f32, p[1] as f32, p[2] as f32]).collect(),
        normals: raw.normals.iter().map(|n| [n[0] as f32, n[1] as f32, n[2] as f32]).collect(),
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
            // A normal that could not be decoded (no system in its
            // triangle) is computed instead.
            let n = raw.tri_normals.get(i).copied().filter(|n| n.iter().all(|k| raw.normals.get(*k as usize).is_some_and(|v| dot(*v, *v) > 0.0)));
            mesh.tris.push(Tri { p: *p, n, style });
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_for_matches_the_standard() {
        let expect = [(0, 1), (1, 1), (2, 2), (3, 3), (4, 3), (5, 4), (8, 4), (9, 5), (16, 5), (17, 6)];
        for (v, b) in expect {
            assert_eq!(bits_for(v), b, "bits_for({v})");
        }
    }

    #[test]
    fn length_is_the_iteration_of_the_standard() {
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
    fn sine_and_cosine_are_the_series_of_the_standard() {
        use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
        assert_eq!(sine(0.0), 0.0);
        assert_eq!(cosine(0.0), 1.0);
        // Above π/4 the other series takes over; four terms are within
        // 4e-6 of the functions on the whole range.
        for i in 0..=1023 {
            let x = i as f64 * (FRAC_PI_2 / 1023.0);
            assert!((sine(x) - x.sin()).abs() < 4e-6 && (cosine(x) - x.cos()).abs() < 4e-6, "{x}");
        }
        assert!((sine(FRAC_PI_2) - 1.0).abs() < 1e-15 && cosine(FRAC_PI_2).abs() < 1e-15, "{} {}", sine(FRAC_PI_2), cosine(FRAC_PI_2));
        // The powers form, term by term from the left (not Horner's).
        let x = FRAC_PI_4 * 0.9;
        assert_eq!(sine(x), x - ((x * x * x) / 6.0) + ((x * x * x * x * x) / 120.0) - ((x * x * x * x * x * x * x) / 5040.0));
    }

    #[test]
    fn stored_normals_are_azimuth_and_elevation_in_the_triangle() {
        use std::f64::consts::FRAC_PI_2;
        // Right angle at the first point: X along the first edge, Z the
        // triangle's normal, Y = Z × X.
        let tri = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 3.0, 0.0]];
        let close = |a: Option<P>, b: P| a.is_some_and(|a| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-12));
        // The elevation of a right angle is the normal of the triangle,
        // turned over by "reversed".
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
    fn apex_lies_across_the_edge_from_the_far_point() {
        // Edge from (0,0,0) (decoded first) to (2,0,0), far point above it
        // at (1,1,0). Y points to the far point: a point stored as
        // (0, -1, 0) lies mirrored below the edge.
        let (a, b, far) = ([0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [1.0, 1.0, 0.0]);
        let p = apex_from_edge(a, b, far, [0.0, -1.0, 0.0]);
        assert!((p[0] - 1.0).abs() < 1e-12 && (p[1] + 1.0).abs() < 1e-12 && p[2].abs() < 1e-12, "{p:?}");
        // X runs from the later point to the earlier one.
        let p = apex_from_edge(a, b, far, [0.5, 0.0, 0.0]);
        assert!((p[0] - 0.5).abs() < 1e-12, "{p:?}");
        // The far point on the edge: MakeOrthoRep gives the axes.
        let p = apex_from_edge(a, b, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert!(p.iter().all(|v| v.is_finite()));
        assert!(((p[0] - 1.0).powi(2) + p[1].powi(2) + p[2].powi(2) - 1.0).abs() < 1e-9);
    }
}
