//! Product structure of a PRC file → the renderer's scene: the tree of
//! product occurrences is expanded (a part used five times becomes five
//! tree nodes and five instances of one geometry), transforms are composed
//! and colors resolved along the way.

use std::collections::{HashMap, HashSet};

use prc::common::{ParsedPrc, ParsedPrcFileStructure};
use prc::prc_gen::{
    GraphicsContent, Material_idConcrete, PRC_TYPE_ASM_ProductOccurrence, PRC_TYPE_ASM_ProductOccurrence_locationConcrete as Location,
    PRC_TYPE_MISC_CartesianTransformation, PRC_TYPE_MISC_GeneralTransformation, PRC_TYPE_RI_CoordinateSystem_transformConcrete as CsTransform,
    PRC_TYPE_RI_RepresentationItem, PRC_TYPE_RI_RepresentationItem_dataConcrete as Ri, PRC_TYPE_ROOT_PRCBaseWithGraphics,
    PRC_TYPE_TESS_idConcrete as Tess, RepresentationItemContent, Transformation3D, UniqueId, Vector3D,
};

use super::tess::{build_geometries, read_tess_3d, RawMesh, MAX_TRIANGLES};
use super::{LoadOptions, Model, NoMesh, PrcError, Summary};
use crate::render::{Instance, RenderMaterial, RenderScene, TreeNode};
use crate::u3d::Mat4;

/// Tree nodes and instances that are created at most (an expanded assembly
/// can multiply a small file).
const MAX_NODES: usize = 400_000;
const MAX_DEPTH: usize = 64;

// GraphicsContent behavior bits (PRC WD 7.2.4.2).
const SHOW: u16 = 0x0001;
const FATHER_HERIT_SHOW: u16 = 0x0004;
const FATHER_HERIT_COLOR: u16 = 0x0010;
const REMOVED: u16 = 0x2000;

// Product flags (7.3.10.3.2).
const PRODUCT_DEFAULT: i8 = 0x01;
const PRODUCT_CONTAINER: i8 = 0x04;
const PRODUCT_CONFIG: i8 = 0x08;
const PRODUCT_VIEW: i8 = 0x10;

/// Column-major 4x4 in double precision (CAD coordinates can be large).
type M4 = [f64; 16];

const ID: M4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

fn mul(a: &M4, b: &M4) -> M4 {
    let mut r = [0f64; 16];
    for c in 0..4 {
        for row in 0..4 {
            r[c * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[c * 4 + k]).sum();
        }
    }
    r
}

fn to_f32(m: &M4) -> Mat4 {
    let mut r = [0f32; 16];
    for (o, v) in r.iter_mut().zip(m) {
        *o = *v as f32;
    }
    r
}

fn v3(v: &Vector3D) -> [f64; 3] {
    [v.x.value, v.y.value, v.z.value]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Matrix of a cartesian transformation (PRC WD 7.4.11).
fn cartesian(t: &Transformation3D) -> M4 {
    let mirror = t.behavior.value & 0x04 != 0;
    let (mut x, mut y, mut z) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
    if let Some(m) = &t.non_ortho_matrix {
        (x, y, z) = (v3(&m[0]), v3(&m[1]), v3(&m[2]));
    } else if let Some(r) = &t.rotation {
        (x, y) = (v3(&r[0]), v3(&r[1]));
        z = if mirror { cross(y, x) } else { cross(x, y) };
    }
    let s = match (&t.non_uniform_scale, &t.scale) {
        (Some(s), _) => v3(s),
        (None, Some(s)) => [s.value; 3],
        _ => [1.0; 3],
    };
    let tr = t.translation.as_ref().map(v3).unwrap_or([0.0; 3]);
    [
        x[0] * s[0], x[1] * s[0], x[2] * s[0], 0.0, //
        y[0] * s[1], y[1] * s[1], y[2] * s[1], 0.0, //
        z[0] * s[2], z[1] * s[2], z[2] * s[2], 0.0, //
        tr[0], tr[1], tr[2], 1.0,
    ]
}

fn finite(m: M4) -> Option<M4> {
    m.iter().all(|v| v.is_finite()).then_some(m)
}

fn cartesian_matrix(t: &PRC_TYPE_MISC_CartesianTransformation) -> Option<M4> {
    finite(cartesian(&t.transform))
}

/// The 16 coefficients are stored column by column (7.4.9).
fn general_matrix(t: &PRC_TYPE_MISC_GeneralTransformation) -> Option<M4> {
    let mut m = [0f64; 16];
    for (o, v) in m.iter_mut().zip(&t.general_transform) {
        *o = v.value;
    }
    finite(m)
}

/// Color and visibility state handed down the tree.
#[derive(Clone)]
struct Inherited {
    material: Option<RenderMaterial>,
    /// An ancestor forces its color on everything below.
    force_material: bool,
    shown: bool,
    force_shown: bool,
}

struct Builder<'a> {
    prc: &'a ParsedPrc,
    /// File structure index by its unique id.
    by_uuid: HashMap<[u32; 4], usize>,
    out: RenderScene,
    summary: Summary,
    names: HashMap<String, u32>,
    /// Geometries of a tessellation: (style of the faces, geometry index).
    #[allow(clippy::type_complexity)]
    meshes: HashMap<(usize, usize), std::rc::Rc<Vec<(Option<u32>, u32)>>>,
    materials: HashMap<(usize, u32), Option<RenderMaterial>>,
    triangles: usize,
    bounds: Option<([f32; 3], [f32; 3])>,
    notes: Vec<String>,
    truncated: bool,
    /// Highly compressed tessellations that could not be decoded reliably.
    failed: HashSet<(usize, usize)>,
}

fn uuid(u: &UniqueId) -> [u32; 4] {
    [u.unique_id0.value, u.unique_id1.value, u.unique_id2.value, u.unique_id3.value]
}

fn entity_name(base: &PRC_TYPE_ROOT_PRCBaseWithGraphics) -> String {
    base.base.base.entity_name.name.as_ref().map(|s| utf8_name(s.value.trim())).unwrap_or_default()
}

/// The parser turns every byte of a PRC string into one `char` (some
/// writers store Latin-1). CAD exporters write UTF-8, which then shows as
/// "VolumenkÃ¶rper": the bytes are put back together when they are valid
/// UTF-8, other names stay as read.
fn utf8_name(s: &str) -> String {
    if s.is_ascii() {
        return s.to_string();
    }
    let bytes: Option<Vec<u8>> = s.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect();
    bytes.and_then(|b| String::from_utf8(b).ok()).unwrap_or_else(|| s.to_string())
}

/// (style index, behavior bits) of an entity with graphics.
fn graphics(g: &Option<GraphicsContent>) -> Option<(Option<u32>, u16)> {
    let g = g.as_ref()?;
    Some((g.biased_index_of_line_style.value.checked_sub(1), g.behavior_bit_field.value))
}

const DEFAULT_MATERIAL: RenderMaterial = RenderMaterial {
    diffuse: [0.75, 0.75, 0.75, 1.0],
    ambient: [0.0; 3],
    specular: [0.2; 3],
    emissive: [0.0; 3],
    layers: Vec::new(),
    vertex_colors: false,
    lighting: true,
};

impl<'a> Builder<'a> {
    fn fs(&self, i: usize) -> Option<&'a ParsedPrcFileStructure> {
        self.prc.fsi.get(i)
    }

    fn note(&mut self, s: String) {
        if !self.notes.contains(&s) && self.notes.len() < 20 {
            self.notes.push(s);
        }
    }

    /// A name no other tree node has: the viewer addresses nodes by name.
    fn unique(&mut self, wanted: &str, fallback: &str) -> String {
        let base = if wanted.is_empty() { fallback } else { wanted };
        let n = self.names.entry(base.to_string()).or_insert(0);
        *n += 1;
        if *n == 1 {
            base.to_string()
        } else {
            let mut k = *n;
            loop {
                let candidate = format!("{base} ({k})");
                if !self.names.contains_key(&candidate) {
                    self.names.insert(candidate.clone(), 1);
                    return candidate;
                }
                k += 1;
            }
        }
    }

    /// Color `index` of a file structure: indices count single values of
    /// the RGB array, so they are multiples of three.
    fn color(&self, fs: usize, biased: u32) -> Option<[f32; 3]> {
        let i = biased.checked_sub(1)? as usize;
        let colors = &self.fs(fs)?.glob.global_data.colors;
        let c = colors.get(i / 3)?;
        Some([c.red.value as f32, c.green.value as f32, c.blue.value as f32].map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }))
    }

    /// The material of style `style` (0-based) of file structure `fs`.
    fn material(&mut self, fs: usize, style: u32) -> Option<RenderMaterial> {
        if let Some(m) = self.materials.get(&(fs, style)) {
            return m.clone();
        }
        let m = self.material_uncached(fs, style);
        self.materials.insert((fs, style), m.clone());
        m
    }

    fn material_uncached(&mut self, fs: usize, style: u32) -> Option<RenderMaterial> {
        let glob = &self.fs(fs)?.glob.global_data;
        let s = glob.styles.get(style as usize)?;
        let mut m = DEFAULT_MATERIAL.clone();
        if s.is_material.value {
            let mut index = s.biased_color_index.value.checked_sub(1)? as usize;
            // A texture application wraps a generic material.
            let mut textured = false;
            let mut generic = None;
            for _ in 0..8 {
                match &glob.materials.get(index)?.id_concrete {
                    Material_idConcrete::m(g) => {
                        generic = Some(g);
                        break;
                    }
                    Material_idConcrete::ta(t) => {
                        textured = true;
                        index = t.biased_material_generic_index.value.checked_sub(1)? as usize;
                    }
                    Material_idConcrete::Invalid(_) => return None,
                }
            }
            let g = generic?;
            if textured {
                self.note("textures are not shown".into());
            }
            let diffuse = self.color(fs, g.biased_diffuse_index.value).unwrap_or([0.75; 3]);
            let alpha = g.diffuse_alpha.value as f32;
            m.diffuse = [diffuse[0], diffuse[1], diffuse[2], if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 1.0 }];
            m.ambient = self.color(fs, g.biased_ambient_index.value).unwrap_or([0.0; 3]);
            m.specular = self.color(fs, g.biased_specular_index.value).unwrap_or([0.2; 3]);
            m.emissive = self.color(fs, g.biased_emissive_index.value).unwrap_or([0.0; 3]);
        } else {
            let c = self.color(fs, s.biased_color_index.value)?;
            m.diffuse = [c[0], c[1], c[2], 1.0];
        }
        if s.is_transparency.value {
            if let Some(t) = &s.transparency {
                // 0 = transparent, 255 = opaque.
                m.diffuse[3] *= (t.value as u8) as f32 / 255.0;
            }
        }
        Some(m)
    }

    fn material_index(&mut self, m: &RenderMaterial) -> u32 {
        match self.out.materials.iter().position(|x| x == m) {
            Some(i) => i as u32,
            None => {
                self.out.materials.push(m.clone());
                self.out.materials.len() as u32 - 1
            }
        }
    }

    /// Applies an entity's own graphics to the inherited state. `None` when
    /// the entity was removed from the tree.
    fn inherit(&mut self, parent: &Inherited, fs: usize, g: &Option<GraphicsContent>) -> Option<Inherited> {
        let mut state = parent.clone();
        let Some((style, behavior)) = graphics(g) else { return Some(state) };
        if behavior & REMOVED != 0 {
            return None;
        }
        if !(parent.force_material && parent.material.is_some()) {
            if let Some(m) = style.and_then(|s| self.material(fs, s)) {
                state.material = Some(m);
            }
        }
        state.force_material |= behavior & FATHER_HERIT_COLOR != 0;
        if !parent.force_shown {
            state.shown = behavior & SHOW != 0;
        }
        state.force_shown |= behavior & FATHER_HERIT_SHOW != 0;
        Some(state)
    }

    /// Geometries of tessellation `index` of file structure `fs`, decoded
    /// once.
    fn mesh(&mut self, fs: usize, index: usize) -> std::rc::Rc<Vec<(Option<u32>, u32)>> {
        if let Some(m) = self.meshes.get(&(fs, index)) {
            return m.clone();
        }
        let mut parts = Vec::new();
        let raw: Option<RawMesh> = match self.fs(fs).and_then(|f| f.tess.tess.get(index)).map(|t| &t.id_concrete) {
            Some(Tess::tess_3d(t)) => Some(read_tess_3d(t)),
            #[cfg(feature = "prc-compressed-tess")]
            Some(Tess::tess_3d_compressed(t)) => match super::compressed::decode(t) {
                Ok(m) => Some(m),
                Err(e) => {
                    self.failed.insert((fs, index));
                    self.note(e);
                    None
                }
            },
            #[cfg(not(feature = "prc-compressed-tess"))]
            Some(Tess::tess_3d_compressed(_)) => {
                self.failed.insert((fs, index));
                self.note("highly compressed meshes are not supported in this build".into());
                None
            }
            _ => None,
        };
        if let Some(raw) = raw {
            for n in &raw.notes {
                self.note(n.clone());
            }
            if self.triangles + raw.tris.len() > MAX_TRIANGLES {
                self.truncated = true;
            } else {
                self.triangles += raw.tris.len();
                for (style, g) in build_geometries(&raw) {
                    if g.indices.is_empty() {
                        continue;
                    }
                    self.out.geometries.push(g);
                    parts.push((style, self.out.geometries.len() as u32 - 1));
                }
            }
        }
        let parts = std::rc::Rc::new(parts);
        self.meshes.insert((fs, index), parts.clone());
        parts
    }

    fn grow_bounds(&mut self, geometry: u32, m: &M4) {
        let g = &self.out.geometries[geometry as usize];
        for p in g.positions.as_chunks::<3>().0 {
            let (x, y, z) = (p[0] as f64, p[1] as f64, p[2] as f64);
            let w = [
                (m[0] * x + m[4] * y + m[8] * z + m[12]) as f32,
                (m[1] * x + m[5] * y + m[9] * z + m[13]) as f32,
                (m[2] * x + m[6] * y + m[10] * z + m[14]) as f32,
            ];
            if !w.iter().all(|v| v.is_finite()) {
                continue;
            }
            let b = self.bounds.get_or_insert((w, w));
            for k in 0..3 {
                b.0[k] = b.0[k].min(w[k]);
                b.1[k] = b.1[k].max(w[k]);
            }
        }
    }

    fn full(&mut self) -> bool {
        if self.out.tree.len() >= MAX_NODES || self.out.instances.len() >= MAX_NODES {
            self.truncated = true;
        }
        self.truncated
    }

    /// The file structure an occurrence reference points into.
    fn target_fs(&self, here: usize, id: &Option<prc::prc_gen::FileIdentifier>) -> Option<usize> {
        match id {
            Some(f) if !f.flag.value => self.by_uuid.get(&uuid(f.unique_id.as_ref()?)).copied(),
            _ => Some(here),
        }
    }

    fn occurrence(&self, fs: usize, index: usize) -> Option<&'a PRC_TYPE_ASM_ProductOccurrence> {
        self.fs(fs)?.tree.products.get(index)
    }

    /// Places product occurrence `index` of file structure `fs` and
    /// everything below it.
    #[allow(clippy::too_many_arguments)]
    fn walk_occurrence(&mut self, fs: usize, index: usize, parent: &str, path: &[String], world: &M4, inherited: &Inherited, depth: usize) {
        if depth > MAX_DEPTH || self.full() {
            return;
        }
        let Some(po) = self.occurrence(fs, index) else { return };
        if po.product_behavior.value & 0x01 != 0 {
            return; // suppressed
        }
        let Some(mut state) = self.inherit(inherited, fs, &po.base.graphics_content) else { return };

        // The occurrence itself, then its prototype / external data chain:
        // what the occurrence does not define comes from there.
        let mut name = entity_name(&po.base);
        let mut location: Option<M4> = None;
        let mut part: Option<(usize, usize)> = None;
        let mut children: Vec<(usize, usize)> = Vec::new();
        let (mut cur_fs, mut cur) = (fs, po);
        for hop in 0..16 {
            if hop > 0 {
                if name.is_empty() {
                    name = entity_name(&cur.base);
                }
                if let Some(s) = self.inherit(&state, cur_fs, &cur.base.graphics_content) {
                    // Only what the occurrence left open: its own color wins.
                    if state.material.is_none() {
                        state.material = s.material;
                    }
                }
            }
            if location.is_none() && cur.has_transformation.value {
                location = match &cur.location_concrete {
                    Location::ct(t) => cartesian_matrix(t),
                    Location::gt(t) => general_matrix(t),
                    Location::Invalid(_) => None,
                };
            }
            let refs = &cur.references_product_occurrence;
            if part.is_none() {
                if let Some(p) = refs.biased_index_part.value.checked_sub(1) {
                    part = Some((cur_fs, p as usize));
                }
            }
            if children.is_empty() {
                children = refs.index_child_occurrence.iter().map(|c| (cur_fs, c.value as usize)).collect();
            }
            // Follow the prototype, else the external data.
            let next = if let Some(p) = refs.biased_index_prototype.value.checked_sub(1) {
                self.target_fs(cur_fs, &refs.prototype_in_same_file_structure).map(|f| (f, p as usize))
            } else if let Some(e) = refs.biased_index_external_data.value.checked_sub(1) {
                self.target_fs(cur_fs, &refs.external_data_in_same_file_structure).map(|f| (f, e as usize))
            } else {
                None
            };
            let Some((nfs, nidx)) = next else { break };
            let Some(npo) = self.occurrence(nfs, nidx) else { break };
            if std::ptr::eq(npo, po) {
                break;
            }
            (cur_fs, cur) = (nfs, npo);
        }

        let part_def = part.and_then(|(pfs, pi)| Some((pfs, self.fs(pfs)?.tree.parts.get(pi)?)));
        if name.is_empty() {
            if let Some((_, p)) = part_def {
                name = entity_name(&p.base);
            }
        }
        let name = self.unique(&name, if children.is_empty() { "Part" } else { "Assembly" });
        self.out.tree.push(TreeNode { name: name.clone(), kind: "group", parents: vec![parent.to_string()] });
        let world = match location {
            Some(l) => mul(world, &l),
            None => *world,
        };
        let mut path = path.to_vec();
        path.push(name.clone());

        // A container of configurations shows the default one.
        let flags: Vec<i8> = children
            .iter()
            .map(|c| self.occurrence(c.0, c.1).map(|o| o.product_information.product_information_flags.value).unwrap_or(0))
            .collect();
        let own_flags = po.product_information.product_information_flags.value;
        let is_config = |f: i8| f & PRODUCT_CONFIG != 0;
        let choose = own_flags & PRODUCT_CONTAINER != 0 && flags.iter().filter(|f| is_config(**f)).count() > 1;
        let shown_config = flags
            .iter()
            .position(|f| is_config(*f) && f & PRODUCT_DEFAULT != 0)
            .or_else(|| flags.iter().position(|f| is_config(*f)));
        for (i, c) in children.iter().enumerate() {
            if flags[i] & PRODUCT_VIEW != 0 {
                continue; // another arrangement of the same occurrences
            }
            if choose && is_config(flags[i]) && Some(i) != shown_config {
                continue;
            }
            self.walk_occurrence(c.0, c.1, &name, &path, &world, &state, depth + 1);
        }

        if let Some((pfs, p)) = part_def {
            if let Some(state) = self.inherit(&state, pfs, &p.base.graphics_content) {
                for item in &p.representation_items {
                    self.walk_item(pfs, item, &name, &path, &world, &state, depth + 1);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_item(&mut self, fs: usize, item: &'a PRC_TYPE_RI_RepresentationItem, parent: &str, path: &[String], world: &M4, inherited: &Inherited, depth: usize) {
        if depth > MAX_DEPTH + 16 || self.full() {
            return;
        }
        // (content, is a body, has exact geometry)
        let (content, body, exact): (&RepresentationItemContent, bool, bool) = match &item.data_concrete {
            Ri::bm(b) => (&b.item_content, true, b.exact_geometry.value),
            Ri::pbm(b) => (&b.item_content, true, false),
            Ri::s(s) => (&s.item_content, false, false),
            // Curves, wires, points, planes, directions, coordinate systems.
            _ => return,
        };
        let Some(state) = self.inherit(inherited, fs, &content.base.graphics_content) else { return };
        let world = match content.biased_index_local_coordinate_system.value.checked_sub(1) {
            Some(i) => {
                let cs = self.fs(fs).and_then(|f| f.glob.global_data.ref_coords.get(i as usize));
                let m = cs.and_then(|cs| match &cs.transform_concrete {
                    CsTransform::ct(t) => cartesian_matrix(t),
                    CsTransform::gt(t) => general_matrix(t),
                    CsTransform::Invalid(_) => None,
                });
                match m {
                    Some(m) => mul(world, &m),
                    None => *world,
                }
            }
            None => *world,
        };
        let wanted = entity_name(&content.base);

        if let Ri::s(set) = &item.data_concrete {
            let name = self.unique(&wanted, "Set");
            self.out.tree.push(TreeNode { name: name.clone(), kind: "group", parents: vec![parent.to_string()] });
            let mut path = path.to_vec();
            path.push(name.clone());
            for child in &set.representation_items {
                self.walk_item(fs, child, &name, &path, &world, &state, depth + 1);
            }
            return;
        }
        debug_assert!(body);
        let Some(tess) = content.biased_index_tessellation.value.checked_sub(1) else {
            if exact {
                self.summary.bodies_exact_only += 1;
            }
            return;
        };
        let parts = self.mesh(fs, tess as usize);
        if parts.is_empty() {
            if self.failed.contains(&(fs, tess as usize)) && state.shown {
                self.summary.bodies_compressed_failed += 1;
            }
            return;
        }
        self.summary.bodies_with_mesh += 1;
        if !state.shown {
            return; // hidden in the file
        }
        let name = self.unique(&wanted, "Body");
        self.out.tree.push(TreeNode { name: name.clone(), kind: "model", parents: vec![parent.to_string()] });
        let mut path = path.to_vec();
        path.push(name.clone());
        let matrix = to_f32(&world);
        for (style, geometry) in parts.iter() {
            // A face's own style, unless an ancestor forces its color.
            let face = if state.force_material && state.material.is_some() { None } else { style.and_then(|s| self.material(fs, s)) };
            let material = face.or_else(|| state.material.clone()).unwrap_or(DEFAULT_MATERIAL);
            let material = self.material_index(&material);
            self.grow_bounds(*geometry, &world);
            self.out.instances.push(Instance { node: name.clone(), path: path.clone(), matrix, geometry: *geometry, material });
        }
    }
}

pub(super) fn build(prc: &ParsedPrc, options: &LoadOptions) -> Result<Model, PrcError> {
    let mut b = Builder {
        prc,
        by_uuid: prc.fsi.iter().enumerate().map(|(i, f)| (f.uuid, i)).collect(),
        out: RenderScene::default(),
        summary: Summary { version: prc.verauth, file_structures: prc.fsi.len(), ..Default::default() },
        names: HashMap::new(),
        meshes: HashMap::new(),
        materials: HashMap::new(),
        triangles: 0,
        bounds: None,
        notes: Vec::new(),
        truncated: false,
        failed: HashSet::new(),
    };
    for f in &prc.fsi {
        b.summary.product_occurrences += f.tree.products.len();
        b.summary.part_definitions += f.tree.parts.len();
        for t in &f.tess.tess {
            match &t.id_concrete {
                Tess::tess_3d(_) => b.summary.tess_plain += 1,
                Tess::tess_3d_compressed(_) => b.summary.tess_compressed += 1,
                Tess::tess_3d_wire(_) => b.summary.tess_wire += 1,
                Tess::tess_markup(_) => b.summary.tess_markup += 1,
                Tess::Invalid(_) => {}
            }
        }
    }

    let root = Inherited { material: None, force_material: false, shown: true, force_shown: false };
    for r in &prc.mf.product_occurrences {
        let Some(&fs) = b.by_uuid.get(&uuid(&r.unique_id)) else { continue };
        // Stored as index + 1.
        let Some(index) = r.root_index.value.checked_sub(1) else { continue };
        b.walk_occurrence(fs, index as usize, "", &[], &ID, &root, 0);
    }

    if b.summary.bodies_compressed_failed > 0 && (!options.partial || b.out.instances.is_empty()) {
        // Highly compressed meshes that could not be decoded reliably: a
        // model is shown only without torn geometry.
        return Err(PrcError::NoMesh(NoMesh::CompressedUnverified));
    }
    if b.out.instances.is_empty() {
        let s = &b.summary;
        return Err(PrcError::NoMesh(if s.bodies_exact_only > 0 {
            NoMesh::ExactGeometryOnly
        } else {
            NoMesh::Empty
        }));
    }
    if b.truncated {
        b.notes.push("model too large, shown in part".into());
    }
    if b.summary.bodies_exact_only > 0 {
        b.notes.push(format!("{} bodies with exact geometry only, not shown", b.summary.bodies_exact_only));
    }
    b.out.missing_bodies = b.summary.bodies_compressed_failed;
    if prc.mf.units_from_cad_file.value {
        let mm = prc.mf.units_in_mm.value;
        if mm.is_finite() && mm > 0.0 {
            b.out.units_m = Some(mm / 1000.0);
        }
    }
    b.out.bounds = b.bounds;
    b.out.warnings = b.notes;
    Ok(Model { scene: b.out, summary: b.summary })
}

#[cfg(test)]
mod tests {
    use super::utf8_name;

    #[test]
    fn names_stored_as_utf8_are_decoded() {
        // "Volumenkörper1" as the parser hands it over: one char per byte.
        let read: String = "Volumenkörper1".bytes().map(char::from).collect();
        assert_eq!(utf8_name(&read), "Volumenkörper1");
        assert_eq!(utf8_name("Part 1"), "Part 1");
        // Latin-1 (not valid UTF-8) stays as read.
        let latin1: String = [b'K', 0xF6, b'r', b'p', b'e', b'r'].iter().map(|&b| char::from(b)).collect();
        assert_eq!(utf8_name(&latin1), "Körper");
    }
}
