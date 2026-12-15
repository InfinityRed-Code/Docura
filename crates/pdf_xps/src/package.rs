//! The XPS package: a ZIP file of parts. The spooler writes it as a stream,
//! so a part can come in pieces (`Part/[0].piece`, `Part/[1].piece`, …,
//! `Part/[n].last.piece`) spread over the archive; they are joined here.
//! Part names are compared without case, as the Open Packaging
//! Conventions require.

use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read};

use crate::{Limits, XpsError};

pub struct Package {
    /// Lower-case part name without leading slash → bytes.
    parts: HashMap<String, Vec<u8>>,
}

const REL_FIXED: &str = "/fixedrepresentation";
const REL_CORE: &str = "/core-properties";

fn err(m: impl Into<String>) -> XpsError {
    XpsError::Package(m.into())
}

/// `Name/[3].piece` → (`Name`, 3, false); `Name/[7].last.piece` → (…, 7, true).
fn piece(name: &str) -> Option<(&str, u32, bool)> {
    let (base, last) = name.rsplit_once('/')?;
    let inner = last.strip_prefix('[')?;
    let (num, rest) = inner.split_once(']')?;
    let n = num.parse().ok()?;
    match rest.to_ascii_lowercase().as_str() {
        ".piece" => Some((base, n, false)),
        ".last.piece" => Some((base, n, true)),
        _ => None,
    }
}

/// Undo the percent-encoding of a part name (`%20` …).
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn key(name: &str) -> String {
    unescape(name.trim_start_matches('/')).to_lowercase()
}

/// Resolve a URI found in part `base` (relative or absolute) to a part key.
pub fn resolve(base: &str, uri: &str) -> String {
    let uri = uri.split('#').next().unwrap_or("");
    let joined = if uri.starts_with('/') {
        uri.to_string()
    } else {
        let dir = match base.rfind('/') {
            Some(i) => &base[..i + 1],
            None => "",
        };
        format!("/{}{}", dir.trim_start_matches('/'), uri)
    };
    let mut segs: Vec<&str> = Vec::new();
    for s in joined.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            _ => segs.push(s),
        }
    }
    key(&segs.join("/"))
}

impl Package {
    pub fn open(data: &[u8], limits: &Limits) -> Result<Package, XpsError> {
        let mut zip = zip::ZipArchive::new(Cursor::new(data))
            .map_err(|e| err(format!("not a ZIP file: {e}")))?;
        let mut whole: HashMap<String, Vec<u8>> = HashMap::new();
        let mut pieces: HashMap<String, BTreeMap<u32, Vec<u8>>> = HashMap::new();
        let mut total: u64 = 0;
        for i in 0..zip.len() {
            let mut f = zip
                .by_index(i)
                .map_err(|e| err(format!("ZIP entry {i}: {e}")))?;
            if f.is_dir() {
                continue;
            }
            let name = f.name().to_string();
            total += f.size();
            if total > limits.max_unpacked {
                return Err(XpsError::Limit(format!(
                    "package larger than {} bytes",
                    limits.max_unpacked
                )));
            }
            let mut buf = Vec::with_capacity(f.size().min(1 << 28) as usize);
            f.read_to_end(&mut buf)
                .map_err(|e| err(format!("{name}: {e}")))?;
            match piece(&name) {
                Some((base, n, _)) => {
                    pieces.entry(key(base)).or_default().insert(n, buf);
                }
                None => {
                    whole.insert(key(&name), buf);
                }
            }
        }
        for (k, ps) in pieces {
            let mut joined = Vec::with_capacity(ps.values().map(|v| v.len()).sum());
            for (_, p) in ps {
                joined.extend_from_slice(&p);
            }
            whole.insert(k, joined);
        }
        Ok(Package { parts: whole })
    }

    pub fn part(&self, key: &str) -> Option<&[u8]> {
        self.parts.get(key).map(|v| v.as_slice())
    }

    pub fn text(&self, key: &str) -> Result<&str, XpsError> {
        let b = self
            .part(key)
            .ok_or_else(|| err(format!("part /{key} is missing")))?;
        let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b);
        if b.starts_with(&[0xFF, 0xFE]) || b.starts_with(&[0xFE, 0xFF]) {
            return Err(err(format!("/{key}: UTF-16 parts are not supported")));
        }
        std::str::from_utf8(b).map_err(|_| err(format!("/{key} is not UTF-8")))
    }

    /// Targets of the relationships of `source` ("" for the package) whose
    /// type ends with `kind`.
    fn rels(&self, source: &str, kind: &str) -> Vec<String> {
        let rels_key = match source.rfind('/') {
            Some(i) => format!("{}_rels/{}.rels", &source[..i + 1], &source[i + 1..]),
            None if source.is_empty() => "_rels/.rels".to_string(),
            None => format!("_rels/{source}.rels"),
        };
        let Ok(text) = self.text(&rels_key) else {
            return Vec::new();
        };
        let Ok(doc) = roxmltree::Document::parse(text) else {
            return Vec::new();
        };
        doc.descendants()
            .filter(|n| n.tag_name().name() == "Relationship")
            .filter(|n| n.attribute("Type").is_some_and(|t| t.ends_with(kind)))
            .filter_map(|n| n.attribute("Target"))
            .map(|t| resolve(source, t))
            .collect()
    }

    /// Part keys of all pages, in document order.
    pub fn pages(&self) -> Result<Vec<String>, XpsError> {
        let mut seq = self.rels("", REL_FIXED);
        if seq.is_empty() {
            // Producers that leave out the relationship: the usual name.
            if self.part("fixeddocumentsequence.fdseq").is_some() {
                seq.push("fixeddocumentsequence.fdseq".into());
            } else {
                return Err(err("no fixed document sequence"));
            }
        }
        let mut pages = Vec::new();
        for s in seq {
            let text = self.text(&s)?;
            let doc = roxmltree::Document::parse(text).map_err(|e| err(format!("/{s}: {e}")))?;
            let root = doc.root_element();
            let docs: Vec<String> = match root.tag_name().name() {
                "FixedDocumentSequence" => root
                    .children()
                    .filter(|n| n.tag_name().name() == "DocumentReference")
                    .filter_map(|n| n.attribute("Source"))
                    .map(|u| resolve(&s, u))
                    .collect(),
                "FixedDocument" => vec![s.clone()],
                other => return Err(err(format!("/{s}: unexpected root element {other}"))),
            };
            for d in docs {
                let text = self.text(&d)?;
                let fdoc =
                    roxmltree::Document::parse(text).map_err(|e| err(format!("/{d}: {e}")))?;
                for pc in fdoc
                    .root_element()
                    .children()
                    .filter(|n| n.tag_name().name() == "PageContent")
                {
                    if let Some(src) = pc.attribute("Source") {
                        pages.push(resolve(&d, src));
                    }
                }
            }
        }
        Ok(pages)
    }

    /// `dc:title` of the core properties.
    pub fn title(&self) -> Option<String> {
        let core = self.rels("", REL_CORE).into_iter().next()?;
        let text = self.text(&core).ok()?;
        let doc = roxmltree::Document::parse(text).ok()?;
        let t = doc
            .descendants()
            .find(|n| n.tag_name().name() == "title")?
            .text()?
            .trim()
            .to_string();
        (!t.is_empty()).then_some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_and_names() {
        assert_eq!(
            piece("Documents/1/Pages/1.fpage/[0].piece"),
            Some(("Documents/1/Pages/1.fpage", 0, false))
        );
        assert_eq!(piece("a/[12].last.piece"), Some(("a", 12, true)));
        assert_eq!(piece("a/b.xml"), None);
        assert_eq!(
            resolve("documents/1/fixeddocument.fdoc", "Pages/1.fpage"),
            "documents/1/pages/1.fpage"
        );
        assert_eq!(
            resolve("documents/1/pages/1.fpage", "../Resources/Fonts/X.odttf"),
            "documents/1/resources/fonts/x.odttf"
        );
        assert_eq!(
            resolve(
                "documents/1/pages/1.fpage",
                "/Documents/1/Resources/Images/1.JPG"
            ),
            "documents/1/resources/images/1.jpg"
        );
        assert_eq!(key("/A%20B.xml"), "a b.xml");
    }
}
