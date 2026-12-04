// -*- mode: rust; coding: utf-8-unix -*-

// SPDX-License-Identifier: MIT
//
// SPDX-FileCopyrightText: Copyright Kristóf Ralovich (C) 2025-2026.
// All rights reserved.

use crate::function;
use deflate::deflate_bytes_zlib;
use measure_time::debug_time;
use std::io;

pub fn decompress(section_compressed: &[u8]) -> std::io::Result<Vec<u8>> {
    debug_time!("{}", function!());
    // Docura: inflate in pieces, charged to the memory budget and capped.
    let mut stream = inflate::InflateStream::from_zlib();
    let mut out: Vec<u8> = Vec::new();
    let mut rest = section_compressed;
    while !rest.is_empty() {
        let (used, piece) = stream.update(rest).map_err(io::Error::other)?;
        if out.len() + piece.len() > crate::limits::MAX_NUM_DECOMPRESSED_SECTION_BYTES {
            return Err(io::Error::other("decompressed PRC section too large"));
        }
        crate::limits::charge_bytes(piece.len())?;
        out.extend_from_slice(piece);
        if used == 0 && piece.is_empty() {
            break;
        }
        rest = &rest[used..];
    }
    Ok(out)
}

pub fn compress(section_uncompressed: &[u8]) -> Result<Vec<u8>, String> {
    debug_time!("{}", function!());
    Ok(deflate_bytes_zlib(section_uncompressed))
}
