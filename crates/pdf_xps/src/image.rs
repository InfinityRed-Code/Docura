//! Images of the package: JPEG goes into the PDF unchanged, PNG is decoded
//! (colour and alpha separately). TIFF and JPEG XR are not read.

pub enum Pixels {
    /// JPEG data as it is; `adobe_cmyk`: CMYK written by Adobe software,
    /// stored inverted.
    Jpeg {
        data: Vec<u8>,
        components: u8,
        adobe_cmyk: bool,
    },
    /// 8 bits per component, `components` 1 (gray) or 3 (RGB), alpha
    /// separately.
    Raw {
        data: Vec<u8>,
        components: u8,
        alpha: Option<Vec<u8>>,
    },
}

pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Resolution in dots per inch (96 when the file does not say).
    pub dpi: (f64, f64),
    pub pixels: Pixels,
}

impl Image {
    /// Size in XPS units (1/96 inch), what `ViewboxUnits="Absolute"` means.
    pub fn size_units(&self) -> (f64, f64) {
        (
            self.width as f64 * 96.0 / self.dpi.0,
            self.height as f64 * 96.0 / self.dpi.1,
        )
    }
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))
}

fn jpeg(data: &[u8]) -> Option<Image> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    let mut dpi = (96.0, 96.0);
    let mut adobe = false;
    while at + 4 <= data.len() {
        if data[at] != 0xFF {
            at += 1;
            continue;
        }
        let m = data[at + 1];
        if m == 0xFF {
            at += 1;
            continue;
        }
        if (0xD0..=0xD9).contains(&m) || m == 0x01 {
            at += 2;
            continue;
        }
        let len = be16(data, at + 2)? as usize;
        let seg = data.get(at + 4..at + 2 + len)?;
        match m {
            0xE0 if seg.starts_with(b"JFIF\0") && seg.len() >= 12 => {
                let unit = seg[7];
                let (x, y) = (be16(seg, 8)? as f64, be16(seg, 10)? as f64);
                if x > 0.0 && y > 0.0 {
                    match unit {
                        1 => dpi = (x, y),
                        2 => dpi = (x * 2.54, y * 2.54),
                        _ => {}
                    }
                }
            }
            0xEE if seg.starts_with(b"Adobe") => adobe = true,
            0xC0..=0xCF if m != 0xC4 && m != 0xC8 && m != 0xCC => {
                let height = be16(seg, 1)? as u32;
                let width = be16(seg, 3)? as u32;
                let components = *seg.get(5)?;
                if width == 0 || height == 0 || !matches!(components, 1 | 3 | 4) {
                    return None;
                }
                return Some(Image {
                    width,
                    height,
                    dpi,
                    pixels: Pixels::Jpeg {
                        data: data.to_vec(),
                        components,
                        adobe_cmyk: adobe && components == 4,
                    },
                });
            }
            _ => {}
        }
        at += 2 + len;
    }
    None
}

fn png(data: &[u8]) -> Option<Image> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(data));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    let (w, h) = (info.width, info.height);
    let dpi = match r.info().pixel_dims {
        Some(png::PixelDimensions {
            xppu,
            yppu,
            unit: png::Unit::Meter,
        }) if xppu > 0 && yppu > 0 => (xppu as f64 * 0.0254, yppu as f64 * 0.0254),
        _ => (96.0, 96.0),
    };
    let n = (w * h) as usize;
    let split = |c: usize| -> (Vec<u8>, Vec<u8>) {
        let mut col = Vec::with_capacity(n * (c - 1));
        let mut a = Vec::with_capacity(n);
        for px in buf.chunks_exact(c) {
            col.extend_from_slice(&px[..c - 1]);
            a.push(px[c - 1]);
        }
        (col, a)
    };
    let opaque = |a: &[u8]| a.iter().all(|v| *v == 255);
    let pixels = match info.color_type {
        png::ColorType::Grayscale => Pixels::Raw {
            data: buf.clone(),
            components: 1,
            alpha: None,
        },
        png::ColorType::Rgb => Pixels::Raw {
            data: buf.clone(),
            components: 3,
            alpha: None,
        },
        png::ColorType::GrayscaleAlpha => {
            let (c, a) = split(2);
            let alpha = (!opaque(&a)).then_some(a);
            Pixels::Raw {
                data: c,
                components: 1,
                alpha,
            }
        }
        png::ColorType::Rgba => {
            let (c, a) = split(4);
            let alpha = (!opaque(&a)).then_some(a);
            Pixels::Raw {
                data: c,
                components: 3,
                alpha,
            }
        }
        png::ColorType::Indexed => return None,
    };
    Some(Image {
        width: w,
        height: h,
        dpi,
        pixels,
    })
}

/// Decode an image part; `None` for formats this converter does not read.
pub fn decode(data: &[u8]) -> Option<Image> {
    if data.starts_with(&[0xFF, 0xD8]) {
        jpeg(data)
    } else if data.starts_with(b"\x89PNG") {
        png(data)
    } else {
        None
    }
}
