//! Operators that do not touch the page: stack, arithmetic, control,
//! strings, arrays, dictionaries, conversion, resources, files.

use std::rc::Rc;

use crate::file::{Dec, Lzw, Predictor, RunLength, Under, A85};
use crate::interp::{err, unsupported, Flow, Frame, Interp, R};
use crate::obj::*;

pub fn register(it: &mut Interp) {
    // Stack.
    it.reg("pop", |i| i.pop().map(|_| ()));
    it.reg("exch", |i| {
        i.need(2)?;
        let n = i.o.len();
        i.o.swap(n - 1, n - 2);
        Ok(())
    });
    it.reg("dup", |i| {
        let o = i.peek(0)?.clone();
        i.push(o)
    });
    it.reg("copy", op_copy);
    it.reg("index", |i| {
        let n = i.pop_usize()?;
        let o = i.peek(n)?.clone();
        i.push(o)
    });
    it.reg("roll", |i| {
        let j = i.pop_int()?;
        let n = i.pop_usize()?;
        i.need(n)?;
        if n > 0 {
            let at = i.o.len() - n;
            let k = j.rem_euclid(n as i32) as usize;
            i.o[at..].rotate_right(k);
        }
        Ok(())
    });
    it.reg("clear", |i| {
        i.o.clear();
        Ok(())
    });
    it.reg("count", |i| i.push(Obj::int(i.o.len() as i32)));
    it.reg("mark", |i| i.push(Obj::lit(Val::Mark)));
    it.reg("[", |i| i.push(Obj::lit(Val::Mark)));
    it.reg("<<", |i| i.push(Obj::lit(Val::Mark)));
    it.reg("cleartomark", |i| {
        let n = to_mark(i)?;
        let len = i.o.len();
        i.o.truncate(len - n - 1);
        Ok(())
    });
    it.reg("counttomark", |i| {
        let n = to_mark(i)?;
        i.push(Obj::int(n as i32))
    });
    it.reg("]", |i| {
        let n = to_mark(i)?;
        let at = i.o.len() - n;
        let v = i.o.split_off(at);
        i.o.pop();
        let a = i.new_arr(v)?;
        i.push(a)
    });
    it.reg(">>", |i| {
        let n = to_mark(i)?;
        if n % 2 != 0 {
            return err("rangecheck", "odd number of operands for >>");
        }
        let at = i.o.len() - n;
        let v = i.o.split_off(at);
        i.o.pop();
        let d = Dict::new(n / 2);
        let mut it2 = v.into_iter();
        while let (Some(k), Some(val)) = (it2.next(), it2.next()) {
            i.dict_put(&d, k, val)?;
        }
        i.push(Obj::lit(Val::Dict(d)))
    });

    // Arithmetic.
    it.reg("add", |i| arith(i, |a, b| a.checked_add(b), |a, b| a + b));
    it.reg("sub", |i| arith(i, |a, b| a.checked_sub(b), |a, b| a - b));
    it.reg("mul", |i| arith(i, |a, b| a.checked_mul(b), |a, b| a * b));
    it.reg("div", |i| {
        let b = i.pop_num()?;
        let a = i.pop_num()?;
        if b == 0.0 {
            return err("undefinedresult", "division by zero");
        }
        i.push_num(a / b)
    });
    it.reg("idiv", |i| {
        let b = i.pop_int()?;
        let a = i.pop_int()?;
        if b == 0 {
            return err("undefinedresult", "division by zero");
        }
        i.push(Obj::int(a.wrapping_div(b)))
    });
    it.reg("mod", |i| {
        let b = i.pop_int()?;
        let a = i.pop_int()?;
        if b == 0 {
            return err("undefinedresult", "division by zero");
        }
        i.push(Obj::int(a.wrapping_rem(b)))
    });
    it.reg("neg", |i| unary(i, |a| a.checked_neg(), |a| -a));
    it.reg("abs", |i| unary(i, |a| a.checked_abs(), f64::abs));
    it.reg("ceiling", |i| unary(i, Some, f64::ceil));
    it.reg("floor", |i| unary(i, Some, f64::floor));
    it.reg("round", |i| unary(i, Some, |a| (a + 0.5).floor()));
    it.reg("truncate", |i| unary(i, Some, f64::trunc));
    it.reg("sqrt", |i| {
        let a = i.pop_num()?;
        if a < 0.0 {
            return err("rangecheck", "sqrt of a negative number");
        }
        i.push_num(a.sqrt())
    });
    it.reg("atan", |i| {
        let den = i.pop_num()?;
        let num = i.pop_num()?;
        if den == 0.0 && num == 0.0 {
            return err("undefinedresult", "atan of 0 0");
        }
        let mut a = num.atan2(den).to_degrees();
        if a < 0.0 {
            a += 360.0;
        }
        i.push_num(a)
    });
    it.reg("cos", |i| {
        let a = i.pop_num()?;
        i.push_num(cos_deg(a))
    });
    it.reg("sin", |i| {
        let a = i.pop_num()?;
        i.push_num(sin_deg(a))
    });
    it.reg("exp", |i| {
        let e = i.pop_num()?;
        let b = i.pop_num()?;
        let v = b.powf(e);
        if !v.is_finite() {
            return err("undefinedresult", "exp");
        }
        i.push_num(v)
    });
    it.reg("ln", |i| {
        let a = i.pop_num()?;
        if a <= 0.0 {
            return err("rangecheck", "ln");
        }
        i.push_num(a.ln())
    });
    it.reg("log", |i| {
        let a = i.pop_num()?;
        if a <= 0.0 {
            return err("rangecheck", "log");
        }
        i.push_num(a.log10())
    });
    it.reg("rand", |i| {
        let v = i.rand();
        i.push(Obj::int(v))
    });
    it.reg("srand", |i| {
        let v = i.pop_int()?;
        i.srand(v as u32);
        Ok(())
    });
    it.reg("rrand", |i| i.push(Obj::int(i.rrand())));

    // Comparison and logic.
    it.reg("eq", |i| {
        let b = i.pop()?;
        let a = i.pop()?;
        let r = equal(i, &a, &b);
        i.push(Obj::bool(r))
    });
    it.reg("ne", |i| {
        let b = i.pop()?;
        let a = i.pop()?;
        let r = equal(i, &a, &b);
        i.push(Obj::bool(!r))
    });
    it.reg("gt", |i| compare(i, |o| o == std::cmp::Ordering::Greater));
    it.reg("ge", |i| compare(i, |o| o != std::cmp::Ordering::Less));
    it.reg("lt", |i| compare(i, |o| o == std::cmp::Ordering::Less));
    it.reg("le", |i| compare(i, |o| o != std::cmp::Ordering::Greater));
    it.reg("and", |i| logic(i, |a, b| a & b, |a, b| a & b));
    it.reg("or", |i| logic(i, |a, b| a | b, |a, b| a | b));
    it.reg("xor", |i| logic(i, |a, b| a ^ b, |a, b| a ^ b));
    it.reg("not", |i| match i.pop()?.v {
        Val::Bool(b) => i.push(Obj::bool(!b)),
        Val::Int(v) => i.push(Obj::int(!v)),
        _ => err("typecheck", "not"),
    });
    it.reg("bitshift", |i| {
        let s = i.pop_int()?;
        let v = i.pop_int()?;
        let r = if s >= 32 || s <= -32 {
            0
        } else if s >= 0 {
            ((v as u32) << s) as i32
        } else {
            ((v as u32) >> (-s)) as i32
        };
        i.push(Obj::int(r))
    });

    // Control.
    it.reg("exec", |i| {
        let o = i.pop()?;
        i.execute(o)
    });
    it.reg("if", |i| {
        let p = i.pop_proc()?;
        if i.pop_bool()? {
            i.execute(p)?;
        }
        Ok(())
    });
    it.reg("ifelse", |i| {
        let b = i.pop_proc()?;
        let a = i.pop_proc()?;
        let c = i.pop_bool()?;
        i.execute(if c { a } else { b })
    });
    it.reg("for", |i| {
        let proc = i.pop_proc()?;
        i.need(3)?;
        let n = i.o.len();
        let int = i.o[n - 3..n - 1].iter().all(|o| matches!(o.v, Val::Int(_)));
        let v = i.pop_nums(3)?;
        if v[1] == 0.0 {
            // Would never end.
            return err("rangecheck", "for with increment 0");
        }
        frame(i, Frame::For { cur: v[0], inc: v[1], lim: v[2], int, proc })
    });
    it.reg("repeat", |i| {
        let proc = i.pop_proc()?;
        let n = i.pop_int()?;
        if n < 0 {
            return err("rangecheck", "repeat");
        }
        frame(i, Frame::Repeat { n, proc })
    });
    it.reg("loop", |i| {
        let proc = i.pop_proc()?;
        frame(i, Frame::Loop { proc })
    });
    it.reg("exit", |_| Err(Flow::Exit));
    it.reg("stop", |_| Err(Flow::Stop));
    it.reg("stopped", |i| {
        let o = i.pop()?;
        frame(i, Frame::Stopped)?;
        i.execute(o)
    });
    it.reg("quit", |_| Err(Flow::Quit));
    it.reg("countexecstack", |i| i.push(Obj::int(i.e.len() as i32)));
    it.reg("forall", |i| {
        let proc = i.pop_proc()?;
        let o = i.pop()?;
        match o.v {
            Val::Arr(arr) => frame(i, Frame::ForallArr { arr, i: 0, proc }),
            Val::Str(s) => frame(i, Frame::ForallStr { s, i: 0, proc }),
            Val::Dict(d) => frame(i, Frame::ForallDict { items: d.entries(), i: 0, proc }),
            _ => err("typecheck", "forall"),
        }
    });

    // Types and conversion.
    it.reg("type", |i| {
        let o = i.pop()?;
        let s = i.n(o.type_name());
        i.push(Obj::exec(Val::Name(s)))
    });
    it.reg("cvlit", |i| {
        let mut o = i.pop()?;
        o.x = false;
        i.push(o)
    });
    it.reg("cvx", |i| {
        let mut o = i.pop()?;
        o.x = true;
        i.push(o)
    });
    it.reg("xcheck", |i| {
        let o = i.pop()?;
        i.push(Obj::bool(o.x))
    });
    for n in ["executeonly", "noaccess", "readonly"] {
        it.reg(n, |i| i.need(1));
    }
    for n in ["rcheck", "wcheck"] {
        it.reg(n, |i| {
            i.pop()?;
            i.push(Obj::bool(true))
        });
    }
    it.reg("cvi", |i| {
        let v = to_number(i)?;
        let t = v.trunc();
        if t.abs() > i32::MAX as f64 {
            return err("rangecheck", "cvi");
        }
        i.push(Obj::int(t as i32))
    });
    it.reg("cvr", |i| {
        let v = to_number(i)?;
        i.push_num(v)
    });
    it.reg("cvn", |i| {
        let s = i.pop()?;
        let Val::Str(st) = &s.v else { return err("typecheck", "cvn") };
        let b = st.to_vec();
        let n = i.names.intern(&b);
        i.push(Obj { v: Val::Name(n), x: s.x })
    });
    it.reg("cvs", |i| {
        let dst = i.pop_str()?;
        let o = i.pop()?;
        let text = to_text(i, &o);
        if text.len() > dst.len {
            return err("rangecheck", "cvs: string too short");
        }
        dst.data.borrow_mut()[dst.off..dst.off + text.len()].copy_from_slice(&text);
        i.push(Obj::lit(Val::Str(dst.sub(0, text.len()))))
    });
    it.reg("cvrs", |i| {
        let dst = i.pop_str()?;
        let radix = i.pop_int()?;
        let o = i.pop()?;
        if !(2..=36).contains(&radix) {
            return err("rangecheck", "cvrs");
        }
        let text = if radix == 10 {
            to_text(i, &o)
        } else {
            let v = match o.v {
                Val::Int(v) => v as u32,
                Val::Real(r) => r as i64 as u32,
                _ => return err("typecheck", "cvrs"),
            };
            let mut s = Vec::new();
            let mut v = v;
            loop {
                s.push(std::char::from_digit(v % radix as u32, radix as u32).unwrap().to_ascii_uppercase() as u8);
                v /= radix as u32;
                if v == 0 {
                    break;
                }
            }
            s.reverse();
            s
        };
        if text.len() > dst.len {
            return err("rangecheck", "cvrs: string too short");
        }
        dst.data.borrow_mut()[dst.off..dst.off + text.len()].copy_from_slice(&text);
        i.push(Obj::lit(Val::Str(dst.sub(0, text.len()))))
    });

    // Strings and arrays.
    it.reg("string", |i| {
        let n = i.pop_usize()?;
        if n > 65535 * 1024 {
            return err("limitcheck", "string");
        }
        let s = i.new_str(vec![0; n])?;
        i.push(s)
    });
    it.reg("array", |i| {
        let n = i.pop_usize()?;
        if n > 16_000_000 {
            return err("limitcheck", "array");
        }
        let a = i.new_arr(vec![Obj::null(); n])?;
        i.push(a)
    });
    it.reg("packedarray", |i| {
        let n = i.pop_usize()?;
        i.need(n)?;
        let at = i.o.len() - n;
        let v = i.o.split_off(at);
        let a = i.new_arr(v)?;
        i.push(a)
    });
    it.reg("length", |i| {
        let o = i.pop()?;
        let n = match &o.v {
            Val::Str(s) => s.len,
            Val::Arr(a) => a.len,
            Val::Dict(d) => d.len(),
            Val::Name(s) => i.names.get(*s).len(),
            _ => return err("typecheck", "length"),
        };
        i.push(Obj::int(n as i32))
    });
    it.reg("get", |i| {
        let k = i.pop()?;
        let c = i.pop()?;
        match &c.v {
            Val::Arr(a) => {
                let ix = index(&k, a.len)?;
                i.push(a.get(ix))
            }
            Val::Str(s) => {
                let ix = index(&k, s.len)?;
                i.push(Obj::int(s.get(ix) as i32))
            }
            Val::Dict(d) => {
                let key = i.key_of(&k)?;
                match d.get(key) {
                    Some(v) => i.push(v),
                    None => {
                        let t = to_text(i, &k);
                        err("undefined", String::from_utf8_lossy(&t))
                    }
                }
            }
            _ => err("typecheck", "get"),
        }
    });
    it.reg("put", |i| {
        let v = i.pop()?;
        let k = i.pop()?;
        let c = i.pop()?;
        match &c.v {
            Val::Arr(a) => {
                let ix = index(&k, a.len)?;
                a.data.borrow_mut()[a.off + ix] = v;
                Ok(())
            }
            Val::Str(s) => {
                let ix = index(&k, s.len)?;
                let Val::Int(b) = v.v else { return err("typecheck", "put") };
                if !(0..=255).contains(&b) {
                    return err("rangecheck", "put: not a byte");
                }
                s.data.borrow_mut()[s.off + ix] = b as u8;
                Ok(())
            }
            Val::Dict(d) => i.dict_put(d, k, v),
            _ => err("typecheck", "put"),
        }
    });
    it.reg("getinterval", |i| {
        let count = i.pop_usize()?;
        let start = i.pop_usize()?;
        let c = i.pop()?;
        match &c.v {
            Val::Arr(a) => {
                if start + count > a.len {
                    return err("rangecheck", "getinterval");
                }
                i.push(Obj { v: Val::Arr(a.sub(start, count)), x: c.x })
            }
            Val::Str(s) => {
                if start + count > s.len {
                    return err("rangecheck", "getinterval");
                }
                i.push(Obj { v: Val::Str(s.sub(start, count)), x: c.x })
            }
            _ => err("typecheck", "getinterval"),
        }
    });
    it.reg("putinterval", |i| {
        let src = i.pop()?;
        let start = i.pop_usize()?;
        let dst = i.pop()?;
        match (&dst.v, &src.v) {
            (Val::Arr(d), Val::Arr(s)) => {
                if start + s.len > d.len {
                    return err("rangecheck", "putinterval");
                }
                let items = s.to_vec();
                d.data.borrow_mut()[d.off + start..d.off + start + items.len()].clone_from_slice(&items);
                Ok(())
            }
            (Val::Str(d), Val::Str(s)) => {
                if start + s.len > d.len {
                    return err("rangecheck", "putinterval");
                }
                let bytes = s.to_vec();
                d.data.borrow_mut()[d.off + start..d.off + start + bytes.len()].copy_from_slice(&bytes);
                Ok(())
            }
            _ => err("typecheck", "putinterval"),
        }
    });
    it.reg("aload", |i| {
        let o = i.pop()?;
        let Val::Arr(a) = &o.v else { return err("typecheck", "aload") };
        for v in a.to_vec() {
            i.push(v)?;
        }
        i.push(o)
    });
    it.reg("astore", |i| {
        let o = i.pop()?;
        let Val::Arr(a) = &o.v else { return err("typecheck", "astore") };
        i.need(a.len)?;
        let at = i.o.len() - a.len;
        let v = i.o.split_off(at);
        a.data.borrow_mut()[a.off..a.off + a.len].clone_from_slice(&v);
        i.push(o)
    });
    it.reg("search", |i| {
        let seek = i.pop_str()?.to_vec();
        let s = i.pop_str()?;
        let hay = s.to_vec();
        let found = if seek.is_empty() { Some(0) } else { hay.windows(seek.len()).position(|w| w == seek.as_slice()) };
        match found {
            Some(p) => {
                i.push(Obj::lit(Val::Str(s.sub(p + seek.len(), s.len - p - seek.len()))))?;
                i.push(Obj::lit(Val::Str(s.sub(p, seek.len()))))?;
                i.push(Obj::lit(Val::Str(s.sub(0, p))))?;
                i.push(Obj::bool(true))
            }
            None => {
                i.push(Obj::lit(Val::Str(s)))?;
                i.push(Obj::bool(false))
            }
        }
    });
    it.reg("anchorsearch", |i| {
        let seek = i.pop_str()?.to_vec();
        let s = i.pop_str()?;
        if s.to_vec().starts_with(&seek) {
            i.push(Obj::lit(Val::Str(s.sub(seek.len(), s.len - seek.len()))))?;
            i.push(Obj::lit(Val::Str(s.sub(0, seek.len()))))?;
            i.push(Obj::bool(true))
        } else {
            i.push(Obj::lit(Val::Str(s)))?;
            i.push(Obj::bool(false))
        }
    });
    it.reg("token", |i| {
        let o = i.pop()?;
        match o.v {
            Val::Str(s) => {
                let f = Rc::new(std::cell::RefCell::new(crate::file::PsFile::mem(s.to_vec())));
                match i.read_token(&f)? {
                    Some(t) => {
                        let used = f.borrow().pos.min(s.len);
                        i.push(Obj::lit(Val::Str(s.sub(used, s.len - used))))?;
                        i.push(t)?;
                        i.push(Obj::bool(true))
                    }
                    None => i.push(Obj::bool(false)),
                }
            }
            Val::File(f) => match i.read_token(&f)? {
                Some(t) => {
                    i.push(t)?;
                    i.push(Obj::bool(true))
                }
                None => i.push(Obj::bool(false)),
            },
            _ => err("typecheck", "token"),
        }
    });

    // Dictionaries.
    it.reg("dict", |i| {
        let n = i.pop_usize()?;
        i.charge(64)?;
        i.push(Obj::lit(Val::Dict(Dict::new(n))))
    });
    it.reg("begin", |i| {
        let d = i.pop_dict()?;
        if i.d.len() >= i.limits.max_dict_depth {
            return err("dictstackoverflow", "");
        }
        i.d.push(d);
        Ok(())
    });
    it.reg("end", |i| {
        if i.d.len() <= 3 {
            return err("dictstackunderflow", "");
        }
        i.d.pop();
        Ok(())
    });
    it.reg("def", |i| {
        let mut v = i.pop()?;
        let k = i.pop()?;
        if let (Val::Name(n), Val::Arr(a)) = (&k.v, &v.v) {
            if v.x && a.len == FILL16_LEN && i.names.get(*n) == b"fill16Incr" && proc_text(i, a, 0) == FILL16 {
                if let Some(native) = i.names.lookup(b".fill16incr").and_then(|s| i.systemdict.name(s)) {
                    v = native;
                }
            }
        }
        let d = i.d.last().unwrap().clone();
        i.dict_put(&d, k, v)
    });
    it.reg(".fill16incr", |i| {
        // start string: big-endian 16-bit numbers counting up from start.
        i.need(2)?;
        let (Some(start), Val::Str(s)) = (i.peek(1)?.num(), i.peek(0)?.v.clone()) else { return err("typecheck", "fill16Incr") };
        {
            let mut data = s.data.borrow_mut();
            for k in 0..s.len / 2 {
                let v = (k as f64 + start).trunc();
                if !(0.0..65536.0).contains(&v) {
                    return err("rangecheck", "fill16Incr");
                }
                let v = v as u32;
                data[s.off + 2 * k] = (v >> 8) as u8;
                data[s.off + 2 * k + 1] = v as u8;
            }
        }
        i.pop()?;
        i.pop()?;
        Ok(())
    });
    it.reg("load", |i| {
        let k = i.pop()?;
        let key = i.key_of(&k)?;
        match i.d.iter().rev().find_map(|d| d.get(key)) {
            Some(v) => i.push(v),
            None => {
                let t = to_text(i, &k);
                err("undefined", String::from_utf8_lossy(&t))
            }
        }
    });
    it.reg("store", |i| {
        let v = i.pop()?;
        let k = i.pop()?;
        let key = i.key_of(&k)?;
        let d = i.d.iter().rev().find(|d| d.get(key).is_some()).unwrap_or(i.d.last().unwrap()).clone();
        i.dict_put(&d, k, v)
    });
    it.reg("known", |i| {
        let k = i.pop()?;
        let d = i.pop_dict()?;
        let key = i.key_of(&k)?;
        i.push(Obj::bool(d.get(key).is_some()))
    });
    it.reg("where", |i| {
        let k = i.pop()?;
        let key = i.key_of(&k)?;
        match i.d.iter().rev().find(|d| d.get(key).is_some()).cloned() {
            Some(d) => {
                i.push(Obj::lit(Val::Dict(d)))?;
                i.push(Obj::bool(true))
            }
            None => i.push(Obj::bool(false)),
        }
    });
    it.reg("undef", |i| {
        let k = i.pop()?;
        let d = i.pop_dict()?;
        let key = i.key_of(&k)?;
        d.0.borrow_mut().map.remove(&key);
        Ok(())
    });
    it.reg("maxlength", |i| {
        let d = i.pop_dict()?;
        let n = d.0.borrow().max.max(d.len());
        i.push(Obj::int(n as i32))
    });
    it.reg("currentdict", |i| {
        let d = i.d.last().unwrap().clone();
        i.push(Obj::lit(Val::Dict(d)))
    });
    it.reg("countdictstack", |i| i.push(Obj::int(i.d.len() as i32)));
    it.reg("cleardictstack", |i| {
        i.d.truncate(3);
        Ok(())
    });
    it.reg("dictstack", |i| {
        let a = i.pop_arr()?;
        if a.len < i.d.len() {
            return err("rangecheck", "dictstack");
        }
        for (k, d) in i.d.iter().enumerate() {
            a.data.borrow_mut()[a.off + k] = Obj::lit(Val::Dict(d.clone()));
        }
        let n = i.d.len();
        i.push(Obj::lit(Val::Arr(a.sub(0, n))))
    });
    it.reg("bind", |i| {
        let o = i.peek(0)?.clone();
        if let Val::Arr(a) = &o.v {
            bind(i, a, 0);
        }
        Ok(())
    });

    // Resources.
    it.reg("defineresource", |i| {
        let cat = pop_name(i)?;
        let inst = i.pop()?;
        let key = i.pop()?;
        let font = i.n("Font");
        if cat == font {
            i.push(key)?;
            i.push(inst)?;
            return crate::text::definefont(i);
        }
        let d = i.resources.entry(cat).or_insert_with(|| Dict::new(16)).clone();
        if let Val::Dict(inst_d) = &inst.v {
            crate::text::on_define_resource(i, cat, &key, inst_d);
        }
        i.dict_put(&d, key, inst.clone())?;
        i.push(inst)
    });
    it.reg("findresource", |i| {
        let cat = pop_name(i)?;
        let key = i.pop()?;
        let font = i.n("Font");
        if cat == font {
            i.push(key)?;
            return crate::text::findfont(i);
        }
        let k = i.key_of(&key)?;
        match i.resources.get(&cat).and_then(|d| d.get(k)) {
            Some(v) => i.push(v),
            None => {
                let t = to_text(i, &key);
                err("undefinedresource", format!("{} {}", i.names.text(cat), String::from_utf8_lossy(&t)))
            }
        }
    });
    it.reg("resourcestatus", |i| {
        let cat = pop_name(i)?;
        let key = i.pop()?;
        let k = i.key_of(&key)?;
        let font = i.n("Font");
        let found = if cat == font { i.fontdir.get(k).is_some() } else { i.resources.get(&cat).is_some_and(|d| d.get(k).is_some()) };
        if found {
            i.push(Obj::int(0))?;
            i.push(Obj::int(0))?;
        }
        i.push(Obj::bool(found))
    });
    it.reg("undefineresource", |i| {
        let cat = pop_name(i)?;
        let key = i.pop()?;
        let k = i.key_of(&key)?;
        if let Some(d) = i.resources.get(&cat) {
            d.0.borrow_mut().map.remove(&k);
        }
        Ok(())
    });
    it.reg("resourceforall", |_| unsupported("resourceforall"));

    // Files.
    it.reg("currentfile", |i| match i.current_file() {
        Some(f) => i.push(Obj::lit(Val::File(f))),
        None => {
            let f = Rc::new(std::cell::RefCell::new(crate::file::PsFile::mem(Vec::new())));
            i.push(Obj::lit(Val::File(f)))
        }
    });
    it.reg("filter", op_filter);
    it.reg("read", |i| {
        let f = pop_file(i)?;
        let b = i.read_bytes(&f, 1)?;
        match b.first() {
            Some(&c) => {
                i.push(Obj::int(c as i32))?;
                i.push(Obj::bool(true))
            }
            None => i.push(Obj::bool(false)),
        }
    });
    it.reg("readstring", |i| {
        let s = i.pop_str()?;
        let f = pop_file(i)?;
        let b = i.read_bytes(&f, s.len)?;
        s.data.borrow_mut()[s.off..s.off + b.len()].copy_from_slice(&b);
        i.push(Obj::lit(Val::Str(s.sub(0, b.len()))))?;
        i.push(Obj::bool(b.len() == s.len))
    });
    it.reg("readhexstring", |i| {
        let s = i.pop_str()?;
        let f = pop_file(i)?;
        let mut out = Vec::with_capacity(s.len);
        let mut half: Option<u8> = None;
        'outer: while out.len() < s.len {
            {
                let mut pf = f.borrow_mut();
                while pf.pos < pf.buf.len() && out.len() < s.len {
                    let c = pf.buf[pf.pos];
                    pf.pos += 1;
                    if let Some(d) = (c as char).to_digit(16) {
                        match half.take() {
                            Some(h) => out.push(h << 4 | d as u8),
                            None => half = Some(d as u8),
                        }
                    }
                }
                if out.len() >= s.len {
                    break 'outer;
                }
            }
            if !i.fill(&f)? && f.borrow().avail() == 0 {
                break;
            }
        }
        s.data.borrow_mut()[s.off..s.off + out.len()].copy_from_slice(&out);
        i.push(Obj::lit(Val::Str(s.sub(0, out.len()))))?;
        i.push(Obj::bool(out.len() == s.len))
    });
    it.reg("readline", |i| {
        let s = i.pop_str()?;
        let f = pop_file(i)?;
        let mut out = Vec::new();
        let mut ended = false;
        loop {
            let b = i.read_bytes(&f, 1)?;
            match b.first() {
                None => break,
                Some(b'\n') => {
                    ended = true;
                    break;
                }
                Some(b'\r') => {
                    ended = true;
                    let more = f.borrow().avail() > 0 || i.fill(&f)?;
                    if more {
                        let mut pf = f.borrow_mut();
                        if pf.buf[pf.pos] == b'\n' {
                            pf.pos += 1;
                        }
                    }
                    break;
                }
                Some(&c) => {
                    if out.len() >= s.len {
                        return err("rangecheck", "readline: string too short");
                    }
                    out.push(c)
                }
            }
        }
        s.data.borrow_mut()[s.off..s.off + out.len()].copy_from_slice(&out);
        i.push(Obj::lit(Val::Str(s.sub(0, out.len()))))?;
        i.push(Obj::bool(ended))
    });
    it.reg("closefile", |i| {
        let f = pop_file(i)?;
        // Closing a decoding filter leaves the file below it alone; closing
        // the program file ends the program.
        let mut pf = f.borrow_mut();
        let end = pf.buf.len();
        pf.pos = end;
        pf.eof = true;
        Ok(())
    });
    it.reg("flushfile", |i| {
        let f = pop_file(i)?;
        while i.fill(&f)? {
            let mut pf = f.borrow_mut();
            let end = pf.buf.len();
            pf.pos = end;
        }
        let mut pf = f.borrow_mut();
        let end = pf.buf.len();
        pf.pos = end;
        Ok(())
    });
    it.reg("bytesavailable", |i| {
        let f = pop_file(i)?;
        let n = f.borrow().avail();
        i.push(Obj::int(n as i32))
    });
    it.reg("file", |_| unsupported("file (opening files by name)"));
    it.reg("run", |_| unsupported("run"));
    it.reg("eexec", |_| unsupported("eexec (encrypted Type 1 font programs)"));
    for n in ["print", "=", "==", "flush"] {
        it.reg(n, |i| if i.names.get(i.current_op) == b"flush" { Ok(()) } else { i.pop().map(|_| ()) });
    }
    for n in ["stack", "pstack"] {
        it.reg(n, |_| Ok(()));
    }

    // Miscellaneous.
    it.reg("version", |i| {
        let s = i.new_str(b"3010".to_vec())?;
        i.push(s)
    });
    it.reg("product", |i| {
        let s = i.new_str(b"Docura PDF".to_vec())?;
        i.push(s)
    });
    it.reg("revision", |i| i.push(Obj::int(1)));
    it.reg("serialnumber", |i| i.push(Obj::int(0)));
    it.reg("realtime", |i| i.push(Obj::int(0)));
    it.reg("usertime", |i| i.push(Obj::int(0)));
    it.reg("vmstatus", |i| {
        i.push(Obj::int(0))?;
        i.push(Obj::int(0))?;
        i.push(Obj::int(i32::MAX))
    });
    it.reg("setglobal", |i| {
        let b = i.pop_bool()?;
        *i.global() = b;
        Ok(())
    });
    it.reg("currentglobal", |i| {
        let b = *i.global();
        i.push(Obj::bool(b))
    });
    it.reg("setpacking", |i| {
        let b = i.pop_bool()?;
        *i.packing() = b;
        Ok(())
    });
    it.reg("currentpacking", |i| {
        let b = *i.packing();
        i.push(Obj::bool(b))
    });
    for n in ["setuserparams", "setsystemparams", "setcacheparams", "setvmthreshold", "vmreclaim", "setcachelimit"] {
        it.reg(n, |i| i.pop().map(|_| ()));
    }
    for n in ["currentuserparams", "currentsystemparams"] {
        it.reg(n, |i| i.push(Obj::lit(Val::Dict(Dict::new(0)))));
    }
    it.reg("gcheck", |i| {
        i.pop()?;
        i.push(Obj::bool(false))
    });
    it.reg("handleerror", |_| Err(Flow::Stop));

    // The procedure set that CMap resources are written with.
    let cid = Dict::new(16);
    let before = it.systemdict.clone();
    it.systemdict = cid.clone();
    it.reg("begincmap", |_| Ok(()));
    it.reg("endcmap", |_| Ok(()));
    it.reg("usefont", |i| i.pop().map(|_| ()));
    it.reg("usecmap", |_| unsupported("usecmap"));
    for n in ["begincodespacerange", "begincidrange", "beginbfrange", "begincidchar", "beginbfchar", "beginnotdefrange", "beginnotdefchar"] {
        it.reg(n, |i| {
            i.pop_int()?;
            i.push(Obj::lit(Val::Mark))
        });
    }
    it.reg("endcodespacerange", |i| cmap_ranges(i, ".codespace"));
    it.reg("endcidrange", |i| cmap_ranges(i, ".cidrange"));
    it.reg("endbfrange", |i| cmap_ranges(i, ".bfrange"));
    it.reg("endcidchar", |i| cmap_ranges(i, ".cidchar"));
    it.reg("endbfchar", |i| cmap_ranges(i, ".bfchar"));
    it.reg("endnotdefrange", |i| cmap_ranges(i, ".notdef"));
    it.reg("endnotdefchar", |i| cmap_ranges(i, ".notdef"));
    it.systemdict = before;
    let procset = it.n("ProcSet");
    let cidinit = it.n("CIDInit");
    let ps = it.resources.entry(procset).or_insert_with(|| Dict::new(4)).clone();
    ps.put_name(cidinit, Obj::lit(Val::Dict(cid)));
}

/// Collect the operands down to the mark into an array under `key` of the
/// current dictionary (the CMap being defined), appending to earlier ones.
fn cmap_ranges(i: &mut Interp, key: &str) -> R {
    let n = to_mark(i)?;
    let at = i.o.len() - n;
    let mut v = i.o.split_off(at);
    i.o.pop();
    let d = i.d.last().unwrap().clone();
    let mut all = match i.dget(&d, key) {
        Some(Obj { v: Val::Arr(a), .. }) => a.to_vec(),
        _ => Vec::new(),
    };
    all.append(&mut v);
    let a = i.new_arr(all)?;
    i.dput(&d, key, a);
    Ok(())
}

fn frame(i: &mut Interp, f: Frame) -> R {
    if i.e.len() >= i.limits.max_exec_depth {
        return err("execstackoverflow", "");
    }
    i.e.push(f);
    Ok(())
}

pub fn to_mark(i: &Interp) -> R<usize> {
    match i.o.iter().rev().position(|o| matches!(o.v, Val::Mark)) {
        Some(n) => Ok(n),
        None => err("unmatchedmark", ""),
    }
}

pub fn pop_name(i: &mut Interp) -> R<Sym> {
    let o = i.pop()?;
    match &o.v {
        Val::Name(s) => Ok(*s),
        Val::Str(s) => {
            let b = s.to_vec();
            Ok(i.names.intern(&b))
        }
        _ => err("typecheck", "name expected"),
    }
}

pub fn pop_file(i: &mut Interp) -> R<FileRef> {
    match i.pop()?.v {
        Val::File(f) => Ok(f),
        _ => err("typecheck", "file expected"),
    }
}

fn index(k: &Obj, len: usize) -> R<usize> {
    match k.v {
        Val::Int(i) if i >= 0 && (i as usize) < len => Ok(i as usize),
        Val::Int(i) => err("rangecheck", format!("index {i} of {len}")),
        _ => err("typecheck", "index"),
    }
}

fn arith(i: &mut Interp, fi: fn(i32, i32) -> Option<i32>, fr: fn(f64, f64) -> f64) -> R {
    let b = i.pop()?;
    let a = i.pop()?;
    match (&a.v, &b.v) {
        (Val::Int(x), Val::Int(y)) => match fi(*x, *y) {
            Some(v) => i.push(Obj::int(v)),
            None => i.push_num(fr(*x as f64, *y as f64)),
        },
        _ => match (a.num(), b.num()) {
            (Some(x), Some(y)) => i.push_num(fr(x, y)),
            _ => err("typecheck", "number expected"),
        },
    }
}

fn unary(i: &mut Interp, fi: fn(i32) -> Option<i32>, fr: fn(f64) -> f64) -> R {
    let a = i.pop()?;
    match a.v {
        Val::Int(x) => match fi(x) {
            Some(v) => i.push(Obj::int(v)),
            None => i.push_num(fr(x as f64)),
        },
        Val::Real(x) => i.push_num(fr(x)),
        _ => err("typecheck", "number expected"),
    }
}

pub fn sin_deg(a: f64) -> f64 {
    let r = a.rem_euclid(360.0);
    // Exact at the quadrants, as programs test for it.
    if r == 0.0 || r == 180.0 {
        0.0
    } else if r == 90.0 {
        1.0
    } else if r == 270.0 {
        -1.0
    } else {
        a.to_radians().sin()
    }
}

pub fn cos_deg(a: f64) -> f64 {
    sin_deg(a + 90.0)
}

fn bytes_of(i: &Interp, o: &Obj) -> Option<Vec<u8>> {
    match &o.v {
        Val::Str(s) => Some(s.to_vec()),
        Val::Name(n) => Some(i.names.get(*n).to_vec()),
        _ => None,
    }
}

pub fn equal(i: &Interp, a: &Obj, b: &Obj) -> bool {
    if let (Some(x), Some(y)) = (a.num(), b.num()) {
        return x == y;
    }
    if let (Some(x), Some(y)) = (bytes_of(i, a), bytes_of(i, b)) {
        return x == y;
    }
    match (&a.v, &b.v) {
        (Val::Bool(x), Val::Bool(y)) => x == y,
        (Val::Null, Val::Null) | (Val::Mark, Val::Mark) => true,
        (Val::Op(x), Val::Op(y)) => x == y,
        (Val::Arr(x), Val::Arr(y)) => Rc::ptr_eq(&x.data, &y.data) && x.off == y.off && x.len == y.len,
        (Val::Dict(x), Val::Dict(y)) => x.same(y),
        (Val::File(x), Val::File(y)) => Rc::ptr_eq(x, y),
        (Val::Save(x), Val::Save(y)) => x == y,
        _ => false,
    }
}

fn compare(i: &mut Interp, f: fn(std::cmp::Ordering) -> bool) -> R {
    let b = i.pop()?;
    let a = i.pop()?;
    let ord = match (a.num(), b.num()) {
        (Some(x), Some(y)) => x.partial_cmp(&y),
        _ => match (&a.v, &b.v) {
            (Val::Str(x), Val::Str(y)) => Some(x.to_vec().cmp(&y.to_vec())),
            _ => return err("typecheck", "comparison"),
        },
    };
    i.push(Obj::bool(ord.is_some_and(f)))
}

fn logic(i: &mut Interp, fb: fn(bool, bool) -> bool, fi: fn(i32, i32) -> i32) -> R {
    let b = i.pop()?;
    let a = i.pop()?;
    match (a.v, b.v) {
        (Val::Bool(x), Val::Bool(y)) => i.push(Obj::bool(fb(x, y))),
        (Val::Int(x), Val::Int(y)) => i.push(Obj::int(fi(x, y))),
        _ => err("typecheck", "logic"),
    }
}

fn to_number(i: &mut Interp) -> R<f64> {
    let o = i.pop()?;
    match &o.v {
        Val::Int(v) => Ok(*v as f64),
        Val::Real(v) => Ok(*v),
        Val::Str(s) => {
            let b = s.to_vec();
            let t: Vec<u8> = b.iter().copied().filter(|c| !crate::scan::is_space(*c)).collect();
            match crate::scan::parse_number(&t) {
                Some(crate::scan::Tok::Int(v)) => Ok(v as f64),
                Some(crate::scan::Tok::Real(v)) => Ok(v),
                _ => err("typecheck", "not a number"),
            }
        }
        _ => err("typecheck", "number expected"),
    }
}

pub fn fmt_real(r: f64) -> String {
    if r.fract() == 0.0 && r.abs() < 1e15 {
        format!("{r:.1}")
    } else {
        let s = format!("{r}");
        if s.len() > 12 {
            let t = format!("{r:.6}");
            t.trim_end_matches('0').to_string()
        } else {
            s
        }
    }
}

/// `fill16Incr` of the Microsoft PostScript driver's prolog. It fills the
/// identity CIDMap of every font, 65536 entries, in a loop of some twenty
/// operators per entry: nine tenths of the work of a text job. A procedure
/// with exactly this body is replaced by an operator that does the same.
const FILL16: &str = "dup length 2 div 1 sub 0 1 3 -1 roll { 2 mul 3 copy 3 copy dup 2 div 4 -1 roll add cvi -8 bitshift put dup 1 add exch 2 div 4 -1 roll add cvi 255 and put pop } for pop pop";
const FILL16_LEN: usize = 15;

/// A procedure as text, for comparing it with a known one.
fn proc_text(i: &Interp, a: &Arr, depth: usize) -> String {
    let mut out = String::new();
    for o in a.to_vec() {
        if !out.is_empty() {
            out.push(' ');
        }
        match &o.v {
            Val::Arr(inner) if o.x && depth < 4 => {
                out.push_str("{ ");
                out.push_str(&proc_text(i, inner, depth + 1));
                out.push_str(" }");
            }
            Val::Name(n) if !o.x => {
                out.push('/');
                out.push_str(&i.names.text(*n));
            }
            _ => out.push_str(&String::from_utf8_lossy(&to_text(i, &o))),
        }
    }
    out
}

pub fn to_text(i: &Interp, o: &Obj) -> Vec<u8> {
    match &o.v {
        Val::Int(v) => v.to_string().into_bytes(),
        Val::Real(r) => fmt_real(*r).into_bytes(),
        Val::Bool(b) => b.to_string().into_bytes(),
        Val::Str(s) => s.to_vec(),
        Val::Name(n) => i.names.get(*n).to_vec(),
        Val::Op(ix) => i.names.get(i.ops[*ix as usize].0).to_vec(),
        _ => b"--nostringval--".to_vec(),
    }
}

fn op_copy(i: &mut Interp) -> R {
    let top = i.pop()?;
    match &top.v {
        Val::Int(n) => {
            if *n < 0 {
                return err("rangecheck", "copy");
            }
            let n = *n as usize;
            i.need(n)?;
            if i.o.len() + n > i.limits.max_operands {
                return err("stackoverflow", "copy");
            }
            let at = i.o.len() - n;
            let v = i.o[at..].to_vec();
            i.o.extend(v);
            Ok(())
        }
        Val::Arr(dst) => {
            let src = i.pop_arr()?;
            if src.len > dst.len {
                return err("rangecheck", "copy");
            }
            let items = src.to_vec();
            dst.data.borrow_mut()[dst.off..dst.off + items.len()].clone_from_slice(&items);
            i.push(Obj { v: Val::Arr(dst.sub(0, items.len())), x: top.x })
        }
        Val::Str(dst) => {
            let src = i.pop_str()?;
            if src.len > dst.len {
                return err("rangecheck", "copy");
            }
            let b = src.to_vec();
            dst.data.borrow_mut()[dst.off..dst.off + b.len()].copy_from_slice(&b);
            i.push(Obj { v: Val::Str(dst.sub(0, b.len())), x: top.x })
        }
        Val::Dict(dst) => {
            let src = i.pop_dict()?;
            if !src.same(dst) {
                let items: Vec<(Key, (Obj, Obj))> = src.0.borrow().map.iter().map(|(k, v)| (*k, v.clone())).collect();
                i.charge(items.len() * 48)?;
                let mut d = dst.0.borrow_mut();
                for (k, v) in items {
                    d.map.insert(k, v);
                }
            }
            i.push(top.clone())
        }
        _ => err("typecheck", "copy"),
    }
}

/// Replace executable operator names in a procedure by the operators.
fn bind(i: &Interp, a: &Arr, depth: usize) {
    if depth > 64 {
        return;
    }
    let mut data = a.data.borrow_mut();
    for o in data[a.off..a.off + a.len].iter_mut() {
        match &o.v {
            Val::Name(s) if o.x => {
                if let Some(v) = i.lookup_opt(*s) {
                    if let Val::Op(_) = v.v {
                        *o = v;
                    }
                }
            }
            Val::Arr(inner) if o.x && !Rc::ptr_eq(&inner.data, &a.data) => {
                let inner = inner.clone();
                bind(i, &inner, depth + 1);
            }
            _ => {}
        }
    }
}

fn op_filter(i: &mut Interp) -> R {
    let name = pop_name(i)?;
    let name = i.names.text(name);
    // Optional parameter dictionary below the name.
    let mut params: Option<Dict> = None;
    let takes_dict = matches!(name.as_str(), "FlateDecode" | "LZWDecode" | "DCTDecode" | "SubFileDecode" | "CCITTFaxDecode");
    if takes_dict {
        if let Val::Dict(_) = i.peek(0)?.v {
            params = Some(i.pop_dict()?);
        }
    }
    if name == "SubFileDecode" && params.is_none() {
        // count string
        let s = i.pop_str()?;
        let n = i.pop_int()?;
        if n != 0 || s.len != 0 {
            return unsupported("SubFileDecode with a count or end marker");
        }
    }
    let src = i.pop()?;
    let under = match &src.v {
        Val::File(f) => Under::File(f.clone()),
        Val::Str(s) => Under::Str(Some(s.clone())),
        Val::Arr(_) if src.x => Under::Proc(src.clone()),
        _ => return err("typecheck", "filter source"),
    };
    let pnum = |i: &mut Interp, k: &str, default: f64| -> f64 { params.as_ref().and_then(|d| i.dget_num(d, k)).unwrap_or(default) };
    let mut pred = None;
    let dec = match name.as_str() {
        "ASCII85Decode" => Dec::A85(A85::default()),
        "ASCIIHexDecode" => Dec::Hex(None),
        "FlateDecode" | "LZWDecode" => {
            let p = pnum(i, "Predictor", 1.0) as u32;
            if p > 1 {
                let (colors, bpc, cols) = (pnum(i, "Colors", 1.0) as usize, pnum(i, "BitsPerComponent", 8.0) as usize, pnum(i, "Columns", 1.0) as usize);
                if !(p == 2 || (10..=15).contains(&p)) || colors == 0 || colors > 32 || !matches!(bpc, 1 | 2 | 4 | 8 | 16) || cols == 0 || cols > 1 << 24 {
                    return err("rangecheck", "predictor parameters");
                }
                pred = Some(Predictor::new(p, colors, bpc, cols));
            }
            if name == "FlateDecode" {
                Dec::Flate(Box::new(flate2::Decompress::new(true)))
            } else {
                Dec::Lzw(Box::new(Lzw::new(pnum(i, "EarlyChange", 1.0) != 0.0)))
            }
        }
        "DCTDecode" => Dec::Dct(Default::default()),
        "RunLengthDecode" => Dec::RunLength(RunLength::default()),
        "SubFileDecode" | "NullEncode" => Dec::Plain,
        other => return unsupported(format!("filter {other}")),
    };
    let f = i.new_filter(dec, under, pred);
    i.push(Obj::lit(Val::File(f)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> Interp {
        let mut it = Interp::new(&crate::Options::default(), src.len());
        if let Err(f) = it.run_program(src.as_bytes().to_vec()) {
            match f {
                Flow::Err(n, d) => panic!("{n}: {d}"),
                Flow::Fatal(e) => panic!("{e}"),
                _ => panic!("program stopped"),
            }
        }
        it
    }

    fn top_str(it: &Interp, n: usize) -> Vec<u8> {
        match &it.o[it.o.len() - 1 - n].v {
            Val::Str(s) => s.to_vec(),
            _ => panic!("string expected"),
        }
    }

    #[test]
    fn the_native_fill16incr_does_what_the_procedure_does() {
        let body = "{dup length 2 div 1 sub 0 1 3 -1 roll {2 mul 3 copy 3 copy dup 2 div 4 -1 roll add cvi -8 bitshift put dup 1 add exch 2 div 4 -1 roll add cvi 255 and put pop}for pop pop}";
        // Under another name the procedure is interpreted.
        let src = format!("/slow {body} bind def /fill16Incr {body} bind def /a 600 string def /b 600 string def /c 7 string def /d 7 string def 250 a slow 250 b fill16Incr 65000 c slow 65000 d fill16Incr /fill16Incr load xcheck a b c d");
        let it = run(&src);
        assert_eq!(top_str(&it, 3), top_str(&it, 2));
        assert_eq!(top_str(&it, 1), top_str(&it, 0));
        assert_eq!(&top_str(&it, 2)[..4], [0, 250, 0, 251]);
        assert_eq!(it.o.len(), 5, "both leave nothing on the stack");
        // The replaced procedure is an operator, the other one still a procedure.
        let slow = it.n_lookup("slow").unwrap();
        assert!(matches!(slow.v, Val::Arr(_)));
        let fast = it.n_lookup("fill16Incr").unwrap();
        assert!(matches!(fast.v, Val::Op(_)));
    }

    #[test]
    fn a_different_fill16incr_stays_a_procedure() {
        let it = run("/fill16Incr {pop pop} bind def /fill16Incr load");
        assert!(matches!(it.o.last().unwrap().v, Val::Arr(_)));
    }
}
