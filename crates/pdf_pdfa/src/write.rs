//! Serialisation with PDF/A file-structure rules.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use lopdf::xref::XrefType;
use lopdf::{Document, Object, SaveOptions, StringFormat};

use crate::level::Level;
use crate::util;
use crate::{Ctx, PdfaError, Result};

/// 16 pseudo-random bytes derived from `seed` and the clock.
pub fn random_id(seed: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for round in 0..2u8 {
        let mut h = DefaultHasher::new();
        seed.hash(&mut h);
        t.hash(&mut h);
        round.hash(&mut h);
        std::process::id().hash(&mut h);
        out.extend_from_slice(&h.finish().to_be_bytes());
    }
    out
}

pub fn save(ctx: &mut Ctx) -> Result<Vec<u8>> {
    let level = ctx.level;
    let doc = &mut ctx.doc;
    tidy(doc, ctx.source);

    let mut out = Vec::new();
    write_document(doc, level, &mut out)?;
    if level.allows_object_streams() {
        // lopdf bumps the header for object streams; restore the level's.
        fix_header(&mut out, level.pdf_version());
    }
    out.push(b'\n');
    Ok(out)
}

/// Serialise a document that is not PDF/A: PDF 1.7 with object and
/// cross-reference streams, unreferenced objects left out.
pub fn save_plain(doc: &mut Document, source: &[u8]) -> Result<Vec<u8>> {
    tidy(doc, source);
    doc.version = "1.7".to_string();
    doc.binary_mark = vec![0xE2, 0xE3, 0xCF, 0xD3];
    let mut out = Vec::new();
    write_packed(doc, &mut out)?;
    fix_header(&mut out, "1.7");
    out.push(b'\n');
    Ok(out)
}

/// Trailer, object numbers and stream lengths as every output needs them.
fn tidy(doc: &mut Document, source: &[u8]) {
    // Trailer: /ID (keep the permanent part), no /Encrypt.
    let first = match doc.trailer.get(b"ID") {
        Ok(Object::Array(a)) => match a.first() {
            Some(Object::String(s, _)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        },
        _ => None,
    };
    let seed = source.get(..source.len().min(4096)).unwrap_or(&[]);
    let first = first.unwrap_or_else(|| random_id(seed));
    let second = random_id(&first);
    doc.trailer.set(
        "ID",
        Object::Array(vec![Object::String(first, StringFormat::Hexadecimal), Object::String(second, StringFormat::Hexadecimal)]),
    );
    doc.trailer.remove(b"Encrypt");
    for k in [b"Prev".as_slice(), b"XRefStm", b"Type", b"W", b"Index", b"Filter", b"DecodeParms", b"Length"] {
        doc.trailer.remove(k);
    }

    util::prune_unreachable(doc);
    doc.renumber_objects();

    // Every stream gets a direct, correct /Length.
    for obj in doc.objects.values_mut() {
        if let Object::Stream(s) = obj {
            let len = s.content.len() as i64;
            s.dict.set("Length", len);
            s.allows_compression = false;
        }
    }
}

/// Serialise `doc` in the file structure of `level` (classic
/// cross-reference table for part 1, object and cross-reference streams
/// from part 2 on).
fn write_document<W: std::io::Write>(doc: &mut Document, level: Level, out: &mut W) -> Result<()> {
    doc.version = level.pdf_version().to_string();
    doc.binary_mark = vec![0xE2, 0xE3, 0xCF, 0xD3];
    if level.allows_object_streams() {
        write_packed(doc, out)?;
    } else {
        doc.reference_table.cross_reference_type = XrefType::CrossReferenceTable;
        doc.save_to(out).map_err(|e| PdfaError::Write(e.to_string()))?;
    }
    Ok(())
}

/// Object and cross-reference streams. One object stream for everything:
/// lopdf 0.38 only lists the first object stream in the cross-reference
/// stream, so a second one (more than 100 objects by default) would leave
/// its objects unreachable for strict readers.
fn write_packed<W: std::io::Write>(doc: &mut Document, out: &mut W) -> Result<()> {
    let opts = SaveOptions::builder().use_object_streams(true).use_xref_streams(true).max_objects_per_stream(usize::MAX).compression_level(6).build();
    doc.save_with_options(out, opts).map_err(|e| PdfaError::Write(e.to_string()))
}

fn fix_header(out: &mut [u8], version: &str) {
    let want = format!("%PDF-{version}");
    if out.len() >= want.len() && out.starts_with(b"%PDF-") {
        out[..want.len()].copy_from_slice(want.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A target that cannot take any data (full disk, closed pipe).
    struct Full;

    impl std::io::Write for Full {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn write_errors_are_reported() {
        use std::io::Write;
        assert!(Full.write(b"x").is_err() && Full.flush().is_ok());
        let bytes = crate::common::simple_pdf("Hallo");
        for level in ["1b", "2b", "4"] {
            let level: Level = level.parse().unwrap();
            let mut doc = Document::load_mem(&bytes).unwrap();
            let e = write_document(&mut doc, level, &mut Full).unwrap_err();
            assert!(matches!(&e, PdfaError::Write(m) if !m.is_empty()), "{level}: {e:?}");
            // The same document goes into a buffer without error.
            let mut doc = Document::load_mem(&bytes).unwrap();
            let mut out = Vec::new();
            write_document(&mut doc, level, &mut out).unwrap();
            assert!(out.starts_with(b"%PDF-"));
        }
    }

    #[test]
    fn ids_differ() {
        let a = random_id(b"x");
        let b = random_id(&a);
        assert_eq!(a.len(), 16);
        assert_ne!(a, b);
        let mut h = b"%PDF-1.5\n".to_vec();
        fix_header(&mut h, "1.7");
        assert_eq!(&h, b"%PDF-1.7\n");
    }
}
