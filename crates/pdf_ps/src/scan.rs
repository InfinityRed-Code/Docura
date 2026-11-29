//! Token scanner (PLRM 3.2).
//!
//! Works on a byte buffer that may still grow: when a token runs into the
//! end of the buffer and more data can come, [`scan`] answers [`Tok::More`]
//! and leaves the position at the start of that token.

pub enum Tok {
    Int(i32),
    Real(f64),
    /// Name; `lit` for `/name`, `imm` for `//name`.
    Name { name: Vec<u8>, lit: bool, imm: bool },
    Str(Vec<u8>),
    ProcOpen,
    ProcClose,
    Eof,
    More,
}

pub fn is_space(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delim(c: u8) -> bool {
    matches!(c, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn is_regular(c: u8) -> bool {
    !is_space(c) && !is_delim(c)
}

/// The position after the white-space character that ends a name or
/// number at `j`: the scanner consumes it (a CR LF pair counts as one), so
/// that data for `currentfile` can start on the next line. `None`: more
/// input is needed to decide.
fn after_token(buf: &[u8], j: usize, eof: bool) -> Option<usize> {
    match buf.get(j) {
        Some(13) => match buf.get(j + 1) {
            Some(10) => Some(j + 2),
            None if !eof => None,
            _ => Some(j + 1),
        },
        Some(c) if is_space(*c) => Some(j + 1),
        _ => Some(j),
    }
}

/// Number syntax: integer, real, or radix number. `None`: it is a name.
pub fn parse_number(t: &[u8]) -> Option<Tok> {
    let s = std::str::from_utf8(t).ok()?;
    let first = *t.first()?;
    if !(first.is_ascii_digit() || first == b'+' || first == b'-' || first == b'.') {
        return None;
    }
    if let Some(i) = s.find('#') {
        let base: u32 = s[..i].parse().ok()?;
        if !(2..=36).contains(&base) || i + 1 >= s.len() {
            return None;
        }
        let v = u64::from_str_radix(&s[i + 1..], base).ok()?;
        if v > u32::MAX as u64 {
            return None;
        }
        return Some(Tok::Int(v as u32 as i32));
    }
    let body = s.strip_prefix(['+', '-']).unwrap_or(s);
    if body.is_empty() {
        return None;
    }
    if body.bytes().all(|c| c.is_ascii_digit()) {
        return Some(match s.parse::<i32>() {
            Ok(i) => Tok::Int(i),
            Err(_) => Tok::Real(s.parse::<f64>().ok()?),
        });
    }
    // Real: digits with one dot and/or an exponent. Rust's parser accepts
    // more ("inf", "nan", "1_0"), so check the characters first.
    let mut digits = false;
    let mut dot = false;
    let mut exp = false;
    let b = body.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'0'..=b'9' => digits = true,
            b'.' if !dot && !exp => dot = true,
            b'e' | b'E' if digits && !exp => {
                exp = true;
                if i + 1 < b.len() && (b[i + 1] == b'+' || b[i + 1] == b'-') {
                    i += 1;
                }
                if i + 1 >= b.len() {
                    return None;
                }
            }
            _ => return None,
        }
        i += 1;
    }
    if !digits {
        return None;
    }
    s.parse::<f64>().ok().map(Tok::Real)
}

/// Read the next token of `buf` from `*pos`. `eof`: no more data follows
/// the buffer. `comment` gets the text of every comment (without `%`).
pub fn scan(buf: &[u8], pos: &mut usize, eof: bool, comment: &mut dyn FnMut(&[u8])) -> Result<Tok, String> {
    let n = buf.len();
    let mut i = *pos;
    // White space and comments.
    loop {
        while i < n && is_space(buf[i]) {
            i += 1;
        }
        if i < n && buf[i] == b'%' {
            let start = i + 1;
            let mut j = start;
            while j < n && buf[j] != b'\n' && buf[j] != b'\r' && buf[j] != 12 {
                j += 1;
            }
            if j >= n && !eof {
                *pos = i;
                return Ok(Tok::More);
            }
            comment(&buf[start..j]);
            i = j;
            continue;
        }
        break;
    }
    *pos = i;
    if i >= n {
        return Ok(if eof { Tok::Eof } else { Tok::More });
    }
    let more = |_: ()| -> Result<Tok, String> {
        if eof {
            Err("syntaxerror: unexpected end of data".into())
        } else {
            Ok(Tok::More)
        }
    };
    let c = buf[i];
    match c {
        b'{' => {
            *pos = i + 1;
            Ok(Tok::ProcOpen)
        }
        b'}' => {
            *pos = i + 1;
            Ok(Tok::ProcClose)
        }
        b'[' | b']' => {
            *pos = i + 1;
            Ok(Tok::Name { name: vec![c], lit: false, imm: false })
        }
        b'(' => {
            let mut out = Vec::new();
            let mut depth = 1;
            let mut j = i + 1;
            loop {
                if j >= n {
                    return more(());
                }
                let ch = buf[j];
                j += 1;
                match ch {
                    b'(' => {
                        depth += 1;
                        out.push(ch);
                    }
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                        out.push(ch);
                    }
                    b'\\' => {
                        if j >= n {
                            return more(());
                        }
                        let e = buf[j];
                        j += 1;
                        match e {
                            b'n' => out.push(b'\n'),
                            b'r' => out.push(b'\r'),
                            b't' => out.push(b'\t'),
                            b'b' => out.push(8),
                            b'f' => out.push(12),
                            b'\r' => {
                                if j >= n && !eof {
                                    return Ok(Tok::More);
                                }
                                if j < n && buf[j] == b'\n' {
                                    j += 1;
                                }
                            }
                            b'\n' => {}
                            b'0'..=b'7' => {
                                let mut v = (e - b'0') as u32;
                                for _ in 0..2 {
                                    if j >= n {
                                        if !eof {
                                            return Ok(Tok::More);
                                        }
                                        break;
                                    }
                                    if (b'0'..=b'7').contains(&buf[j]) {
                                        v = v * 8 + (buf[j] - b'0') as u32;
                                        j += 1;
                                    } else {
                                        break;
                                    }
                                }
                                out.push(v as u8);
                            }
                            other => out.push(other),
                        }
                    }
                    b'\r' => {
                        if j >= n && !eof {
                            return Ok(Tok::More);
                        }
                        if j < n && buf[j] == b'\n' {
                            j += 1;
                        }
                        out.push(b'\n');
                    }
                    _ => out.push(ch),
                }
            }
            *pos = j;
            Ok(Tok::Str(out))
        }
        b'<' => {
            if i + 1 >= n {
                return more(());
            }
            if buf[i + 1] == b'<' {
                *pos = i + 2;
                return Ok(Tok::Name { name: b"<<".to_vec(), lit: false, imm: false });
            }
            if buf[i + 1] == b'~' {
                let mut st = crate::file::A85::default();
                let mut out = Vec::new();
                let (used, done) = st.step(&buf[i + 2..], &mut out)?;
                if !done {
                    return more(());
                }
                *pos = i + 2 + used;
                return Ok(Tok::Str(out));
            }
            let mut out = Vec::new();
            let mut half: Option<u8> = None;
            let mut j = i + 1;
            loop {
                if j >= n {
                    return more(());
                }
                let ch = buf[j];
                j += 1;
                if ch == b'>' {
                    break;
                }
                if is_space(ch) {
                    continue;
                }
                let d = (ch as char).to_digit(16).ok_or("syntaxerror: bad hex string")? as u8;
                match half.take() {
                    Some(h) => out.push(h << 4 | d),
                    None => half = Some(d),
                }
            }
            if let Some(h) = half {
                out.push(h << 4);
            }
            *pos = j;
            Ok(Tok::Str(out))
        }
        b'>' => {
            if i + 1 >= n {
                return more(());
            }
            if buf[i + 1] == b'>' {
                *pos = i + 2;
                Ok(Tok::Name { name: b">>".to_vec(), lit: false, imm: false })
            } else {
                Err("syntaxerror: unexpected >".into())
            }
        }
        b')' => Err("syntaxerror: unexpected )".into()),
        b'/' => {
            let mut j = i + 1;
            let mut imm = false;
            if j < n && buf[j] == b'/' {
                imm = true;
                j += 1;
            } else if j >= n && !eof {
                return Ok(Tok::More);
            }
            let start = j;
            while j < n && is_regular(buf[j]) {
                j += 1;
            }
            if j >= n && !eof {
                return Ok(Tok::More);
            }
            let Some(end) = after_token(buf, j, eof) else { return Ok(Tok::More) };
            *pos = end;
            Ok(Tok::Name { name: buf[start..j].to_vec(), lit: !imm, imm })
        }
        _ => {
            let mut j = i;
            while j < n && is_regular(buf[j]) {
                j += 1;
            }
            if j >= n && !eof {
                return Ok(Tok::More);
            }
            let Some(end) = after_token(buf, j, eof) else { return Ok(Tok::More) };
            *pos = end;
            let t = &buf[i..j];
            Ok(parse_number(t).unwrap_or_else(|| Tok::Name { name: t.to_vec(), lit: false, imm: false }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(src: &[u8]) -> Vec<String> {
        let mut pos = 0;
        let mut out = Vec::new();
        loop {
            match scan(src, &mut pos, true, &mut |_| {}).unwrap() {
                Tok::Eof => break,
                Tok::Int(i) => out.push(format!("i{i}")),
                Tok::Real(r) => out.push(format!("r{r}")),
                Tok::Name { name, lit, imm } => out.push(format!("{}{}", if imm { "//" } else if lit { "/" } else { "" }, String::from_utf8_lossy(&name))),
                Tok::Str(s) => out.push(format!("({})", String::from_utf8_lossy(&s))),
                Tok::ProcOpen => out.push("{".into()),
                Tok::ProcClose => out.push("}".into()),
                Tok::More => unreachable!(),
            }
        }
        out
    }

    #[test]
    fn numbers_names_strings() {
        assert_eq!(all(b"1 -2 +3 1.5 -.5 1e3 16#FF 8#17 2147483648 - + . 1a a1 .5."), ["i1", "i-2", "i3", "r1.5", "r-0.5", "r1000", "i255", "i15", "r2147483648", "-", "+", ".", "1a", "a1", ".5."]);
        assert_eq!(all(b"/a//b/ c[d]{e}<<f>>%x\n/g"), ["/a", "//b", "/", "c", "[", "d", "]", "{", "e", "}", "<<", "f", ">>", "/g"]);
        assert_eq!(all(b"(a(b)c\\)\\n\\101\\\nz) <4a4B 4> <~87cURDZ~> <~z~>"), ["(a(b)c)\nAz)", "(JK@)", "(Hello)", "(\0\0\0\0)"]);
        assert_eq!(all(b"inf nan 1_0 1e 0x10"), ["inf", "nan", "1_0", "1e", "0x10"]);
    }

    #[test]
    fn a_token_at_the_end_of_a_growing_buffer_asks_for_more() {
        for src in [&b"abc"[..], b"(ab", b"<41", b"<~87c", b"/na", b"% comment", b"12", b"<", b"(a\\"] {
            let mut pos = 0;
            assert!(matches!(scan(src, &mut pos, false, &mut |_| {}).unwrap(), Tok::More), "{:?}", String::from_utf8_lossy(src));
            assert_eq!(pos, 0);
        }
        let mut pos = 0;
        assert!(matches!(scan(b"abc ", &mut pos, false, &mut |_| {}).unwrap(), Tok::Name { .. }));
        assert!(scan(b"(ab", &mut 0, true, &mut |_| {}).is_err());
    }

    #[test]
    fn comments_are_reported() {
        let mut seen = Vec::new();
        let mut pos = 0;
        while !matches!(scan(b"%%Title: x\n1 %two\r2", &mut pos, true, &mut |c| seen.push(c.to_vec())).unwrap(), Tok::Eof) {}
        assert_eq!(seen, [b"%Title: x".to_vec(), b"two".to_vec()]);
    }
}
