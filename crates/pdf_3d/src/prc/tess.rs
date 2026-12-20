//! Triangle meshes of a PRC file: reading `PRC_TYPE_TESS_3D` and turning a
//! mesh into the indexed geometries the renderer uploads.

use std::collections::HashMap;

use prc::prc_gen::PRC_TYPE_TESS_3D;

use crate::render::Geometry;

/// Triangles per mesh and in total that are accepted.
pub(crate) const MAX_TRIANGLES: usize = 20_000_000;

/// A mesh as stored: shared points, optional normals, triangles that index
/// both, each with the style of the face it belongs to.
#[derive(Debug, Default)]
pub(crate) struct RawMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub tris: Vec<Tri>,
    /// Angle (radians) up to which neighbouring triangles share a normal
    /// when normals have to be computed.
    pub crease_angle: f32,
    /// Notes about data that was skipped.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Tri {
    pub p: [u32; 3],
    /// Normal indices; `None` = compute.
    pub n: Option<[u32; 3]>,
    /// Index into the styles of the file structure (0-based); `None` =
    /// inherit from the body.
    pub style: Option<u32>,
}

// PRC tessellation types (bits of `used_entities_flag`), in the order
// their data follows in the index array.
const POLYFACE: u32 = 0x0001;
const TRIANGLE: u32 = 0x0002;
const FAN: u32 = 0x0004;
const STRIP: u32 = 0x0008;
const POLYFACE_ONE_NORMAL: u32 = 0x0010;
const TRIANGLE_ONE_NORMAL: u32 = 0x0020;
const FAN_ONE_NORMAL: u32 = 0x0040;
const STRIP_ONE_NORMAL: u32 = 0x0080;
/// The textured variants are the same bits shifted by 8.
const TEXTURED_SHIFT: u32 = 8;
/// In a size entry of a one-normal fan or strip: one normal for all points.
const NORMAL_SINGLE: u32 = 0x4000_0000;

const DEFAULT_CREASE: f32 = 0.6; // ~34 degrees

/// Sequential reader over the triangulated index array of one face.
struct Cursor<'a> {
    idx: &'a [prc::builtin::UnsignedInteger],
    at: usize,
    points: u32,
    normals: u32,
    with_normals: bool,
    /// Texture coordinate indices in front of every point.
    tex: usize,
}

impl Cursor<'_> {
    fn next(&mut self) -> Option<u32> {
        let v = self.idx.get(self.at)?.value;
        self.at += 1;
        Some(v)
    }

    /// A normal index, when the file stores normals.
    fn normal(&mut self) -> Option<Option<u32>> {
        if !self.with_normals {
            return Some(None);
        }
        let n = self.next()? / 3;
        // An index outside the normals: compute the normal instead.
        Some((n < self.normals).then_some(n))
    }

    /// A point index (after its texture coordinate indices).
    fn point(&mut self) -> Option<u32> {
        self.at = self.at.checked_add(self.tex)?;
        let p = self.next()? / 3;
        (p < self.points).then_some(p)
    }
}

fn normals3(a: Option<u32>, b: Option<u32>, c: Option<u32>) -> Option<[u32; 3]> {
    Some([a?, b?, c?])
}

/// Reads the triangles of a `PRC_TYPE_TESS_3D` (ISO 14739-1 / PRC WD 7.8.5,
/// 7.8.6). Faces with damaged indices end early; what was read stays.
pub(crate) fn read_tess_3d(t: &PRC_TYPE_TESS_3D) -> RawMesh {
    let mut mesh = RawMesh {
        positions: t
            .tessellation_coordinates
            .coordinates
            .as_chunks::<3>().0.iter()
            .map(|c| [c[0].value as f32, c[1].value as f32, c[2].value as f32])
            .collect(),
        normals: t
            .normal_coordinates
            .as_chunks::<3>().0.iter()
            .map(|c| [c[0].value as f32, c[1].value as f32, c[2].value as f32])
            .collect(),
        crease_angle: t
            .crease_angle
            .as_ref()
            .map(|c| c.value as f32)
            .filter(|c| c.is_finite() && *c > 0.0 && *c < std::f32::consts::PI)
            .unwrap_or(DEFAULT_CREASE),
        ..Default::default()
    };
    let recalc = t.must_calculate_normals.as_ref().is_some_and(|b| b.value);
    let mut damaged = 0usize;
    let mut polyfaces = 0usize;

    'faces: for face in &t.face_tessellation_data {
        let flags = face.used_entities_flag.value;
        let sizes = &face.triangulateddata;
        let styles = &face.line_attributes;
        let mut cur = Cursor {
            idx: &t.triangulated_index_array,
            at: face.start_triangulated.value as usize,
            points: mesh.positions.len() as u32,
            normals: mesh.normals.len() as u32,
            with_normals: !recalc,
            tex: 0,
        };
        let mut si = 0usize;
        let size = |si: &mut usize| -> Option<u32> {
            let v = sizes.get(*si)?.value;
            *si += 1;
            Some(v)
        };
        // Entity counter for per-entity styles.
        let mut entity = 0usize;
        let style_of = |entity: usize| -> Option<u32> {
            let biased = match styles.len() {
                0 => return None,
                1 => styles[0].value,
                _ => styles.get(entity)?.value,
            };
            biased.checked_sub(1)
        };

        for textured in [false, true] {
            let shift = if textured { TEXTURED_SHIFT } else { 0 };
            cur.tex = if textured { face.number_of_textured_coordinate_indices.value as usize } else { 0 };
            if flags & ((POLYFACE | POLYFACE_ONE_NORMAL) << shift) != 0 {
                polyfaces += 1;
                continue 'faces; // "not used" by the format; layout unknown
            }
            for kind in [TRIANGLE, FAN, STRIP, TRIANGLE_ONE_NORMAL, FAN_ONE_NORMAL, STRIP_ONE_NORMAL] {
                if flags & (kind << shift) == 0 {
                    continue;
                }
                let ok = (|| -> Option<()> {
                    match kind {
                        TRIANGLE => {
                            for _ in 0..size(&mut si)? {
                                let (n0, p0) = (cur.normal()?, cur.point()?);
                                let (n1, p1) = (cur.normal()?, cur.point()?);
                                let (n2, p2) = (cur.normal()?, cur.point()?);
                                push(&mut mesh, [p0, p1, p2], normals3(n0, n1, n2), style_of(entity))?;
                                entity += 1;
                            }
                        }
                        TRIANGLE_ONE_NORMAL => {
                            for _ in 0..size(&mut si)? {
                                let n = cur.normal()?;
                                let p = [cur.point()?, cur.point()?, cur.point()?];
                                push(&mut mesh, p, normals3(n, n, n), style_of(entity))?;
                                entity += 1;
                            }
                        }
                        _ => {
                            let fan = kind == FAN || kind == FAN_ONE_NORMAL;
                            let one_normal = kind == FAN_ONE_NORMAL || kind == STRIP_ONE_NORMAL;
                            for _ in 0..size(&mut si)? {
                                let raw = size(&mut si)?;
                                let (single, count) = if one_normal {
                                    (raw & NORMAL_SINGLE != 0, raw & !NORMAL_SINGLE)
                                } else {
                                    (false, raw)
                                };
                                let style = style_of(entity);
                                entity += 1;
                                let shared = if single { Some(cur.normal()?) } else { None };
                                // The last three corners read.
                                let mut first: Option<(Option<u32>, u32)> = None;
                                let mut prev: [Option<(Option<u32>, u32)>; 2] = [None, None];
                                for i in 0..count {
                                    let n = match shared {
                                        Some(n) => n,
                                        None => cur.normal()?,
                                    };
                                    let p = cur.point()?;
                                    let c = (n, p);
                                    if let (Some(a), Some(b)) = (prev[0], prev[1]) {
                                        let (a, b) = if fan {
                                            (first?, b)
                                        } else if i % 2 == 1 {
                                            (b, a) // every other strip triangle is flipped
                                        } else {
                                            (a, b)
                                        };
                                        push(&mut mesh, [a.1, b.1, c.1], normals3(a.0, b.0, c.0), style)?;
                                    }
                                    first = first.or(Some(c));
                                    prev = [prev[1], Some(c)];
                                }
                            }
                        }
                    }
                    Some(())
                })();
                if ok.is_none() {
                    damaged += 1;
                    continue 'faces;
                }
            }
        }
    }
    if damaged > 0 {
        mesh.notes.push(format!("{damaged} faces with damaged triangle data, cut short"));
    }
    if polyfaces > 0 {
        mesh.notes.push(format!("{polyfaces} faces with polygon data, not shown"));
    }
    mesh
}

fn push(mesh: &mut RawMesh, p: [u32; 3], n: Option<[u32; 3]>, style: Option<u32>) -> Option<()> {
    if mesh.tris.len() >= MAX_TRIANGLES {
        return None;
    }
    if p[0] != p[1] && p[1] != p[2] && p[0] != p[2] {
        mesh.tris.push(Tri { p, n, style });
    }
    Some(())
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt();
    if l > 0.0 && l.is_finite() {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        [0.0, 0.0, 0.0]
    }
}

/// Corner normals for the triangles that have none: the area-weighted
/// average of the triangles around the point that lie within the crease
/// angle of the corner's own triangle.
fn computed_normals(mesh: &RawMesh) -> Vec<[[f32; 3]; 3]> {
    // Area-weighted face normals.
    let face: Vec<[f32; 3]> = mesh
        .tris
        .iter()
        .map(|t| {
            let [a, b, c] = t.p.map(|i| mesh.positions[i as usize]);
            cross(sub(b, a), sub(c, a))
        })
        .collect();
    let face_unit: Vec<[f32; 3]> = face.iter().map(|n| unit(*n)).collect();
    // Triangles around every point (CSR layout).
    let mut start = vec![0u32; mesh.positions.len() + 1];
    for t in &mesh.tris {
        for p in t.p {
            start[p as usize + 1] += 1;
        }
    }
    for i in 1..start.len() {
        start[i] += start[i - 1];
    }
    let mut fill = start.clone();
    let mut around = vec![0u32; mesh.tris.len() * 3];
    for (ti, t) in mesh.tris.iter().enumerate() {
        for p in t.p {
            around[fill[p as usize] as usize] = ti as u32;
            fill[p as usize] += 1;
        }
    }
    let cos_crease = mesh.crease_angle.cos();
    mesh.tris
        .iter()
        .enumerate()
        .map(|(ti, t)| {
            if t.n.is_some() {
                return [[0.0; 3]; 3];
            }
            t.p.map(|p| {
                let ring = &around[start[p as usize] as usize..start[p as usize + 1] as usize];
                // A point shared by very many triangles (the tip of a
                // cone): the pairwise test would be quadratic; such a point
                // is not smooth anyway.
                if ring.len() > 256 {
                    return face_unit[ti];
                }
                let mut sum = [0f32; 3];
                for &o in ring {
                    if o as usize == ti || dot(face_unit[ti], face_unit[o as usize]) >= cos_crease {
                        let n = face[o as usize];
                        sum = [sum[0] + n[0], sum[1] + n[1], sum[2] + n[2]];
                    }
                }
                unit(sum)
            })
        })
        .collect()
}

/// Splits a mesh into one indexed geometry per face style. Positions are
/// model space; every geometry has normals.
pub(crate) fn build_geometries(mesh: &RawMesh) -> Vec<(Option<u32>, Geometry)> {
    let computed = if mesh.tris.iter().any(|t| t.n.is_none()) { computed_normals(mesh) } else { Vec::new() };
    let mut out: Vec<(Option<u32>, Geometry)> = Vec::new();
    let mut slot: HashMap<Option<u32>, usize> = HashMap::new();
    // Vertex key: point, then either a stored normal index or the bits of
    // a computed normal (quantized so equal normals share a vertex).
    type Key = (u32, bool, [i32; 3]);
    let mut maps: Vec<HashMap<Key, u32>> = Vec::new();
    for (ti, t) in mesh.tris.iter().enumerate() {
        let gi = *slot.entry(t.style).or_insert_with(|| {
            out.push((t.style, Geometry::default()));
            maps.push(HashMap::new());
            out.len() - 1
        });
        let g = &mut out[gi].1;
        for c in 0..3 {
            let (key, normal): (Key, [f32; 3]) = match t.n {
                Some(n) => ((t.p[c], true, [n[c] as i32, 0, 0]), unit(mesh.normals[n[c] as usize])),
                None => {
                    let n = computed[ti][c];
                    ((t.p[c], false, n.map(|v| (v * 512.0).round() as i32)), n)
                }
            };
            let next = (g.positions.len() / 3) as u32;
            let v = *maps[gi].entry(key).or_insert_with(|| {
                g.positions.extend_from_slice(&mesh.positions[t.p[c] as usize]);
                g.normals.extend_from_slice(&normal);
                next
            });
            g.indices.push(v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(crease: f32, fold: f32) -> RawMesh {
        // Two triangles sharing the edge (0,0,0)-(0,1,0); the second is
        // folded up by `fold` radians around that edge.
        let (s, c) = fold.sin_cos();
        RawMesh {
            positions: vec![[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [c, 0.0, s]],
            tris: vec![
                Tri { p: [0, 1, 2], n: None, style: None },
                Tri { p: [0, 3, 1], n: None, style: None },
            ],
            crease_angle: crease,
            ..Default::default()
        }
    }

    #[test]
    fn computed_normals_are_shared_below_the_crease_angle() {
        let g = &build_geometries(&quad(0.6, 0.2))[0].1;
        // Smooth: the two points on the shared edge are one vertex each.
        assert_eq!(g.positions.len() / 3, 4);
        assert_eq!(g.indices.len(), 6);
        assert_eq!(g.normals.len(), g.positions.len());
    }

    #[test]
    fn computed_normals_split_above_the_crease_angle() {
        let g = &build_geometries(&quad(0.6, 1.5))[0].1;
        // Sharp edge: its two points get one vertex per triangle.
        assert_eq!(g.positions.len() / 3, 6);
        for n in g.normals.as_chunks::<3>().0 {
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!((l - 1.0).abs() < 1e-4, "unit normal, got {n:?}");
        }
    }

    #[test]
    fn geometries_are_split_by_style() {
        let mut m = quad(0.6, 0.0);
        m.tris[1].style = Some(4);
        let g = build_geometries(&m);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].0, None);
        assert_eq!(g[1].0, Some(4));
        assert!(g.iter().all(|(_, g)| g.indices.len() == 3));
    }
}
