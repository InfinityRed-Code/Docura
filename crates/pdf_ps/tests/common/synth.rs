//! Generated parts of the synthetic corpus: image data in every encoding
//! the converter reads, and a small TrueType font of geometric shapes.

use std::fmt::Write as _;
use std::io::Write as _;

pub fn hex(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len() * 2 + data.len() / 32);
    for (n, b) in data.iter().enumerate() {
        if n > 0 && n % 36 == 0 {
            s.push('\n');
        }
        let _ = write!(s, "{b:02X}");
    }
    s
}

pub fn a85(data: &[u8]) -> String {
    let mut s = String::new();
    let mut col = 0;
    let mut push = |s: &mut String, c: char| {
        s.push(c);
        col += 1;
        if col == 72 {
            s.push('\n');
            col = 0;
        }
    };
    for chunk in data.chunks(4) {
        let mut w = [0u8; 4];
        w[..chunk.len()].copy_from_slice(chunk);
        let mut v = u32::from_be_bytes(w);
        if v == 0 && chunk.len() == 4 {
            push(&mut s, 'z');
            continue;
        }
        let mut d = [0u8; 5];
        for k in (0..5).rev() {
            d[k] = (v % 85) as u8;
            v /= 85;
        }
        for c in &d[..chunk.len() + 1] {
            push(&mut s, (c + b'!') as char);
        }
    }
    s.push_str("~>");
    s
}

fn gradient_rgb(w: usize, h: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            v.push((x * 255 / (w - 1)) as u8);
            v.push((y * 255 / (h - 1)) as u8);
            v.push(if (x / 2 + y / 2) % 2 == 0 { 200 } else { 40 });
        }
    }
    v
}

fn png_predicted(rgb: &[u8], w: usize) -> Vec<u8> {
    // Filter types Sub, Up, Average, Paeth and None in turn.
    let bpp = 3;
    let stride = w * bpp;
    let mut out = Vec::new();
    let mut prev = vec![0u8; stride];
    for (row_n, row) in rgb.chunks(stride).enumerate() {
        let t = (row_n % 5) as u8;
        out.push(t);
        for k in 0..stride {
            let a = if k >= bpp { row[k - bpp] } else { 0 } as i32;
            let b = prev[k] as i32;
            let c = if k >= bpp { prev[k - bpp] } else { 0 } as i32;
            let pred = match t {
                0 => 0,
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                _ => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
            };
            out.push((row[k] as i32 - pred) as u8);
        }
        prev.copy_from_slice(row);
    }
    out
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn jpeg(rgb: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90);
    image::ImageEncoder::write_image(enc, rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8).unwrap();
    out
}

/// A page of images: every data source, colour space, sample depth and
/// filter of the first version.
pub fn images_job() -> Vec<u8> {
    let mut s = String::from("%!PS-Adobe-3.0\n%%Title: images\n<< /PageSize [595 842] >> setpagedevice\n");
    let mut slot = 0;
    // Place the unit square of the next image in a grid of 4 columns.
    let mut place = |s: &mut String| {
        let (col, row) = (slot % 4, slot / 4);
        slot += 1;
        let _ = writeln!(s, "gsave {} {} translate 110 110 scale", 40 + col * 135, 700 - row * 135);
    };
    let gray16: Vec<u8> = (0..256).map(|k| ((k % 16) * 17) as u8 ^ ((k / 16) * 9) as u8).collect();
    let rgb8 = gradient_rgb(8, 8);
    let rgb16 = gradient_rgb(16, 16);

    // 8-bit gray, hexadecimal data in the program file.
    place(&mut s);
    let _ = writeln!(s, "/DeviceGray setcolorspace\n<< /ImageType 1 /Width 16 /Height 16 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [16 0 0 -16 0 16] /DataSource currentfile /ASCIIHexDecode filter >> image\n{}>\ngrestore", hex(&gray16));
    // RGB from a procedure.
    place(&mut s);
    let _ = writeln!(s, "/DeviceRGB setcolorspace\n<< /ImageType 1 /Width 8 /Height 8 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [8 0 0 -8 0 8] /DataSource {{<{}>}} >> image\ngrestore", hex(&rgb8));
    // 1 bit, inverted by Decode, from a string.
    let checker: Vec<u8> = (0..16).flat_map(|y| if y % 4 < 2 { [0xCC, 0xCC] } else { [0x33, 0x33] }).collect();
    place(&mut s);
    let _ = writeln!(s, "/DeviceGray setcolorspace\n<< /ImageType 1 /Width 16 /Height 16 /BitsPerComponent 1 /Decode [1 0] /ImageMatrix [16 0 0 -16 0 16] /DataSource <{}> >> image\ngrestore", hex(&checker));
    // Indexed, 2 bits.
    let idx: Vec<u8> = (0..8).flat_map(|y| if y % 2 == 0 { [0x1B, 0x1B] } else { [0xE4, 0xE4] }).collect();
    place(&mut s);
    let _ = writeln!(s, "[/Indexed /DeviceRGB 3 <000000 E02020 20C020 2020E0>] setcolorspace\n<< /ImageType 1 /Width 8 /Height 8 /BitsPerComponent 2 /Decode [0 3] /ImageMatrix [8 0 0 -8 0 8] /DataSource <{}> >> image\ngrestore", hex(&idx));
    // CMYK.
    let cmyk: Vec<u8> = (0..16).flat_map(|k| [(k * 16) as u8, 255 - (k * 16) as u8, if k % 2 == 0 { 0 } else { 180 }, 20]).collect();
    place(&mut s);
    let _ = writeln!(s, "/DeviceCMYK setcolorspace\n<< /ImageType 1 /Width 4 /Height 4 /BitsPerComponent 8 /Decode [0 1 0 1 0 1 0 1] /ImageMatrix [4 0 0 -4 0 4] /DataSource <{}> >> image\ngrestore", hex(&cmyk));
    // Stencil masks, both polarities, painted in the current colour.
    let stencil: Vec<u8> = (0..16).flat_map(|y: u32| { let v = (0xFFFFu32 >> y) as u16; v.to_be_bytes() }).collect();
    place(&mut s);
    let _ = writeln!(s, "0.8 0.1 0.1 setrgbcolor 16 16 true [16 0 0 -16 0 16] {{<{}>}} imagemask\ngrestore", hex(&stencil));
    place(&mut s);
    let _ = writeln!(s, "0.1 0.1 0.8 setrgbcolor\n<< /ImageType 1 /Width 16 /Height 16 /BitsPerComponent 1 /Decode [0 1] /ImageMatrix [16 0 0 -16 0 16] /DataSource <{}> >> imagemask\ngrestore", hex(&stencil));
    // Image with an explicit mask over a coloured background.
    place(&mut s);
    let _ = writeln!(s, "0.9 0.9 0.3 setrgbcolor 0 0 1 1 rectfill /DeviceRGB setcolorspace\n<< /ImageType 3 /InterleaveType 3\n /DataDict << /ImageType 1 /Width 8 /Height 8 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [8 0 0 -8 0 8] /DataSource <{}> >>\n /MaskDict << /ImageType 1 /Width 16 /Height 16 /BitsPerComponent 1 /Decode [0 1] /ImageMatrix [16 0 0 -16 0 16] /DataSource <{}> >>\n>> image\ngrestore", hex(&rgb8), hex(&stencil));
    // Colour key mask.
    place(&mut s);
    let _ = writeln!(s, "0.3 0.8 0.9 setrgbcolor 0 0 1 1 rectfill /DeviceGray setcolorspace\n<< /ImageType 4 /MaskColor [0 60] /Width 16 /Height 16 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [16 0 0 -16 0 16] /DataSource <{}> >> image\ngrestore", hex(&gray16));
    // LZW behind ASCII85.
    let lzw = weezl::encode::Encoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8).encode(&rgb16).unwrap();
    place(&mut s);
    let _ = writeln!(s, "/DeviceRGB setcolorspace\n<< /ImageType 1 /Width 16 /Height 16 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [16 0 0 -16 0 16] /DataSource currentfile /ASCII85Decode filter /LZWDecode filter >> image\n{}\ngrestore", a85(&lzw));
    // Flate with a PNG predictor.
    let flate = zlib(&png_predicted(&rgb16, 16));
    place(&mut s);
    let _ = writeln!(s, "/DeviceRGB setcolorspace\n<< /ImageType 1 /Width 16 /Height 16 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [16 0 0 -16 0 16] /DataSource currentfile /ASCII85Decode filter << /Predictor 15 /Columns 16 /Colors 3 /BitsPerComponent 8 >> /FlateDecode filter >> image\n{}\ngrestore", a85(&flate));
    // JPEG.
    let big = gradient_rgb(64, 64);
    let jpg = jpeg(&big, 64, 64);
    place(&mut s);
    let _ = writeln!(s, "/DeviceRGB setcolorspace\n<< /ImageType 1 /Width 64 /Height 64 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [64 0 0 -64 0 64] /DataSource currentfile /ASCII85Decode filter /DCTDecode filter >> image\n{}\ngrestore", a85(&jpg));
    // The image operators of Level 1.
    place(&mut s);
    let _ = writeln!(s, "16 16 8 [16 0 0 -16 0 16] {{<{}>}} image\ngrestore", hex(&gray16));
    place(&mut s);
    let _ = writeln!(s, "8 8 8 [8 0 0 -8 0 8] {{<{}>}} false 3 colorimage\ngrestore", hex(&rgb8));
    // 16 bits per component; turned and with the rows bottom up.
    let deep: Vec<u8> = (0..64u32).flat_map(|k| ((k * 1040) as u16).to_be_bytes()).collect();
    place(&mut s);
    let _ = writeln!(s, "/DeviceGray setcolorspace\n<< /ImageType 1 /Width 8 /Height 8 /BitsPerComponent 16 /Decode [0 1] /ImageMatrix [8 0 0 8 0 0] /DataSource <{}> >> image\ngrestore", hex(&deep));
    place(&mut s);
    let _ = writeln!(s, "0.5 0.5 translate 30 rotate 0.6 0.6 scale -0.5 -0.5 translate /DeviceRGB setcolorspace\n<< /ImageType 1 /Width 8 /Height 8 /BitsPerComponent 8 /Decode [1 0 1 0 1 0] /ImageMatrix [8 0 0 -8 0 8] /DataSource <{}> >> image\ngrestore", hex(&rgb8));
    // The same image twice: one object in the PDF.
    for _ in 0..2 {
        place(&mut s);
        let _ = writeln!(s, "/DeviceRGB setcolorspace\n<< /ImageType 1 /Width 16 /Height 16 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [16 0 0 -16 0 16] /DataSource <{}> >> image\ngrestore", hex(&rgb16));
    }
    s.push_str("showpage\n%%EOF\n");
    s.into_bytes()
}

// ------------------------------------------------------------------ font

struct Glyph {
    advance: u16,
    /// One closed contour of straight lines.
    points: Vec<(i16, i16)>,
}

fn glyphs() -> Vec<Glyph> {
    vec![
        Glyph { advance: 500, points: vec![(50, 0), (450, 0), (450, 700), (50, 700)] },
        // A: triangle, B: square, C: diamond, D: an L shape; then the space.
        Glyph { advance: 700, points: vec![(50, 0), (650, 0), (350, 700)] },
        Glyph { advance: 700, points: vec![(80, 0), (620, 0), (620, 600), (80, 600)] },
        Glyph { advance: 700, points: vec![(350, 0), (650, 350), (350, 700), (50, 350)] },
        Glyph { advance: 600, points: vec![(60, 0), (540, 0), (540, 200), (260, 200), (260, 700), (60, 700)] },
        Glyph { advance: 300, points: vec![] },
        // Only layout makes these (no cmap entry): the ligature of A and B,
        // a wide house shape, and an alternate C, a small diamond.
        Glyph { advance: 1100, points: vec![(50, 0), (1050, 0), (1050, 500), (550, 750), (50, 500)] },
        Glyph { advance: 500, points: vec![(250, 0), (450, 250), (250, 500), (50, 250)] },
    ]
}

/// Characters of the glyphs, by glyph index (0: none).
pub const FONT_CHARS: [char; 8] = ['\0', 'A', 'B', 'C', 'D', ' ', '\0', '\0'];

/// A `GSUB` table: the ligature A B → glyph 6 and the single substitution
/// C → glyph 7, as `liga` and a stylistic set would have them.
fn gsub() -> Vec<u8> {
    fn words(v: &[u16]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_be_bytes()).collect()
    }
    // Ligature subtable: format 1, coverage at 8, one set at 14;
    // coverage [A]; the set has one ligature at 4: glyph 6 = A B.
    let mut liga = words(&[1, 8, 1, 14]);
    liga.extend(words(&[1, 1, 1])); // coverage at 8
    liga.extend(words(&[1, 4])); // set at 14
    liga.extend(words(&[6, 2, 2])); // ligature
    // Single subtable, format 2: coverage at 8 ([C]), C → 7.
    let mut single = words(&[2, 8, 1, 7]);
    single.extend(words(&[1, 1, 3]));
    // Lookup: type, flags, one subtable at 8 (after a padding word).
    let lookup = |kind: u16, sub: Vec<u8>| -> Vec<u8> {
        let mut l = words(&[kind, 0, 1, 8, 0]);
        l.truncate(8);
        l.extend(sub);
        l
    };
    let (l1, l2) = (lookup(4, liga), lookup(1, single));
    let mut list = words(&[2, 6, 6 + l1.len() as u16]);
    list.extend(l1);
    list.extend(l2);
    // Header (version 1.0), empty script and feature lists, the lookup list.
    let mut t = words(&[1, 0, 10, 12, 14, 0, 0]);
    t.extend(list);
    t
}

fn glyph_data(g: &Glyph) -> Vec<u8> {
    if g.points.is_empty() {
        return Vec::new();
    }
    let xs = g.points.iter().map(|p| p.0);
    let ys = g.points.iter().map(|p| p.1);
    let mut d = Vec::new();
    d.extend_from_slice(&1i16.to_be_bytes());
    for v in [xs.clone().min().unwrap(), ys.clone().min().unwrap(), xs.clone().max().unwrap(), ys.clone().max().unwrap()] {
        d.extend_from_slice(&v.to_be_bytes());
    }
    d.extend_from_slice(&(g.points.len() as u16 - 1).to_be_bytes());
    d.extend_from_slice(&0u16.to_be_bytes());
    d.extend(std::iter::repeat_n(1u8, g.points.len()));
    let mut prev = 0i16;
    for x in xs {
        d.extend_from_slice(&(x - prev).to_be_bytes());
        prev = x;
    }
    prev = 0;
    for y in ys {
        d.extend_from_slice(&(y - prev).to_be_bytes());
        prev = y;
    }
    if d.len() % 2 == 1 {
        d.push(0);
    }
    d
}

fn sfnt(tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut sorted: Vec<&(&[u8; 4], Vec<u8>)> = tables.iter().collect();
    sorted.sort_by_key(|t| *t.0);
    let n = sorted.len() as u16;
    let pow = 15 - n.leading_zeros() as u16;
    let mut out = vec![0, 1, 0, 0];
    out.extend_from_slice(&n.to_be_bytes());
    out.extend_from_slice(&((1u16 << pow) * 16).to_be_bytes());
    out.extend_from_slice(&pow.to_be_bytes());
    out.extend_from_slice(&(n * 16 - (1u16 << pow) * 16).to_be_bytes());
    let mut at = 12 + 16 * sorted.len();
    for (tag, data) in &sorted {
        out.extend_from_slice(*tag);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(at as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        at += data.len().div_ceil(4) * 4;
    }
    for (_, data) in &sorted {
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    out
}

pub struct TestFont {
    /// The complete font file, with `cmap`: what is "installed".
    pub file: Vec<u8>,
    /// What a driver sends: no `glyf`, `loca`, `cmap`.
    pub stripped: Vec<u8>,
    pub glyphs: Vec<Vec<u8>>,
}

pub fn test_font() -> TestFont {
    let gl = glyphs();
    let n = gl.len() as u16;
    let mut head = Vec::new();
    head.extend_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0]);
    head.extend_from_slice(&[0; 4]);
    head.extend_from_slice(&[0x5F, 0x0F, 0x3C, 0xF5]);
    head.extend_from_slice(&0u16.to_be_bytes());
    head.extend_from_slice(&1000u16.to_be_bytes());
    head.extend_from_slice(&[0; 16]);
    for v in [0i16, -200, 1000, 800] {
        head.extend_from_slice(&v.to_be_bytes());
    }
    head.extend_from_slice(&0u16.to_be_bytes());
    head.extend_from_slice(&8u16.to_be_bytes());
    head.extend_from_slice(&2i16.to_be_bytes());
    head.extend_from_slice(&1i16.to_be_bytes());
    head.extend_from_slice(&0i16.to_be_bytes());
    let mut hhea = vec![0, 1, 0, 0];
    for v in [800i16, -200, 0] {
        hhea.extend_from_slice(&v.to_be_bytes());
    }
    hhea.extend_from_slice(&700u16.to_be_bytes());
    hhea.extend_from_slice(&[0; 22]);
    hhea.extend_from_slice(&n.to_be_bytes());
    let mut maxp = vec![0, 1, 0, 0];
    maxp.extend_from_slice(&n.to_be_bytes());
    for v in [8u16, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0] {
        maxp.extend_from_slice(&v.to_be_bytes());
    }
    let mut hmtx = Vec::new();
    for g in &gl {
        hmtx.extend_from_slice(&g.advance.to_be_bytes());
        hmtx.extend_from_slice(&g.points.iter().map(|p| p.0).min().unwrap_or(0).to_be_bytes());
    }
    let data: Vec<Vec<u8>> = gl.iter().map(glyph_data).collect();
    let (mut glyf, mut loca) = (Vec::new(), Vec::new());
    for d in &data {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        glyf.extend_from_slice(d);
        while glyf.len() % 4 != 0 {
            glyf.push(0);
        }
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
    // cmap, format 4: one segment per character, sorted by code.
    let mut chars: Vec<(u16, u16)> = FONT_CHARS.iter().enumerate().filter(|(_, c)| **c != '\0').map(|(g, c)| (*c as u16, g as u16)).collect();
    chars.sort();
    let seg = chars.len() as u16 + 1;
    let mut sub = Vec::new();
    for v in [4u16, 16 + seg * 8, 0, seg * 2, 0, 0, 0] {
        sub.extend_from_slice(&v.to_be_bytes());
    }
    for (c, _) in &chars {
        sub.extend_from_slice(&c.to_be_bytes());
    }
    sub.extend_from_slice(&0xFFFFu16.to_be_bytes());
    sub.extend_from_slice(&0u16.to_be_bytes());
    for (c, _) in &chars {
        sub.extend_from_slice(&c.to_be_bytes());
    }
    sub.extend_from_slice(&0xFFFFu16.to_be_bytes());
    for (c, g) in &chars {
        sub.extend_from_slice(&g.wrapping_sub(*c).to_be_bytes());
    }
    sub.extend_from_slice(&1u16.to_be_bytes());
    sub.extend(std::iter::repeat_n(0u8, seg as usize * 2));
    let mut cmap = Vec::new();
    for v in [0u16, 1, 3, 1] {
        cmap.extend_from_slice(&v.to_be_bytes());
    }
    cmap.extend_from_slice(&12u32.to_be_bytes());
    cmap.extend_from_slice(&sub);
    let file = sfnt(&[(b"head", head.clone()), (b"hhea", hhea.clone()), (b"maxp", maxp.clone()), (b"hmtx", hmtx.clone()), (b"glyf", glyf), (b"loca", loca), (b"cmap", cmap), (b"GSUB", gsub())]);
    let stripped = sfnt(&[(b"head", head), (b"hhea", hhea), (b"maxp", maxp), (b"hmtx", hmtx), (b"gdir", Vec::new())]);
    TestFont { file, stripped, glyphs: data }
}

fn sfnts(data: &[u8]) -> String {
    // Strings of at most 65534 bytes plus the padding byte of the Type 42
    // specification.
    let mut s = String::from("[");
    for part in data.chunks(60_000) {
        let _ = write!(s, "<{}00>\n", hex(part));
    }
    s.push(']');
    s
}

/// A page of text in TrueType fonts: a Type 42 font with its own `cmap`,
/// and a CID-keyed font the way the Microsoft driver sends them (glyphs
/// through GlyphDirectory, no `cmap`, the name of the font in a comment).
pub fn fonts_job(font: &TestFont) -> Vec<u8> {
    let mut s = String::from("%!PS-Adobe-3.0\n%%Title: truetype\n<< /PageSize [595 842] >> setpagedevice\n");
    let _ = writeln!(s, "/Shapes42 << /FontType 42 /FontMatrix [1 0 0 1 0 0] /FontBBox [0 -200 1000 800] /PaintType 0 /Encoding StandardEncoding\n /CharStrings << /.notdef 0 /A 1 /B 2 /C 3 /D 4 /space 5 >>\n /sfnts {} >> definefont pop", sfnts(&font.file));
    s.push_str("0 setgray /Shapes42 findfont 40 scalefont setfont\n50 760 moveto (ABCD AB) show\n50 700 moveto 3 0 (DCBA) ashow\n");
    s.push_str("gsave 400 720 translate 25 rotate 0 0 moveto 0.7 0 0 setrgbcolor (ABC) show grestore\n");
    // The CID font of the driver.
    s.push_str("%Creating CID Keyed Font: F0 => Docura Test Shapes\n/CIDInit /ProcSet findresource begin\n10 dict begin\n/CIDFontType 2 def\n/CIDFontName /F0_CIDFont def\n");
    s.push_str("/CIDSystemInfo 3 dict dup begin /Registry (Docura) def /Ordering (Test) def /Supplement 1 def end def\n");
    s.push_str("/FontBBox [0 -200 1000 800] def\n/FontMatrix [1 0 0 1 0 0] def\n/FontType 42 def\n/Encoding StandardEncoding def\n/CharStrings 1 dict dup begin /.notdef 0 def end readonly def\n/CIDCount 6 def\n/GDBytes 2 def\n/CIDMap 0 def\n");
    // Only some glyphs now, the rest later, as the driver does.
    s.push_str("/GlyphDirectory 8 dict dup begin\n");
    for g in [0usize, 1, 2, 5] {
        let _ = writeln!(s, "{} <{}> def", g, hex(&font.glyphs[g]));
    }
    s.push_str("end def\n");
    let _ = writeln!(s, "/sfnts {} def", sfnts(&font.stripped));
    s.push_str("CIDFontName currentdict end /CIDFont defineresource pop\n10 dict begin\nbegincmap\n/CMapType 1 def\n/CMapName /F0_CMap def\n");
    s.push_str("/CIDSystemInfo 3 dict dup begin /Registry (Docura) def /Ordering (Test) def /Supplement 1 def end def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n0 usefont\n1 begincidrange\n<0000> <FFFF> 0\nendcidrange\nendcmap\nCMapName currentdict end /CMap defineresource pop\n/F0 /F0_CMap [/F0_CIDFont] composefont pop\nend\n");
    s.push_str("0 0 0.6 setrgbcolor /F0 findfont 40 scalefont setfont\n50 560 moveto <0001000200050001> show\n");
    // More glyphs for the same font, then text with them.
    s.push_str("/F0_CIDFont /CIDFont findresource /GlyphDirectory get begin\n");
    for g in [3usize, 4] {
        let _ = writeln!(s, "{} <{}> def", g, hex(&font.glyphs[g]));
    }
    s.push_str("end\n50 500 moveto <00030004000500010002> show\n");
    // Each glyph through cshow with the descendant font, as the driver's
    // glyph procedure does; positions from the program.
    s.push_str("50 440 moveto { pop pop 1 string dup 0 4 -1 roll put show 10 0 rmoveto } <0001000200030004> cshow\n");
    // Simulated bold: outline and fill of the same glyphs.
    s.push_str("0 setgray 50 380 moveto <000100020003> true charpath gsave 6 setlinewidth 1 setlinejoin stroke grestore fill\n");
    // Outline only.
    s.push_str("50 300 moveto <00040003> true charpath 2 setlinewidth stroke\n");
    // Mirrored coordinate system, as the driver sets it up for a page.
    s.push_str("gsave [1 0 0 -1 0 842] concat 300 600 moveto 1 -1 scale <000100020003> show grestore\n");
    s.push_str("showpage\n%%EOF\n");
    s.into_bytes()
}

/// Text with glyphs only layout produces, in a CID-keyed font the way the
/// driver sends it: the ligature of A and B, a space, the alternate C, A.
/// The installed original has them in its `GSUB` table only.
pub fn ligatures_job(font: &TestFont) -> Vec<u8> {
    let mut s = String::from("%!PS-Adobe-3.0\n%%Title: ligatures\n<< /PageSize [595 842] >> setpagedevice\n");
    s.push_str("%Creating CID Keyed Font: F0 => Docura Test Shapes\n/CIDInit /ProcSet findresource begin\n10 dict begin\n/CIDFontType 2 def\n/CIDFontName /F0_CIDFont def\n");
    s.push_str("/CIDSystemInfo 3 dict dup begin /Registry (Docura) def /Ordering (Test) def /Supplement 1 def end def\n");
    s.push_str("/FontBBox [0 -200 1100 800] def\n/FontMatrix [1 0 0 1 0 0] def\n/FontType 42 def\n/Encoding StandardEncoding def\n/CharStrings 1 dict dup begin /.notdef 0 def end readonly def\n/CIDCount 8 def\n/GDBytes 2 def\n/CIDMap 0 def\n");
    s.push_str("/GlyphDirectory 8 dict dup begin\n");
    for g in [0usize, 1, 5, 6, 7] {
        let _ = writeln!(s, "{} <{}> def", g, hex(&font.glyphs[g]));
    }
    s.push_str("end def\n");
    let _ = writeln!(s, "/sfnts {} def", sfnts(&font.stripped));
    s.push_str("CIDFontName currentdict end /CIDFont defineresource pop\n10 dict begin\nbegincmap\n/CMapType 1 def\n/CMapName /F0_CMap def\n");
    s.push_str("/CIDSystemInfo 3 dict dup begin /Registry (Docura) def /Ordering (Test) def /Supplement 1 def end def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n0 usefont\n1 begincidrange\n<0000> <FFFF> 0\nendcidrange\nendcmap\nCMapName currentdict end /CMap defineresource pop\n/F0 /F0_CMap [/F0_CIDFont] composefont pop\nend\n");
    s.push_str("0 setgray /F0 findfont 40 scalefont setfont\n50 700 moveto <0006000500070001> show\n");
    s.push_str("showpage\n%%EOF\n");
    s.into_bytes()
}
