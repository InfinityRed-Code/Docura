//! Decoder for highly compressed tessellation (`PRC_TYPE_TESS_3D_Compressed`).

use prc::prc_gen::PRC_TYPE_TESS_3D_Compressed;

use super::tess::RawMesh;

pub(crate) fn decode(_t: &PRC_TYPE_TESS_3D_Compressed) -> Result<RawMesh, String> {
    Err("not implemented".into())
}
