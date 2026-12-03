//! File objects and decoding filters.
//!
//! A [`PsFile`] is a buffer of readable bytes plus the place more bytes come
//! from: nothing (the job itself, a string) or a decoder on top of another
//! file, a string or a procedure. Decoders are incremental and say how much
//! input they used, so that a filter on `currentfile` leaves the bytes after
//! its end-of-data mark for the interpreter.

use crate::obj::{FileRef, Obj, Str};

pub struct PsFile {
    pub buf: Vec<u8>,
    pub pos: usize,
    /// Nothing will be appended to `buf` any more.
    pub eof: bool,
    pub src: Src,
}

pub enum Src {
    Mem,
    Filter(Box<Filter>),
}

pub struct Filter {
    pub dec: Dec,
    pub under: Under,
    /// Input taken from a procedure or string and not decoded yet.
    pub pending: Vec<u8>,
    pub under_eof: bool,
    pub pred: Option<Predictor>,
}

pub enum Under {
    File(FileRef),
    Proc(Obj),
    Str(Option<Str>),
}

pub enum Dec {
    A85(A85),
    Hex(Option<u8>),
    Flate(Box<flate2::Decompress>),
    Lzw(Box<Lzw>),
    /// JPEG data, passed through unchanged up to the end-of-image marker.
    Dct(Dct),
    RunLength(RunLength),
    /// No decoding (SubFileDecode without a count, NullEncode).
    Plain,
}

impl PsFile {
    pub fn mem(bytes: Vec<u8>) -> PsFile {
        PsFile { buf: bytes, pos: 0, eof: true, src: Src::Mem }
    }
    pub fn is_dct(&self) -> bool {
        matches!(&self.src, Src::Filter(f) if matches!(f.dec, Dec::Dct(_)))
    }
    pub fn avail(&self) -> usize {
        self.buf.len() - self.pos
    }
}

impl Dec {
    /// Decode from `input` into `out`. Returns the bytes used and whether
    /// the end of the encoded data was reached.
    pub fn step(&mut self, input: &[u8], out: &mut Vec<u8>, input_eof: bool) -> Result<(usize, bool), String> {
        match self {
            Dec::A85(s) => {
                let (n, done) = s.step(input, out)?;
                Ok((n, done || (input_eof && n == input.len())))
            }
            Dec::Hex(half) => {
                for (i, &c) in input.iter().enumerate() {
                    if c == b'>' {
                        if let Some(h) = half.take() {
                            out.push(h << 4);
                        }
                        return Ok((i + 1, true));
                    }
                    if crate::scan::is_space(c) {
                        continue;
                    }
                    let d = (c as char).to_digit(16).ok_or("ioerror: bad hex data")? as u8;
                    match half.take() {
                        Some(h) => out.push(h << 4 | d),
                        None => *half = Some(d),
                    }
                }
                Ok((input.len(), input_eof))
            }
            Dec::Flate(z) => {
                let before_in = z.total_in();
                let mut used = 0usize;
                loop {
                    out.reserve(64 * 1024);
                    let before_out = out.len();
                    let st = z.decompress_vec(&input[used..], out, flate2::FlushDecompress::None).map_err(|e| format!("ioerror: FlateDecode: {e}"))?;
                    used = (z.total_in() - before_in) as usize;
                    match st {
                        flate2::Status::StreamEnd => return Ok((used, true)),
                        _ => {
                            if used >= input.len() && out.len() < out.capacity() {
                                return Ok((used, input_eof));
                            }
                            if out.len() == before_out && used >= input.len() {
                                return Ok((used, input_eof));
                            }
                        }
                    }
                }
            }
            Dec::Lzw(l) => l.step(input, out, input_eof),
            Dec::Dct(d) => {
                let (n, done) = d.step(input)?;
                out.extend_from_slice(&input[..n]);
                Ok((n, done || (input_eof && n == input.len())))
            }
            Dec::RunLength(r) => r.step(input, out, input_eof),
            Dec::Plain => {
                out.extend_from_slice(input);
                Ok((input.len(), input_eof))
            }
        }
    }
}

#[derive(Default)]
pub struct A85 {
    acc: u32,
    n: u8,
    tilde: bool,
}

impl A85 {
    pub fn step(&mut self, input: &[u8], out: &mut Vec<u8>) -> Result<(usize, bool), String> {
        for (i, &c) in input.iter().enumerate() {
            if self.tilde {
                if c == b'>' {
                    if self.n == 1 {
                        return Err("ioerror: bad ASCII85 data".into());
                    }
                    if self.n > 1 {
                        let mut acc = self.acc as u64;
                        for _ in self.n..5 {
                            acc = acc * 85 + 84;
                        }
                        let b = (acc as u32).to_be_bytes();
                        out.extend_from_slice(&b[..self.n as usize - 1]);
                    }
                    return Ok((i + 1, true));
                }
                return Err("ioerror: bad ASCII85 end".into());
            }
            match c {
                b'~' => self.tilde = true,
                b'z' if self.n == 0 => out.extend_from_slice(&[0, 0, 0, 0]),
                b'!'..=b'u' => {
                    let v = self.acc as u64 * 85 + (c - b'!') as u64;
                    if v > u32::MAX as u64 {
                        return Err("ioerror: bad ASCII85 group".into());
                    }
                    self.acc = v as u32;
                    self.n += 1;
                    if self.n == 5 {
                        out.extend_from_slice(&self.acc.to_be_bytes());
                        self.acc = 0;
                        self.n = 0;
                    }
                }
                c if crate::scan::is_space(c) => {}
                _ => return Err("ioerror: bad ASCII85 character".into()),
            }
        }
        Ok((input.len(), false))
    }
}

/// Finds the end of a JPEG stream.
#[derive(Default)]
pub struct Dct {
    state: DctState,
}

#[derive(Default, Clone, Copy)]
enum DctState {
    #[default]
    Start,
    /// Between segments: expecting 0xFF.
    Marker,
    /// After 0xFF.
    Code,
    Len1(u8),
    Len2(u8, u8),
    Skip(u8, usize),
    /// Entropy-coded data.
    Scan,
    ScanFF,
    Done,
}

impl Dct {
    fn step(&mut self, input: &[u8]) -> Result<(usize, bool), String> {
        let mut i = 0;
        while i < input.len() {
            let c = input[i];
            i += 1;
            self.state = match self.state {
                DctState::Start | DctState::Marker => {
                    if c != 0xFF {
                        return Err("ioerror: DCTDecode: not JPEG data".into());
                    }
                    DctState::Code
                }
                DctState::Code => match c {
                    0xFF => DctState::Code,
                    0xD8 | 0x01 | 0xD0..=0xD7 => DctState::Marker,
                    0xD9 => {
                        self.state = DctState::Done;
                        return Ok((i, true));
                    }
                    m => DctState::Len1(m),
                },
                DctState::Len1(m) => DctState::Len2(m, c),
                DctState::Len2(m, hi) => {
                    let len = (hi as usize) << 8 | c as usize;
                    if len < 2 {
                        return Err("ioerror: DCTDecode: bad segment".into());
                    }
                    if len == 2 {
                        if m == 0xDA {
                            DctState::Scan
                        } else {
                            DctState::Marker
                        }
                    } else {
                        DctState::Skip(m, len - 2)
                    }
                }
                DctState::Skip(m, left) => {
                    // Skip the rest of the segment in one go.
                    let take = (left - 1).min(input.len() - i);
                    i += take;
                    let left = left - 1 - take;
                    if left == 0 {
                        if m == 0xDA {
                            DctState::Scan
                        } else {
                            DctState::Marker
                        }
                    } else {
                        DctState::Skip(m, left)
                    }
                }
                DctState::Scan => {
                    if c == 0xFF {
                        DctState::ScanFF
                    } else {
                        // Jump to the next 0xFF.
                        match input[i..].iter().position(|&b| b == 0xFF) {
                            Some(p) => i += p,
                            None => i = input.len(),
                        }
                        DctState::Scan
                    }
                }
                DctState::ScanFF => match c {
                    0x00 | 0xD0..=0xD7 => DctState::Scan,
                    0xFF => DctState::ScanFF,
                    0xD9 => {
                        self.state = DctState::Done;
                        return Ok((i, true));
                    }
                    m => DctState::Len1(m),
                },
                DctState::Done => return Ok((i - 1, true)),
            };
        }
        Ok((i, false))
    }
}

pub struct Lzw {
    table: Vec<(u16, u8, u16)>, // prefix, last byte, length
    bits: u32,
    nbits: u32,
    width: u32,
    prev: Option<u16>,
    early: u32,
    scratch: Vec<u8>,
}

impl Lzw {
    pub fn new(early_change: bool) -> Lzw {
        Lzw { table: Vec::with_capacity(4096), bits: 0, nbits: 0, width: 9, prev: None, early: early_change as u32, scratch: Vec::new() }
    }
    fn entry(&self, code: u16, out: &mut Vec<u8>, scratch: &mut Vec<u8>) -> u8 {
        if code < 256 {
            out.push(code as u8);
            return code as u8;
        }
        scratch.clear();
        let mut c = code;
        loop {
            if c < 256 {
                scratch.push(c as u8);
                break;
            }
            let (p, b, _) = self.table[c as usize - 258];
            scratch.push(b);
            c = p;
        }
        scratch.reverse();
        out.extend_from_slice(scratch);
        scratch[0]
    }
    fn step(&mut self, input: &[u8], out: &mut Vec<u8>, input_eof: bool) -> Result<(usize, bool), String> {
        let mut scratch = std::mem::take(&mut self.scratch);
        for (i, &c) in input.iter().enumerate() {
            self.bits = self.bits << 8 | c as u32;
            self.nbits += 8;
            while self.nbits >= self.width {
                let code = ((self.bits >> (self.nbits - self.width)) & ((1 << self.width) - 1)) as u16;
                self.nbits -= self.width;
                if code == 257 {
                    self.scratch = scratch;
                    return Ok((i + 1, true));
                }
                if code == 256 {
                    self.table.clear();
                    self.width = 9;
                    self.prev = None;
                    continue;
                }
                let next = 258 + self.table.len() as u16;
                if code > next || (code == next && self.prev.is_none()) {
                    return Err("ioerror: LZWDecode: bad code".into());
                }
                let first = if code == next {
                    // The code being defined: previous string + its first byte.
                    let p = self.prev.unwrap();
                    let before = out.len();
                    let f = self.entry(p, out, &mut scratch);
                    let _ = before;
                    out.push(f);
                    f
                } else {
                    self.entry(code, out, &mut scratch)
                };
                if let Some(p) = self.prev {
                    if self.table.len() < 4096 - 258 {
                        self.table.push((p, first, 0));
                    }
                }
                self.prev = Some(code);
                let size = 258 + self.table.len() as u32 + self.early;
                self.width = if size >= 2048 {
                    12
                } else if size >= 1024 {
                    11
                } else if size >= 512 {
                    10
                } else {
                    9
                };
            }
        }
        self.scratch = scratch;
        Ok((input.len(), input_eof))
    }
}

#[derive(Default)]
pub struct RunLength {
    copy: usize,
    repeat: usize,
}

impl RunLength {
    fn step(&mut self, input: &[u8], out: &mut Vec<u8>, input_eof: bool) -> Result<(usize, bool), String> {
        let mut i = 0;
        while i < input.len() {
            let c = input[i];
            i += 1;
            if self.copy > 0 {
                out.push(c);
                self.copy -= 1;
            } else if self.repeat > 0 {
                out.extend(std::iter::repeat_n(c, self.repeat));
                self.repeat = 0;
            } else if c == 128 {
                return Ok((i, true));
            } else if c < 128 {
                self.copy = c as usize + 1;
            } else {
                self.repeat = 257 - c as usize;
            }
        }
        Ok((i, input_eof))
    }
}

/// PNG (10–15) and TIFF (2) predictors on decoded data.
pub struct Predictor {
    pub predictor: u32,
    pub colors: usize,
    pub bpc: usize,
    pub columns: usize,
    pub carry: Vec<u8>,
    pub prev: Vec<u8>,
}

impl Predictor {
    pub fn new(predictor: u32, colors: usize, bpc: usize, columns: usize) -> Predictor {
        Predictor { predictor, colors, bpc, columns, carry: Vec::new(), prev: Vec::new() }
    }
    fn row_bytes(&self) -> usize {
        (self.columns * self.colors * self.bpc).div_ceil(8)
    }
    /// Take decoded bytes, append the unpredicted rows to `out`.
    pub fn feed(&mut self, data: &[u8], out: &mut Vec<u8>) -> Result<(), String> {
        self.carry.extend_from_slice(data);
        let rb = self.row_bytes();
        let bpp = (self.colors * self.bpc).div_ceil(8).max(1);
        if rb == 0 {
            return Err("rangecheck: predictor with empty rows".into());
        }
        if self.prev.len() != rb {
            self.prev = vec![0; rb];
        }
        let step = if self.predictor >= 10 { rb + 1 } else { rb };
        let mut at = 0;
        while self.carry.len() - at >= step {
            let (tag, row) = if self.predictor >= 10 { (self.carry[at], &self.carry[at + 1..at + step]) } else { (255, &self.carry[at..at + step]) };
            let mut cur = row.to_vec();
            match tag {
                0 => {}
                1 => {
                    for i in bpp..rb {
                        cur[i] = cur[i].wrapping_add(cur[i - bpp]);
                    }
                }
                2 => {
                    for i in 0..rb {
                        cur[i] = cur[i].wrapping_add(self.prev[i]);
                    }
                }
                3 => {
                    for i in 0..rb {
                        let a = if i >= bpp { cur[i - bpp] as u32 } else { 0 };
                        cur[i] = cur[i].wrapping_add(((a + self.prev[i] as u32) / 2) as u8);
                    }
                }
                4 => {
                    for i in 0..rb {
                        let a = if i >= bpp { cur[i - bpp] as i32 } else { 0 };
                        let b = self.prev[i] as i32;
                        let c = if i >= bpp { self.prev[i - bpp] as i32 } else { 0 };
                        let p = a + b - c;
                        let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                        let pr = if pa <= pb && pa <= pc {
                            a
                        } else if pb <= pc {
                            b
                        } else {
                            c
                        };
                        cur[i] = cur[i].wrapping_add(pr as u8);
                    }
                }
                255 => {
                    // TIFF predictor 2: horizontal differencing, 8 bit only.
                    if self.bpc != 8 {
                        return Err("unsupported: TIFF predictor with other than 8 bits".into());
                    }
                    for i in self.colors..rb {
                        cur[i] = cur[i].wrapping_add(cur[i - self.colors]);
                    }
                }
                _ => return Err("ioerror: bad PNG predictor row".into()),
            }
            out.extend_from_slice(&cur);
            if self.predictor >= 10 {
                self.prev = cur;
            }
            at += step;
        }
        self.carry.drain(..at);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(mut d: Dec, input: &[u8], chunk: usize) -> (Vec<u8>, usize) {
        // Feed in pieces, as a procedure source would.
        let mut out = Vec::new();
        let mut used = 0;
        let mut pending: Vec<u8> = Vec::new();
        let mut at = 0;
        loop {
            if at < input.len() {
                let end = (at + chunk).min(input.len());
                pending.extend_from_slice(&input[at..end]);
                at = end;
            }
            let (n, done) = d.step(&pending, &mut out, at >= input.len()).unwrap();
            pending.drain(..n);
            used += n;
            if done {
                return (out, used);
            }
        }
    }

    #[test]
    fn ascii_filters() {
        for chunk in [1, 3, 1000] {
            let (out, used) = run(Dec::A85(A85::default()), b"87cURD]i,\"Ebo80~>rest", chunk);
            assert_eq!(out, b"Hello World!");
            assert_eq!(used, 17);
            let (out, used) = run(Dec::Hex(None), b"48 65\n6C6c6F2>x", chunk);
            assert_eq!(out, b"Hello ");
            assert_eq!(used, 14);
        }
    }

    #[test]
    fn flate_stops_at_the_end_of_its_stream() {
        use std::io::Write;
        let plain: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(&plain).unwrap();
        let mut z = e.finish().unwrap();
        let zlen = z.len();
        z.extend_from_slice(b"trailing");
        for chunk in [7, 4096, 1 << 20] {
            let (out, used) = run(Dec::Flate(Box::new(flate2::Decompress::new(true))), &z, chunk);
            assert_eq!(out, plain);
            assert_eq!(used, zlen);
        }
    }

    #[test]
    fn lzw_and_runlength() {
        // "-----A---B" from the PDF reference, LZW example.
        let (out, _) = run(Dec::Lzw(Box::new(Lzw::new(true))), &[0x80, 0x0B, 0x60, 0x50, 0x22, 0x0C, 0x0C, 0x85, 0x01], 2);
        assert_eq!(out, b"-----A---B");
        let (out, used) = run(Dec::RunLength(RunLength::default()), &[2, b'a', b'b', b'c', 254, b'x', 128, 9], 1);
        assert_eq!(out, b"abcxxx");
        assert_eq!(used, 7);
    }

    #[test]
    fn jpeg_end_is_found() {
        // SOI, APP0 (len 4), SOS (len 2), data with stuffed FF00 and RST, EOI, junk.
        let j = [0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0xD9, 0xFF, 0xFF, 0xDA, 0, 2, 1, 0xFF, 0, 2, 0xFF, 0xD0, 3, 0xFF, 0xD9, 0xAA, 0xBB];
        for chunk in [1, 2, 100] {
            let (out, used) = run(Dec::Dct(Dct::default()), &j, chunk);
            assert_eq!(used, 21);
            assert_eq!(out, &j[..21]);
        }
    }

    #[test]
    fn png_predictor() {
        let mut p = Predictor::new(15, 1, 8, 3);
        let mut out = Vec::new();
        p.feed(&[1, 10, 1, 1], &mut out).unwrap(); // Sub
        p.feed(&[2, 1, 1], &mut out).unwrap();
        p.feed(&[1], &mut out).unwrap(); // Up, split over two calls
        assert_eq!(out, [10, 11, 12, 11, 12, 13]);
        let mut t = Predictor::new(2, 3, 8, 2);
        let mut out = Vec::new();
        t.feed(&[1, 2, 3, 1, 1, 1], &mut out).unwrap();
        assert_eq!(out, [1, 2, 3, 2, 3, 4]);
    }
}
