//! Where the bytes of a PDF are: stored stream bytes per kind of stream,
//! and what is left for objects, cross-reference and syntax.
//!
//! ```text
//! cargo run --release -p pdf_pdfa --example pdf_breakdown -- <a.pdf> [b.pdf ...]
//! ```
//!
//! With several files (the same document from different converters) the
//! columns stand side by side. `--list` also prints the largest streams.

use std::collections::{BTreeMap, BTreeSet};

use lopdf::{Document, Object, ObjectId};

fn refs_under(doc: &Document, keys: &[&[u8]]) -> BTreeSet<ObjectId> {
    let mut out = BTreeSet::new();
    let mut visit = |d: &lopdf::Dictionary| {
        for k in keys {
            match d.get(k) {
                Ok(Object::Reference(id)) => {
                    out.insert(*id);
                }
                Ok(Object::Array(a)) => {
                    for o in a {
                        if let Object::Reference(id) = o {
                            out.insert(*id);
                        }
                    }
                }
                _ => {}
            }
        }
    };
    for o in doc.objects.values() {
        match o {
            Object::Dictionary(d) => visit(d),
            Object::Stream(s) => visit(&s.dict),
            _ => {}
        }
    }
    out
}

fn name<'a>(d: &'a lopdf::Dictionary, key: &[u8]) -> &'a [u8] {
    match d.get(key) {
        Ok(Object::Name(n)) => n,
        _ => b"",
    }
}

fn filter(d: &lopdf::Dictionary) -> String {
    match d.get(b"Filter") {
        Ok(Object::Name(n)) => String::from_utf8_lossy(n).to_string(),
        Ok(Object::Array(a)) => a
            .iter()
            .filter_map(|o| o.as_name().ok())
            .map(|n| String::from_utf8_lossy(n).to_string())
            .collect::<Vec<_>>()
            .join("+"),
        _ => "none".into(),
    }
}

fn main() {
    let mut list = false;
    let mut files = Vec::new();
    for a in std::env::args().skip(1) {
        if a == "--list" {
            list = true;
        } else {
            files.push(a);
        }
    }
    if files.is_empty() {
        eprintln!("usage: pdf_breakdown [--list] <a.pdf> [b.pdf ...]");
        std::process::exit(2);
    }
    let mut table: BTreeMap<String, Vec<(usize, u64)>> = BTreeMap::new();
    let mut totals = Vec::new();
    for (col, f) in files.iter().enumerate() {
        let bytes = std::fs::read(f).unwrap_or_else(|e| {
            eprintln!("{f}: {e}");
            std::process::exit(1);
        });
        let doc = Document::load_mem(&bytes).unwrap_or_else(|e| {
            eprintln!("{f}: {e}");
            std::process::exit(1);
        });
        let contents = refs_under(&doc, &[b"Contents"]);
        let fonts = refs_under(&doc, &[b"FontFile", b"FontFile2", b"FontFile3"]);
        let cmaps = refs_under(&doc, &[b"ToUnicode", b"CIDToGIDMap", b"CIDSet", b"CharSet"]);
        let icc: BTreeSet<ObjectId> = doc
            .objects
            .values()
            .filter_map(|o| match o {
                Object::Array(a)
                    if a.len() == 2 && a[0].as_name().ok() == Some(b"ICCBased".as_slice()) =>
                {
                    a[1].as_reference().ok()
                }
                _ => None,
            })
            .chain(refs_under(&doc, &[b"DestOutputProfile"]))
            .collect();
        let mut streams = 0u64;
        let mut biggest: Vec<(u64, String)> = Vec::new();
        for (id, o) in &doc.objects {
            let Object::Stream(s) = o else { continue };
            let len = s.content.len() as u64;
            let d = &s.dict;
            let kind = if name(d, b"Subtype") == b"Image" {
                format!("image {}", filter(d))
            } else if name(d, b"Subtype") == b"Form" {
                "form xobject".to_string()
            } else if name(d, b"Type") == b"Metadata" {
                "metadata".to_string()
            } else if name(d, b"Type") == b"ObjStm" {
                "object streams".to_string()
            } else if name(d, b"Type") == b"XRef" {
                "xref stream".to_string()
            } else if fonts.contains(id) {
                "font program".to_string()
            } else if contents.contains(id) {
                "page content".to_string()
            } else if cmaps.contains(id) || name(d, b"Type") == b"CMap" {
                "cmap, cid maps".to_string()
            } else if icc.contains(id) || (d.has(b"N") && d.has(b"Alternate")) {
                "icc profile".to_string()
            } else if d.has(b"FunctionType") {
                "function".to_string()
            } else if d.has(b"PatternType") || d.has(b"ShadingType") {
                "pattern, shading".to_string()
            } else if name(d, b"Type") == b"EmbeddedFile" {
                "embedded file".to_string()
            } else {
                "other stream".to_string()
            };
            streams += len;
            let e = table.entry(kind.clone()).or_default();
            e.resize(files.len(), (0, 0));
            e[col].0 += 1;
            e[col].1 += len;
            biggest.push((len, format!("{} {} R  {kind}  {}", id.0, id.1, filter(d))));
        }
        let e = table.entry("~ objects, xref, syntax".into()).or_default();
        e.resize(files.len(), (0, 0));
        e[col] = (
            doc.objects.len(),
            (bytes.len() as u64).saturating_sub(streams),
        );
        totals.push(bytes.len() as u64);
        if list {
            biggest.sort_by_key(|b| std::cmp::Reverse(b.0));
            println!("{f}");
            for (len, what) in biggest.iter().take(25) {
                println!("  {len:>10}  {what}");
            }
        }
    }
    print!("{:<28}", "kind");
    for (i, _) in files.iter().enumerate() {
        print!(" | {:>18}", format!("file {} (n, bytes)", i + 1));
    }
    println!();
    for (kind, cols) in &mut table {
        cols.resize(files.len(), (0, 0));
        print!("{kind:<28}");
        for (n, b) in cols.iter() {
            print!(" | {:>6} {:>11}", n, b);
        }
        println!();
    }
    print!("{:<28}", "total");
    for t in &totals {
        print!(" | {:>18}", t);
    }
    println!();
}
