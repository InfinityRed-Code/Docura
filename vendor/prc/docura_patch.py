#!/usr/bin/env python3
"""Applies Docura's changes to a fresh copy of upstream `prc` (see VENDORED.md).

Usage, from this directory, after copying upstream's `src/` here:

    python docura_patch.py

Every replacement asserts how often its pattern occurs, so the script fails
loudly when upstream changed the code it touches.
"""
import os
import re

SRC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "src")


def read(name):
    with open(os.path.join(SRC, name), encoding="utf8") as f:
        return f.read()


def write(name, text):
    with open(os.path.join(SRC, name), "w", encoding="utf8", newline="\n") as f:
        f.write(text)


def sub(name, old, new, count=1):
    s = read(name)
    assert s.count(old) == count, (name, old[:60], s.count(old))
    write(name, s.replace(old, new))


# --- 1. Public modules; no C API, no tests that need upstream's test data.
for gone in ("capi.rs", "prc_gen_test.rs"):
    p = os.path.join(SRC, gone)
    if os.path.exists(p):
        os.remove(p)
s = read("lib.rs")
head = s.split("#[cfg(fuzzing)]", 1)[0]
tail = s[s.index("/// Library/crate version."):]
write(
    "lib.rs",
    head
    + """// Docura: every module is public (upstream exposes them only when fuzzing),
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

"""
    + tail,
)

# --- 2. "Same name" / "same graphics" entities get the current value
# (5.4 Current Data Values) instead of none.
sub(
    "prc_gen.rs",
    """            _ctx.on_read_begin("String");
        }
        _ctx.current_name = name.value.clone();
        let rv = Self {
            same_name,
            name: if name_cond { Some(name) } else { None },
        };""",
    """            _ctx.on_read_begin("String");
            _ctx.current_name = name.value.clone();
        }
        // Docura: a "same name" entity gets the current name.
        let rv = Self {
            same_name,
            name: Some(if name_cond {
                name
            } else {
                String {
                    value: _ctx.current_name.clone(),
                }
            }),
        };""",
)
sub(
    "prc_gen.rs",
    """            graphics_content = GraphicsContent::from_reader(rdr, _ctx)?;
            _ctx.on_read_begin("GraphicsContent");
        }
        _ctx.se
            .eval(rdr, PRC_TYPE_ROOT_PRCBaseWithGraphics, false, 0)?;
        let rv = Self {
            base,
            same_graphics,
            graphics_content: if graphics_content_cond {
                Some(graphics_content)
            } else {
                None
            },
        };""",
    """            graphics_content = GraphicsContent::from_reader(rdr, _ctx)?;
            _ctx.on_read_begin("GraphicsContent");
            _ctx.current_graphics = Some(graphics_content.clone());
        }
        _ctx.se
            .eval(rdr, PRC_TYPE_ROOT_PRCBaseWithGraphics, false, 0)?;
        // Docura: a "same graphics" entity gets the current graphics; none
        // when the section has not set any yet.
        let rv = Self {
            base,
            same_graphics,
            graphics_content: if graphics_content_cond {
                Some(graphics_content)
            } else {
                _ctx.current_graphics.clone()
            },
        };""",
)
sub(
    "common.rs",
    """    pub current_name: std::string::String,
""",
    """    pub current_name: std::string::String,
    /// Docura: the graphics content read last in this section.
    pub current_graphics: Option<crate::prc_gen::GraphicsContent>,
""",
)
sub(
    "builtin_byte_aligned.rs",
    """        let now = std::time::Instant::now();

        $object = $typ::from_reader(&mut $reader_object, $ctx)?;""",
    """        let now = std::time::Instant::now();

        // Docura: current name and graphics do not carry over between
        // sections.
        $ctx.current_name.clear();
        $ctx.current_graphics = None;
        $object = $typ::from_reader(&mut $reader_object, $ctx)?;""",
)

# --- 3. Memory: arrays are charged to a budget before they are allocated,
# and a count read from the file is only a capped capacity hint.
s = read("limits.rs")
s += '''
// --- Docura: memory budget for untrusted input -------------------------

thread_local! {
    static BUDGET: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

/// Sets how many bytes the arrays parsed on this thread may take from now
/// on (`usize::MAX` = unlimited, the default).
pub fn set_memory_budget(bytes: usize) {
    BUDGET.with(|b| b.set(bytes));
}

/// What is left of the budget set with [`set_memory_budget`].
pub fn memory_budget_left() -> usize {
    BUDGET.with(|b| b.get())
}

/// Charges `bytes` to the budget of this thread.
pub fn charge_bytes(bytes: usize) -> std::io::Result<()> {
    BUDGET.with(|b| {
        let left = b.get();
        if left == usize::MAX {
            return Ok(());
        }
        if bytes > left {
            return Err(std::io::Error::other("memory budget for PRC data exceeded"));
        }
        b.set(left - bytes);
        Ok(())
    })
}

/// An empty vector for `n` elements announced by the file: charged to the
/// budget in full, allocated only up to a small capacity (the rest grows
/// as elements are really read).
pub fn budgeted_vec<T>(n: usize) -> std::io::Result<Vec<T>> {
    charge_bytes(n.saturating_mul(std::mem::size_of::<T>().max(1)))?;
    Ok(Vec::with_capacity(n.min(1024)))
}

/// Upper bound for one decompressed section.
pub const MAX_NUM_DECOMPRESSED_SECTION_BYTES: usize = 1 << 30;
'''
write("limits.rs", s)

s = read("prc_gen.rs")
out, pos, n = [], 0, 0
needle = "Vec::with_capacity("
while True:
    i = s.find(needle, pos)
    if i < 0:
        break
    j = i + len(needle)
    depth = 1
    while depth:
        c = s[j]
        depth += (c == "(") - (c == ")")
        j += 1
    out.append(s[pos:i])
    out.append("crate::limits::budgeted_vec(" + s[i + len(needle):j - 1] + ")?")
    pos = j
    n += 1
out.append(s[pos:])
assert n == 125, n
write("prc_gen.rs", "".join(out))

sub(
    "builtin.rs",
    "let mut data: Vec<bool> = Vec::with_capacity(num_bits as usize);",
    "let mut data: Vec<bool> = crate::limits::budgeted_vec(num_bits as usize)?;",
)
sub(
    "builtin.rs",
    """        let mut a: Vec<bool> = Vec::with_capacity(length as usize);
        a.resize(length as usize, false);
        for au in &mut a {
            let b = read_bits(r, 1)? != 0;
            *au = b;
        }""",
    """        let mut a: Vec<bool> = crate::limits::budgeted_vec(length as usize)?;
        for _ in 0..length {
            a.push(read_bits(r, 1)? != 0);
        }""",
)
sub(
    "builtin.rs",
    "let mut a: Vec<i32> = Vec::with_capacity(num_bits_used_to_store_ints.len());",
    "let mut a: Vec<i32> = crate::limits::budgeted_vec(num_bits_used_to_store_ints.len())?;",
)
sub(
    "builtin.rs",
    "let mut pi_array: Vec<i32> = Vec::with_capacity(num_elements);",
    "let mut pi_array: Vec<i32> = crate::limits::budgeted_vec(num_elements)?;",
)

# --- 4. Decompression stops at a size limit instead of inflating a bomb.
sub(
    "decompress.rs",
    """    match inflate_bytes_zlib(section_compressed) {
        Ok(decomp) => Ok(decomp),
        Err(e) => Err(io::Error::other(e)),
    }""",
    """    // Docura: inflate in pieces, charged to the memory budget and capped.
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
    Ok(out)""",
)
sub("decompress.rs", "use inflate::inflate_bytes_zlib;\n", "")

# --- 5. Speed: no per-entity statistics (a string allocation and a map
# lookup for every value read).
s = read("common.rs")
m = re.search(r"    pub fn on_read_begin\(&mut self, struct_name: &str\) \{\n.*?\n    \}\n", s, re.S)
assert m and "struct_stats.insert" in m.group(0)
s = s.replace(
    m.group(0),
    """    #[inline(always)]
    pub fn on_read_begin(&mut self, _struct_name: &str) {
        // Docura: statistics removed, see docura_patch.py.
    }
""",
)
write("common.rs", s)

# --- 6. The parser's own attempt at rebuilding compressed tessellation
# points is unfinished upstream (asserts, `unimplemented!`) and its result
# is unused: skip it. Docura decodes these meshes itself.
sub(
    "tess_3d_compressed.rs",
    """        debug_time!("Tess3dCompress::get_points");
""",
    """        debug_time!("Tess3dCompress::get_points");
        // Docura: skipped, see docura_patch.py.
        if !point_array.is_empty() || point_array.is_empty() {
            return;
        }
""",
)

print("ok")
