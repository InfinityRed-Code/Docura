// -*- mode: rust; coding: utf-8-unix -*-
//
// SPDX-License-Identifier: MIT
//
// SPDX-FileCopyrightText: Copyright Kristóf Ralovich (C) 2025-2026. All rights reserved.
//

// Docura: every module is public (upstream exposes them only when fuzzing),
// the C API and the tests that need upstream's test data are left out.
mod brep_data_compress;
pub mod builtin;
pub mod builtin_ana;
pub mod builtin_byte_aligned;
pub mod common;
pub mod compressed_nurbs;
pub mod constants;
pub mod decompress;
pub mod double;
pub mod huffman;
pub mod indent;
pub mod limits;
pub mod prc_gen;
pub mod schema;
pub mod tess_3d_compressed;
pub mod tess_3d_wire;
pub mod test_common;
pub mod vec3;

/// Library/crate version.
#[allow(unused)]
pub const LIBPRC_VERSION: &str = env!("CARGO_PKG_VERSION");
#[allow(unused)]
pub const LIBPRC_VERSION_MAJOR: &str = env!("CARGO_PKG_VERSION_MAJOR");
#[allow(unused)]
pub const LIBPRC_VERSION_MINOR: &str = env!("CARGO_PKG_VERSION_MINOR");
#[allow(unused)]
pub const LIBPRC_VERSION_PATCH: &str = env!("CARGO_PKG_VERSION_PATCH");
/// Version of the PRC specification implemented.
pub const LIBPRC_PRC_SPEC_VERSION: u32 = 8137;
/// Version of the JSON representation.
pub const LIBPRC_JSON_SCHEMA_VERSION: u32 = 20261028;
