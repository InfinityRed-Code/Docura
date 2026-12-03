//! Where the originals of fonts come from.
//!
//! A printer driver embeds the glyphs of a font, not what characters they
//! stand for. When the driver says which font it was, the converter looks
//! the font up here and takes the character codes from its `cmap`. The
//! converter itself never touches the operating system: the caller passes a
//! [`FontSource`], for example [`DirFonts`] over the font directories.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct FontFile {
    pub data: Arc<Vec<u8>>,
    /// Face in a collection (`.ttc`), otherwise 0.
    pub index: u32,
}

pub trait FontSource: Send + Sync {
    /// All faces that could be the font called `name` (a family name, a
    /// full name or a PostScript name): every style of the family.
    fn find(&self, name: &str) -> Vec<FontFile>;
}

pub(crate) fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

struct Face {
    path: PathBuf,
    index: u32,
}

/// Fonts in directories (searched recursively). The directories are read
/// once, at the first lookup; only the name tables are read then.
pub struct DirFonts {
    dirs: Vec<PathBuf>,
    index: Mutex<Option<HashMap<String, Vec<Arc<Face>>>>>,
}

impl DirFonts {
    pub fn new(dirs: Vec<PathBuf>) -> DirFonts {
        DirFonts { dirs, index: Mutex::new(None) }
    }

    /// The usual font directories of this platform.
    pub fn system() -> DirFonts {
        let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
        let mut v = Vec::new();
        if cfg!(windows) {
            v.push(env("WINDIR").unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts"));
            if let Some(l) = env("LOCALAPPDATA") {
                v.push(l.join("Microsoft").join("Windows").join("Fonts"));
                // Fonts Office downloads on demand (Aptos, its default font,
                // is one of them); they are not installed for other programs.
                v.push(l.join("Microsoft").join("FontCache"));
            }
        } else if cfg!(target_os = "macos") {
            v.push(PathBuf::from("/System/Library/Fonts"));
            v.push(PathBuf::from("/Library/Fonts"));
            if let Some(h) = env("HOME") {
                v.push(h.join("Library/Fonts"));
            }
        } else {
            v.push(PathBuf::from("/usr/share/fonts"));
            v.push(PathBuf::from("/usr/local/share/fonts"));
            if let Some(h) = env("HOME") {
                v.push(h.join(".fonts"));
                v.push(h.join(".local/share/fonts"));
            }
        }
        DirFonts::new(v)
    }

    fn build(&self) -> HashMap<String, Vec<Arc<Face>>> {
        let mut map: HashMap<String, Vec<Arc<Face>>> = HashMap::new();
        let mut files = Vec::new();
        for d in &self.dirs {
            walk(d, 0, &mut files);
        }
        for path in files {
            for (index, names) in face_names(&path).into_iter().enumerate() {
                let face = Arc::new(Face { path: path.clone(), index: index as u32 });
                let mut seen = Vec::new();
                for n in names {
                    let n = norm(&n);
                    if !n.is_empty() && !seen.contains(&n) {
                        map.entry(n.clone()).or_default().push(face.clone());
                        seen.push(n);
                    }
                }
            }
        }
        map
    }
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => {
                if depth < 4 {
                    walk(&p, depth + 1, out);
                }
            }
            Ok(_) => {
                let ext = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
                if matches!(ext.as_deref(), Some("ttf" | "ttc" | "otf" | "otc")) {
                    out.push(p);
                }
            }
            Err(_) => {}
        }
    }
}

/// Family and full names of each face of a font file, read without loading
/// the file.
fn face_names(path: &Path) -> Vec<Vec<String>> {
    let Ok(mut f) = std::fs::File::open(path) else { return Vec::new() };
    let mut read_at = |off: u64, len: usize| -> Option<Vec<u8>> {
        if len > 4 << 20 {
            return None;
        }
        f.seek(SeekFrom::Start(off)).ok()?;
        let mut b = vec![0; len];
        f.read_exact(&mut b).ok()?;
        Some(b)
    };
    let be32 = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let be16 = |b: &[u8]| u16::from_be_bytes([b[0], b[1]]) as usize;
    let Some(head) = read_at(0, 12) else { return Vec::new() };
    let offsets: Vec<u64> = if &head[..4] == b"ttcf" {
        let n = (be32(&head[8..]) as usize).min(256);
        match read_at(12, n * 4) {
            Some(b) => b.chunks(4).map(|c| be32(c) as u64).collect(),
            None => return Vec::new(),
        }
    } else {
        vec![0]
    };
    let mut out = Vec::new();
    for off in offsets {
        let mut names = Vec::new();
        let table = (|| {
            let h = read_at(off, 12)?;
            let n = be16(&h[4..]).min(512);
            let dir = read_at(off + 12, n * 16)?;
            let e = dir.chunks(16).find(|e| &e[..4] == b"name")?;
            read_at(be32(&e[8..]) as u64, be32(&e[12..]) as usize)
        })();
        if let Some(t) = table.filter(|t| t.len() >= 6) {
            let count = be16(&t[2..]);
            let strings = be16(&t[4..]);
            for k in 0..count {
                let Some(r) = t.get(6 + 12 * k..18 + 12 * k) else { break };
                let (platform, name_id, len, at) = (be16(r), be16(&r[6..]), be16(&r[8..]), be16(&r[10..]));
                // Family, full name, PostScript name, typographic family.
                if !matches!(name_id, 1 | 4 | 6 | 16) {
                    continue;
                }
                let Some(raw) = t.get(strings + at..strings + at + len) else { continue };
                let s = match platform {
                    0 | 3 => String::from_utf16_lossy(&raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()),
                    _ => raw.iter().map(|b| *b as char).collect(),
                };
                names.push(s);
            }
        }
        out.push(names);
    }
    out
}

/// Style words a full name carries after the family name.
const STYLES: &[&str] = &["regular", "bold", "italic", "oblique", "light", "semibold", "demibold", "medium", "black", "thin", "condensed", "narrow", "extrabold", "extralight", "semilight", "heavy", "book", "standard", "fett", "kursiv"];

impl FontSource for DirFonts {
    fn find(&self, name: &str) -> Vec<FontFile> {
        let mut guard = self.index.lock().unwrap_or_else(|e| e.into_inner());
        let index = guard.get_or_insert_with(|| self.build());
        let mut faces: Vec<Arc<Face>> = Vec::new();
        let mut add = |key: &str| {
            for f in index.get(key).into_iter().flatten() {
                if !faces.iter().any(|g| Arc::ptr_eq(f, g)) {
                    faces.push(f.clone());
                }
            }
        };
        let mut key = norm(name);
        add(&key);
        // "Arial Bold Italic" → the family "Arial".
        loop {
            let Some(rest) = STYLES.iter().find_map(|s| key.strip_suffix(s)) else { break };
            if rest.is_empty() {
                break;
            }
            key = rest.to_string();
            add(&key);
        }
        drop(guard);
        let mut files: HashMap<PathBuf, Arc<Vec<u8>>> = HashMap::new();
        let mut out = Vec::new();
        for f in faces.iter().take(64) {
            let data = match files.get(&f.path) {
                Some(d) => d.clone(),
                None => {
                    let Ok(b) = std::fs::read(&f.path) else { continue };
                    let d = Arc::new(b);
                    files.insert(f.path.clone(), d.clone());
                    d
                }
            };
            out.push(FontFile { data, index: f.index });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_compared_without_spaces_and_case() {
        assert_eq!(norm("Times New Roman"), "timesnewroman");
        assert_eq!(norm("Arial-BoldMT"), "arialboldmt");
    }

    #[test]
    fn a_missing_directory_is_an_empty_source() {
        let d = DirFonts::new(vec![PathBuf::from("/does/not/exist/anywhere")]);
        assert!(d.find("Arial").is_empty());
    }
}
