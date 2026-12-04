//! 3D content of PDF files: the U3D (ECMA-363) and PRC (ISO 14739-1) model
//! formats used by `/Subtype /3D` annotations.
//!
//! - [`u3d::parse`] decodes a U3D stream into a [`u3d::Scene`]
//!   (node hierarchy, meshes, shaders, materials, lights, views).
//! - [`u3d::write`] encodes triangle meshes as a U3D file that Acrobat and
//!   other 3D PDF viewers display.
//! - [`prc::load`] decodes a PRC stream straight into a
//!   [`render::RenderScene`] (product structure, tessellated bodies, colors).
//! - [`render::prepare`] turns a scene into indexed geometries, instances,
//!   materials, the node tree, cameras and lights for a WebGL renderer;
//!   [`render::pack`] serializes that into one binary buffer.
//!
//! The crate has no PDF dependency: the PDF side (finding annotations,
//! decoding the `/3DD` stream, writing the annotation) lives in
//! `pdf_mutate`.

pub mod prc;
pub mod render;
pub mod u3d;
