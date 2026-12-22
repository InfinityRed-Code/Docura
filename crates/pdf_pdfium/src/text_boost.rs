//! Stronger text for the screen (#92).
//!
//! PDFium renders glyphs unhinted: a stem of small text falls between two
//! pixel columns and comes out as two columns of grey where Acrobat, which
//! fits the stems to the pixel grid, shows one column of black. The page
//! looks paler and is harder to read, most of all below 100 % zoom.
//!
//! PDFium has no switch for that. What it can do is render the same page
//! with text not anti-aliased at all: every pixel of a glyph is then either
//! ink or background, decided at the pixel's centre. The two renderings
//! differ only at the edges of text, which tells where the text is; and the
//! hard one tells, pixel by pixel, on which side of the outline the centre
//! lies. [`boost`] moves the smooth rendering a part of the way towards the
//! hard one where that strengthens the glyph and steepens the remaining
//! soft edge. Everything that is not text (images, lines, fills) is equal
//! in both renderings and stays untouched.

/// Largest zoom (screen pixels per point) at which text is strengthened:
/// beyond it the stems are several pixels wide and hinting makes no
/// difference any more, while the second rendering would still cost its
/// time.
pub(crate) const MAX_ZOOM: f32 = 2.5;

/// Share (of 256) by which a pixel inside the glyph moves towards full ink.
const TOWARDS_INK: u32 = 102; // 40 %
/// Exponent on the remaining background share of a pixel outside the
/// glyph's hard outline, as a lookup table over `value * 255 / background`.
const EDGE_GAMMA: f32 = 1.4;
/// Half the side of the window that decides whether text is dark on light
/// or light on dark.
const REACH: usize = 2;
/// Least difference (sum over the three colours) between ink and
/// background for the two to be told apart.
const MIN_CONTRAST: u32 = 96;
/// Mark in the brightness buffer: the pixel differs between the renderings.
const EDGE: u16 = 0x8000;

fn gamma_table() -> &'static [u8; 256] {
    static TABLE: std::sync::OnceLock<[u8; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0u8; 256];
        for (i, v) in t.iter_mut().enumerate() {
            *v = ((i as f32 / 255.0).powf(EDGE_GAMMA) * 255.0).round() as u8;
        }
        t
    })
}

/// Strengthens the text in `smooth` with the help of `hard`, the same
/// bitmap rendered with text not anti-aliased. Both have four bytes per
/// pixel in rows of `stride` bytes; the fourth byte is left alone.
pub(crate) fn boost(smooth: &mut [u8], hard: &[u8], width: usize, height: usize, stride: usize) {
    if width == 0 || height == 0 || stride < width * 4 {
        return;
    }
    let needed = stride * (height - 1) + width * 4;
    if smooth.len() < needed || hard.len() < needed {
        return;
    }
    // Brightness of the hard rendering, for the windows below, and whether
    // the pixel is the same in both renderings ([`EDGE`] if not): such a
    // pixel is plain ink or plain background, or no text at all.
    let mut light = vec![0u16; width * height];
    for (y, row) in light.chunks_exact_mut(width).enumerate() {
        let line = &hard[y * stride..y * stride + width * 4];
        let soft = &smooth[y * stride..y * stride + width * 4];
        if line == soft {
            for (v, p) in row.iter_mut().zip(line.as_chunks::<4>().0) {
                *v = p[0] as u16 + p[1] as u16 + p[2] as u16;
            }
        } else {
            for ((v, p), q) in row.iter_mut().zip(line.as_chunks::<4>().0).zip(soft.as_chunks::<4>().0) {
                *v = p[0] as u16 + p[1] as u16 + p[2] as u16;
                if p[..3] != q[..3] {
                    *v |= EDGE;
                }
            }
        }
    }
    // Bands of rows, one per thread: every row is written by one of them
    // only, and all of them only read `hard` and `light`.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    let rows = if width * height < 200_000 { height } else { height.div_ceil(threads) };
    let light = &light;
    std::thread::scope(|scope| {
        for (band, part) in smooth.chunks_mut(rows * stride).enumerate() {
            let mut work = move || boost_rows(part, hard, light, width, height, stride, band * rows);
            if rows == height {
                work();
            } else {
                scope.spawn(work);
            }
        }
    });
}

/// [`boost`] for the rows from `first` on that `part` holds.
fn boost_rows(part: &mut [u8], hard: &[u8], light: &[u16], width: usize, height: usize, stride: usize, first: usize) {
    let gamma = gamma_table();
    for (n, line) in part.chunks_mut(stride).enumerate() {
        let y = first + n;
        if line.len() < width * 4 {
            break;
        }
        let hard_line = &hard[y * stride..y * stride + width * 4];
        // Rows without text are the rule: compare them in one go.
        if line[..width * 4] == *hard_line {
            continue;
        }
        let (y0, y1) = (y.saturating_sub(REACH), (y + REACH).min(height - 1));
        for x in 0..width {
            let i = x * 4;
            if line[i..i + 3] == hard_line[i..i + 3] {
                continue;
            }
            // Is the text dark on light ground or the other way round?
            // The plain pixels around this one tell: next to small text
            // they are all background; next to large type there is ink
            // among them, but less of it.
            let (x0, x1) = (x.saturating_sub(REACH), (x + REACH).min(width - 1));
            let (mut lo, mut hi) = (u16::MAX, 0u16);
            for wy in y0..=y1 {
                for &s in &light[wy * width + x0..=wy * width + x1] {
                    if s & EDGE == 0 {
                        lo = lo.min(s);
                        hi = hi.max(s);
                    }
                }
            }
            if lo > hi {
                continue; // no plain pixel in reach
            }
            let own = line[i] as u32 + line[i + 1] as u32 + line[i + 2] as u32;
            let dark_text = if ((hi - lo) as u32) < MIN_CONTRAST {
                // Background only.
                let ground = (lo as u32 + hi as u32) / 2;
                if own.abs_diff(ground) < MIN_CONTRAST / 4 {
                    continue;
                }
                own < ground
            } else {
                let middle = (lo + hi) / 2;
                let (mut dark, mut all) = (0usize, 0usize);
                for wy in y0..=y1 {
                    for &s in &light[wy * width + x0..=wy * width + x1] {
                        if s & EDGE == 0 {
                            all += 1;
                            dark += usize::from(s < middle);
                        }
                    }
                }
                // A toss-up: type that large needs no help.
                if dark * 20 < all * 9 {
                    true
                } else if dark * 20 > all * 11 {
                    false
                } else {
                    continue;
                }
            };
            for c in 0..3 {
                let (p, q) = (line[i + c] as u32, hard_line[i + c] as u32);
                // Mirror light text so that ink is always the smaller value.
                let (p, q) = if dark_text { (p, q) } else { (255 - p, 255 - q) };
                let v = if q < p {
                    // Inside the hard outline: towards the ink.
                    p - (((p - q) * TOWARDS_INK) >> 8)
                } else if q > p {
                    // Outside: `q` is the background, `p / q` its share.
                    q * gamma[(p * 255 / q) as usize] as u32 / 255
                } else {
                    p
                };
                line[i + c] = if dark_text { v as u8 } else { (255 - v) as u8 };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bitmap of grey pixels from one value per pixel.
    fn grey(values: &[u8]) -> Vec<u8> {
        values.iter().flat_map(|&v| [v, v, v, 0x5A]).collect()
    }

    #[test]
    fn a_soft_stem_becomes_darker_and_keeps_its_place() {
        // One row cut through a stem that straddles two columns.
        let mut smooth = grey(&[255, 255, 255, 110, 150, 255, 255, 255, 255]);
        let hard = grey(&[255, 255, 255, 0, 255, 255, 255, 255, 255]);
        boost(&mut smooth, &hard, 9, 1, 36);
        let v: Vec<u8> = smooth.chunks(4).map(|p| p[0]).collect();
        assert_eq!(v[..3], [255, 255, 255]);
        assert_eq!(v[5..], [255, 255, 255, 255]);
        // Inside the outline: 40 % of the way to black.
        assert_eq!(v[3], 110 - ((110 * 102) >> 8) as u8);
        // Outside: darker as well, but less than the pixel inside.
        assert!(v[4] < 150 && v[4] > v[3], "{v:?}");
        // The fourth byte is nobody's business.
        assert!(smooth.chunks(4).all(|p| p[3] == 0x5A));
    }

    #[test]
    fn light_text_on_dark_ground_becomes_lighter() {
        let mut smooth = grey(&[0, 0, 0, 145, 105, 0, 0, 0, 0]);
        let hard = grey(&[0, 0, 0, 255, 0, 0, 0, 0, 0]);
        boost(&mut smooth, &hard, 9, 1, 36);
        let v: Vec<u8> = smooth.chunks(4).map(|p| p[0]).collect();
        assert_eq!(v[..3], [0, 0, 0]);
        assert_eq!(v[3], 145 + (((255 - 145) * 102) >> 8) as u8);
        assert!(v[4] > 105 && v[4] < v[3], "{v:?}");
    }

    #[test]
    fn coloured_text_keeps_its_colour() {
        // Red ink (255, 0, 0) on white: the red channel never differs.
        let mut smooth = vec![255, 255, 255, 0, 255, 120, 120, 0, 255, 255, 255, 0, 255, 255, 255, 0, 255, 255, 255, 0];
        let hard = vec![255, 255, 255, 0, 255, 0, 0, 0, 255, 255, 255, 0, 255, 255, 255, 0, 255, 255, 255, 0];
        boost(&mut smooth, &hard, 5, 1, 20);
        assert_eq!(smooth[4], 255);
        assert!(smooth[5] < 120 && smooth[6] < 120);
        assert_eq!(smooth[5], smooth[6]);
    }

    #[test]
    fn what_is_equal_in_both_renderings_stays() {
        // A photograph next to text: only the text pixel moves.
        let mut smooth = grey(&[10, 80, 200, 33, 255, 255, 255, 128, 255, 255, 255]);
        let hard = grey(&[10, 80, 200, 33, 255, 255, 255, 0, 255, 255, 255]);
        let before = smooth.clone();
        boost(&mut smooth, &hard, 11, 1, 44);
        assert_eq!(smooth[..28], before[..28]);
        assert!(smooth[28] < 128);
        assert_eq!(smooth[32..], before[32..]);
    }

    #[test]
    fn where_ink_and_ground_cannot_be_told_apart_nothing_changes() {
        let unchanged = |soft: &[u8], hard: &[u8]| {
            let (mut smooth, hard) = (grey(soft), grey(hard));
            let before = smooth.clone();
            boost(&mut smooth, &hard, soft.len(), 1, soft.len() * 4);
            assert_eq!(smooth, before, "{soft:?}");
        };
        // As much plain ink as plain ground around the pixel.
        unchanged(&[0, 255, 100, 0, 255], &[0, 255, 255, 0, 255]);
        // No plain pixel in reach at all.
        unchanged(&[90, 100, 110, 120, 130], &[0, 0, 255, 255, 255]);
        // The pixel is as good as the ground it stands on.
        unchanged(&[200, 200, 195, 200, 200], &[200, 200, 180, 200, 200]);
    }

    #[test]
    fn faint_text_is_strengthened_within_its_own_range() {
        let mut smooth = grey(&[200, 200, 170, 200, 200]);
        let hard = grey(&[200, 200, 140, 200, 200]);
        boost(&mut smooth, &hard, 5, 1, 20);
        assert_eq!(smooth[8], 170 - ((30 * 102) >> 8) as u8);
    }

    #[test]
    fn rows_are_found_by_their_stride_and_short_buffers_are_refused() {
        // Two rows of two pixels, four bytes of padding after each row.
        let row = |a: u8, b: u8| vec![a, a, a, 0, b, b, b, 0, 9, 9, 9, 9];
        let mut smooth = [row(255, 255), row(120, 255)].concat();
        let hard = [row(255, 255), row(0, 255)].concat();
        boost(&mut smooth, &hard, 2, 2, 12);
        assert!(smooth[12] < 120);
        assert_eq!(smooth[8..12], [9, 9, 9, 9]);
        let mut short = vec![0u8; 8];
        boost(&mut short, &hard, 2, 2, 12);
        assert_eq!(short, vec![0u8; 8]);
        boost(&mut short, &hard, 0, 2, 12);
        boost(&mut short, &hard, 2, 2, 4);
    }
}
