//! PRC (Product Representation Compact, ISO 14739-1): the second model
//! format of 3D PDFs, written by CAD exporters.
//!
//! [`load`] decodes a PRC stream into a [`RenderScene`], the same structure
//! the U3D path produces with `render::prepare`, so the viewer treats both
//! formats alike.
//!
//! What is read: the product structure (assemblies, parts, bodies) with
//! names, transforms, visibility and colors/materials, and the triangle
//! meshes: plain tessellation (`PRC_TYPE_TESS_3D`) and, with the feature
//! `prc-compressed-tess`, highly compressed tessellation
//! (`PRC_TYPE_TESS_3D_Compressed`).
//!
//! What is not read: exact geometry (B-rep, NURBS) — a body that has only
//! exact geometry has nothing to draw —, markups/PMI, textures and wire
//! tessellation.
//!
//! The bit stream is parsed by the vendored `prc` crate (`vendor/prc`, MIT);
//! see `docs/prc-viewing.md` for sources and scope.

#[cfg(feature = "prc-compressed-tess")]
mod compressed;
mod scene;
mod tess;

use crate::render::RenderScene;

/// Largest PRC stream that is parsed.
const MAX_FILE_BYTES: usize = 768 << 20;

/// Why a PRC model has nothing the viewer can draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoMesh {
    /// The bodies carry only exact CAD geometry (B-rep), no triangle mesh.
    ExactGeometryOnly,
    /// The only meshes are highly compressed ones and the decoder for them
    /// is not built in or could not decode them.
    CompressedOnly,
    /// No bodies at all (an empty model, or only markups, curves, points).
    Empty,
}

#[derive(Debug, thiserror::Error)]
pub enum PrcError {
    #[error("not a PRC file")]
    NotPrc,
    #[error("PRC data is damaged: {0}")]
    Damaged(String),
    #[error("PRC model too large: {0}")]
    TooLarge(String),
    #[error("PRC model without a triangle mesh: {0:?}")]
    NoMesh(NoMesh),
}

impl PrcError {
    /// Stable code for the UI: `not-prc`, `damaged`, `too-large`,
    /// `exact-geometry-only`, `compressed-only`, `empty`.
    pub fn code(&self) -> &'static str {
        match self {
            PrcError::NotPrc => "not-prc",
            PrcError::Damaged(_) => "damaged",
            PrcError::TooLarge(_) => "too-large",
            PrcError::NoMesh(NoMesh::ExactGeometryOnly) => "exact-geometry-only",
            PrcError::NoMesh(NoMesh::CompressedOnly) => "compressed-only",
            PrcError::NoMesh(NoMesh::Empty) => "empty",
        }
    }
}

/// What a PRC stream contains, for diagnostics and tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// PRC version the file was written with.
    pub version: u32,
    pub file_structures: usize,
    pub product_occurrences: usize,
    pub part_definitions: usize,
    /// Tessellations by kind, as stored (not all need to be referenced).
    pub tess_plain: usize,
    pub tess_compressed: usize,
    pub tess_wire: usize,
    pub tess_markup: usize,
    /// Bodies placed in the scene that have a mesh.
    pub bodies_with_mesh: usize,
    /// Bodies with exact geometry but no tessellation.
    pub bodies_exact_only: usize,
    /// Bodies whose highly compressed mesh could not be decoded.
    pub bodies_compressed_failed: usize,
}

/// A decoded PRC model.
pub struct Model {
    pub scene: RenderScene,
    pub summary: Summary,
}

/// Decodes a PRC stream for the viewer. Never panics on damaged input: the
/// parser runs behind a panic guard with a memory budget.
pub fn load(bytes: &[u8]) -> Result<Model, PrcError> {
    let parsed = parse(bytes)?;
    // The conversion indexes untrusted data as well; it is written without
    // panicking paths, the guard is a second line of defence.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scene::build(&parsed))) {
        Ok(r) => r,
        Err(_) => Err(PrcError::Damaged("unexpected structure".into())),
    }
}

/// Parses the sections needed for display (globals, tree, tessellation;
/// not the exact geometry) with the vendored parser.
fn parse(bytes: &[u8]) -> Result<prc::common::ParsedPrc, PrcError> {
    if !bytes.starts_with(b"PRC") {
        return Err(PrcError::NotPrc);
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(PrcError::TooLarge(format!("{} MB", bytes.len() >> 20)));
    }
    let opts = prc::common::ParsingOptions {
        verbose: false,
        all: false,
        globals: true,
        tree: true,
        tess: true,
        geom: false,
        extgeom: false,
        schema: true,
        modelfile: true,
        dump_attachments: false,
    };
    // Parsed structures take a multiple of the stream size (every number is
    // its own value). Real files stay far below this budget; a file that
    // announces huge arrays runs into it instead of exhausting memory.
    let budget = (256usize << 20).saturating_add(bytes.len().saturating_mul(64)).min(6 << 30);
    let joined = std::thread::scope(|s| {
        std::thread::Builder::new()
            .name("prc-parse".into())
            // Nested sets and markups recurse; give them room.
            .stack_size(64 << 20)
            .spawn_scoped(s, || {
                prc::limits::set_memory_budget(budget);
                prc::common::prc_describe(bytes, "model.prc", &opts)
            })
            .map(|h| h.join())
    });
    match joined {
        Err(e) => Err(PrcError::Damaged(format!("cannot start the parser: {e}"))),
        Ok(Err(_)) => Err(PrcError::Damaged("the parser gave up on this file".into())),
        Ok(Ok(Err(e))) => {
            let msg = e.to_string();
            if msg.contains("budget") || msg.contains("too large") {
                Err(PrcError::TooLarge(msg))
            } else {
                Err(PrcError::Damaged(msg))
            }
        }
        Ok(Ok(Ok(p))) => Ok(p),
    }
}

/// Dev probe (examples): decodes a compressed tessellation and returns
/// points (relative to its origin), triangles in stored order, a score of
/// irregularities met (0 = clean), normal bits read/present and the number
/// of triangles without area whose winding had to be tried both ways.
#[cfg(feature = "prc-compressed-tess")]
#[doc(hidden)]
#[allow(clippy::type_complexity)]
pub fn debug_decode_compressed(t: &prc::prc_gen::PRC_TYPE_TESS_3D_Compressed) -> Result<(Vec<[f64; 3]>, Vec<[u32; 3]>, usize, (usize, usize), usize), String> {
    compressed::decode_raw(t).map(|d| (d.pos, d.tris, d.faults, d.bits, d.decided))
}

/// Dev probe: describe triangles `lo..=hi` of the next decodes on stderr.
#[cfg(feature = "prc-compressed-tess")]
#[doc(hidden)]
pub fn debug_trace_compressed(range: Option<(usize, usize)>) {
    compressed::TRACE.with(|t| t.set(range));
}

/// Dev probe: flip the walking winding at these triangles in the next decodes.
#[cfg(feature = "prc-compressed-tess")]
#[doc(hidden)]
pub fn debug_force_compressed(flips: Vec<usize>) {
    compressed::FORCE.with(|f| *f.borrow_mut() = flips);
}

#[cfg(feature = "prc-compressed-tess")]
#[doc(hidden)]
pub fn debug_f32pos(on: bool) {
    compressed::F32POS.with(|f| f.set(on));
}

#[cfg(feature = "prc-compressed-tess")]
#[doc(hidden)]
pub fn debug_zstat() -> [[usize; 5]; 4] {
    compressed::ZSTAT.with(|z| *z.borrow())
}

#[cfg(feature = "prc-compressed-tess")]
#[doc(hidden)]
pub fn debug_ortho2(on: bool) {
    compressed::ORTHO2.with(|f| f.set(on));
}

#[cfg(feature = "prc-compressed-tess")]
#[doc(hidden)]
pub fn debug_ortho_count() -> usize {
    compressed::ORTHOCOUNT.with(|f| f.replace(0))
}

#[cfg(feature = "prc-compressed-tess")]
#[doc(hidden)]
pub fn debug_planev(on: bool) {
    compressed::PLANEV.with(|f| f.set(on));
}

#[cfg(feature = "prc-compressed-tess")]
#[doc(hidden)]
pub fn debug_xmode(m: u8) {
    compressed::XMODE.with(|f| f.set(m));
}

#[cfg(feature = "prc-compressed-tess")]
#[doc(hidden)]
pub fn debug_pos32(on: bool) {
    compressed::POS32.with(|f| f.set(on));
}
