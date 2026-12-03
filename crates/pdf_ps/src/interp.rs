//! The virtual machine: stacks, execution, error handling, limits.
//!
//! Execution never recurses in Rust for PostScript-level nesting: procedures,
//! loops and `stopped` contexts are frames on an explicit execution stack.
//! Only operators that must call back into PostScript and need the result
//! right away (a filter reading from a procedure, `cshow`, a pattern's
//! PaintProc, a Type 3 glyph) run a nested loop, and that nesting is limited.

use std::collections::HashMap;
use std::time::Instant;

use crate::file::{Filter, PsFile, Src, Under};
use crate::gfx::Gfx;
use crate::obj::*;
use crate::scan::{scan, Tok};
use crate::{Limits, Options, PsError};

/// Why an operator did not complete.
pub enum Flow {
    /// A PostScript error (`typecheck`, `undefined` …); `stopped` catches it.
    Err(&'static str, String),
    Stop,
    Exit,
    Quit,
    /// Not catchable by the program: unsupported feature, limit exceeded.
    Fatal(PsError),
}

pub type R<T = ()> = Result<T, Flow>;

pub fn err<T>(name: &'static str, detail: impl Into<String>) -> R<T> {
    Err(Flow::Err(name, detail.into()))
}

pub fn unsupported<T>(what: impl Into<String>) -> R<T> {
    Err(Flow::Fatal(PsError::Unsupported(what.into())))
}

pub enum Frame {
    Proc(Arr, usize),
    File(FileRef),
    For { cur: f64, inc: f64, lim: f64, int: bool, proc: Obj },
    Repeat { n: i32, proc: Obj },
    Loop { proc: Obj },
    ForallArr { arr: Arr, i: usize, proc: Obj },
    ForallStr { s: Str, i: usize, proc: Obj },
    ForallDict { items: Vec<(Obj, Obj)>, i: usize, proc: Obj },
    Stopped,
}

pub type OpFn = fn(&mut Interp) -> R;

pub struct Interp {
    pub names: Names,
    pub ops: Vec<(Sym, OpFn)>,
    pub o: Vec<Obj>,
    pub d: Vec<Dict>,
    pub e: Vec<Frame>,
    pub systemdict: Dict,
    pub globaldict: Dict,
    pub userdict: Dict,
    pub errordict: Dict,
    pub dollar_error: Dict,
    pub fontdir: Dict,
    pub resources: HashMap<Sym, Dict>,
    pub g: Gfx,
    pub limits: Limits,
    pub opts: Options,
    steps: u64,
    started: Instant,
    alloc: u64,
    alloc_max: u64,
    nested: u32,
    rand: u32,
    packing: bool,
    global: bool,
    /// `%%Title:` of the job.
    pub title: Option<String>,
    /// Font names announced in comments (`%Creating CID Keyed Font: F0 => Arial`).
    pub font_hints: HashMap<Vec<u8>, String>,
    pub warnings: Vec<String>,
    /// Name of the operator being executed, for error messages.
    pub current_op: Sym,
}

impl Interp {
    pub fn new(opts: &Options, input_len: usize) -> Interp {
        let limits = opts.limits.clone();
        let alloc_max = limits.max_alloc.max(input_len as u64 * 16);
        let mut it = Interp {
            names: Names::default(),
            ops: Vec::new(),
            o: Vec::new(),
            d: Vec::new(),
            e: Vec::new(),
            systemdict: Dict::new(512),
            globaldict: Dict::new(64),
            userdict: Dict::new(256),
            errordict: Dict::new(32),
            dollar_error: Dict::new(16),
            fontdir: Dict::new(64),
            resources: HashMap::new(),
            g: Gfx::new(),
            limits,
            opts: opts.clone(),
            steps: 0,
            started: Instant::now(),
            alloc: 0,
            alloc_max,
            nested: 0,
            rand: 1,
            packing: false,
            global: false,
            title: None,
            font_hints: HashMap::new(),
            warnings: Vec::new(),
            current_op: 0,
        };
        it.d = vec![it.systemdict.clone(), it.globaldict.clone(), it.userdict.clone()];
        crate::ops::register(&mut it);
        crate::gfx::register(&mut it);
        crate::text::register(&mut it);
        crate::image::register(&mut it);
        let sd = it.systemdict.clone();
        for (k, v) in [("systemdict", it.systemdict.clone()), ("globaldict", it.globaldict.clone()), ("userdict", it.userdict.clone()), ("errordict", it.errordict.clone()), ("$error", it.dollar_error.clone()), ("statusdict", Dict::new(16)), ("FontDirectory", it.fontdir.clone()), ("GlobalFontDirectory", it.fontdir.clone())] {
            let s = it.n(k);
            sd.put_name(s, Obj::lit(Val::Dict(v)));
        }
        for (k, v) in [("true", Obj::bool(true)), ("false", Obj::bool(false)), ("null", Obj::null()), ("languagelevel", Obj::int(3))] {
            let s = it.n(k);
            sd.put_name(s, v);
        }
        let s = it.n("=string");
        sd.put_name(s, Obj::lit(Val::Str(Str::new(vec![0; 256]))));
        let s = it.n("newerror");
        it.dollar_error.put_name(s, Obj::bool(false));
        it
    }

    pub fn n(&mut self, s: &str) -> Sym {
        self.names.intern(s.as_bytes())
    }

    pub fn reg(&mut self, name: &str, f: OpFn) {
        let s = self.n(name);
        let idx = self.ops.len() as u16;
        self.ops.push((s, f));
        self.systemdict.put_name(s, Obj::exec(Val::Op(idx)));
    }

    // --- limits ---------------------------------------------------------

    fn tick(&mut self) -> R {
        self.steps += 1;
        if self.steps & 0x3FFF == 0 {
            if self.steps > self.limits.max_steps {
                return Err(Flow::Fatal(PsError::Limit(format!("more than {} execution steps", self.limits.max_steps))));
            }
            if self.started.elapsed() > self.limits.max_time {
                return Err(Flow::Fatal(PsError::Limit(format!("run time over {} s", self.limits.max_time.as_secs()))));
            }
        }
        Ok(())
    }

    /// Account for `bytes` of new composite data.
    pub fn charge(&mut self, bytes: usize) -> R {
        self.alloc += bytes as u64;
        if self.alloc > self.alloc_max {
            return Err(Flow::Fatal(PsError::Limit(format!("more than {} MiB of data created", self.alloc_max >> 20))));
        }
        Ok(())
    }

    // --- operand stack --------------------------------------------------

    pub fn push(&mut self, o: Obj) -> R {
        if self.o.len() >= self.limits.max_operands {
            return err("stackoverflow", "operand stack");
        }
        self.o.push(o);
        Ok(())
    }
    pub fn pop(&mut self) -> R<Obj> {
        self.o.pop().ok_or(Flow::Err("stackunderflow", String::new()))
    }
    pub fn peek(&self, n: usize) -> R<&Obj> {
        let len = self.o.len();
        if n >= len {
            return err("stackunderflow", "");
        }
        Ok(&self.o[len - 1 - n])
    }
    pub fn need(&self, n: usize) -> R {
        if self.o.len() < n {
            return err("stackunderflow", "");
        }
        Ok(())
    }
    pub fn pop_num(&mut self) -> R<f64> {
        let o = self.pop()?;
        match o.num() {
            Some(n) => Ok(n),
            None => {
                let t = o.type_name();
                self.o.push(o);
                err("typecheck", format!("number expected, got {t}"))
            }
        }
    }
    pub fn pop_int(&mut self) -> R<i32> {
        let o = self.pop()?;
        match o.v {
            Val::Int(i) => Ok(i),
            // Programs written for other interpreters pass whole reals.
            Val::Real(r) if r.fract() == 0.0 && r.abs() < 2e9 => Ok(r as i32),
            _ => {
                let t = o.type_name();
                self.o.push(o);
                err("typecheck", format!("integer expected, got {t}"))
            }
        }
    }
    pub fn pop_usize(&mut self) -> R<usize> {
        let i = self.pop_int()?;
        if i < 0 {
            return err("rangecheck", format!("{i}"));
        }
        Ok(i as usize)
    }
    pub fn pop_bool(&mut self) -> R<bool> {
        match self.pop()?.v {
            Val::Bool(b) => Ok(b),
            _ => err("typecheck", "boolean expected"),
        }
    }
    pub fn pop_arr(&mut self) -> R<Arr> {
        match self.pop()?.v {
            Val::Arr(a) => Ok(a),
            _ => err("typecheck", "array expected"),
        }
    }
    pub fn pop_dict(&mut self) -> R<Dict> {
        match self.pop()?.v {
            Val::Dict(d) => Ok(d),
            _ => err("typecheck", "dictionary expected"),
        }
    }
    pub fn pop_str(&mut self) -> R<Str> {
        match self.pop()?.v {
            Val::Str(s) => Ok(s),
            _ => err("typecheck", "string expected"),
        }
    }
    pub fn pop_proc(&mut self) -> R<Obj> {
        let o = self.pop()?;
        match o.v {
            Val::Arr(_) => Ok(o),
            _ => err("typecheck", "procedure expected"),
        }
    }
    pub fn pop_nums(&mut self, n: usize) -> R<Vec<f64>> {
        self.need(n)?;
        let at = self.o.len() - n;
        let v: Option<Vec<f64>> = self.o[at..].iter().map(Obj::num).collect();
        match v {
            Some(v) => {
                self.o.truncate(at);
                Ok(v)
            }
            None => err("typecheck", "number expected"),
        }
    }
    pub fn push_num(&mut self, v: f64) -> R {
        self.push(Obj::real(v))
    }
    pub fn new_str(&mut self, b: Vec<u8>) -> R<Obj> {
        self.charge(b.len() + 16)?;
        Ok(Obj::lit(Val::Str(Str::new(b))))
    }
    pub fn new_arr(&mut self, v: Vec<Obj>) -> R<Obj> {
        self.charge(v.len() * 24 + 16)?;
        Ok(Obj::lit(Val::Arr(Arr::new(v))))
    }
    pub fn name_obj(&mut self, s: &str) -> Obj {
        Obj::name(self.n(s))
    }

    // --- dictionaries ---------------------------------------------------

    pub fn key_of(&mut self, o: &Obj) -> R<Key> {
        Ok(match &o.v {
            Val::Name(s) => Key::Name(*s),
            Val::Str(s) => {
                let b = s.to_vec();
                Key::Name(self.names.intern(&b))
            }
            Val::Int(i) => Key::Int(*i),
            Val::Real(r) => {
                if r.fract() == 0.0 && r.abs() < 2e9 {
                    Key::Int(*r as i32)
                } else {
                    Key::Real(r.to_bits())
                }
            }
            Val::Bool(b) => Key::Bool(*b),
            Val::Null => return err("typecheck", "null as dictionary key"),
            Val::Arr(a) => Key::Ptr(std::rc::Rc::as_ptr(&a.data) as usize + a.off),
            Val::Dict(d) => Key::Ptr(d.ptr()),
            Val::File(f) => Key::Ptr(std::rc::Rc::as_ptr(f) as *const u8 as usize),
            Val::Op(i) => Key::Ptr(*i as usize),
            Val::Mark | Val::Save(_) => Key::Null,
        })
    }

    pub fn lookup_opt(&self, s: Sym) -> Option<Obj> {
        let k = Key::Name(s);
        self.d.iter().rev().find_map(|d| d.get(k))
    }

    /// The value of a name, when both the name and a definition exist.
    #[cfg(test)]
    pub fn n_lookup(&self, name: &str) -> Option<Obj> {
        self.lookup_opt(self.names.lookup(name.as_bytes())?)
    }

    pub fn lookup(&self, s: Sym) -> R<Obj> {
        self.lookup_opt(s).ok_or_else(|| Flow::Err("undefined", self.names.text(s)))
    }

    pub fn dict_put(&mut self, d: &Dict, key: Obj, v: Obj) -> R {
        let k = self.key_of(&key)?;
        let key = match (&key.v, k) {
            (Val::Str(_), Key::Name(s)) => Obj::name(s),
            _ => key,
        };
        if d.get(k).is_none() {
            self.charge(48)?;
        }
        d.put(k, key, v);
        Ok(())
    }

    /// `d /name get` for internal use.
    pub fn dget(&mut self, d: &Dict, name: &str) -> Option<Obj> {
        let s = self.names.lookup(name.as_bytes())?;
        d.name(s)
    }
    pub fn dget_num(&mut self, d: &Dict, name: &str) -> Option<f64> {
        self.dget(d, name)?.num()
    }
    pub fn dput(&mut self, d: &Dict, name: &str, v: Obj) {
        let s = self.n(name);
        d.put_name(s, v);
    }

    // --- execution ------------------------------------------------------

    fn push_frame(&mut self, f: Frame) -> R {
        if self.e.len() >= self.limits.max_exec_depth {
            return err("execstackoverflow", "");
        }
        self.e.push(f);
        Ok(())
    }

    /// Execute an object as `exec` does.
    pub fn execute(&mut self, mut obj: Obj) -> R {
        loop {
            if !obj.x {
                return self.push(obj);
            }
            match obj.v {
                Val::Arr(a) => return self.push_frame(Frame::Proc(a, 0)),
                Val::Name(s) => {
                    obj = self.lookup(s)?;
                    if let Val::Arr(_) | Val::Name(_) | Val::Op(_) | Val::Str(_) | Val::File(_) | Val::Null = obj.v {
                        continue;
                    }
                    return self.push(obj);
                }
                Val::Op(i) => {
                    let (name, f) = self.ops[i as usize];
                    self.current_op = name;
                    return f(self);
                }
                Val::Str(s) => {
                    let f = std::rc::Rc::new(std::cell::RefCell::new(PsFile::mem(s.to_vec())));
                    return self.push_frame(Frame::File(f));
                }
                Val::File(f) => return self.push_frame(Frame::File(f)),
                Val::Null => return Ok(()),
                _ => return self.push(obj),
            }
        }
    }

    /// Execute an object met in a procedure body or read from a file:
    /// procedures are pushed, not run.
    fn exec_element(&mut self, obj: Obj) -> R {
        if obj.x {
            match obj.v {
                Val::Name(_) | Val::Op(_) | Val::File(_) | Val::Null => self.execute(obj),
                _ => self.push(obj),
            }
        } else {
            self.push(obj)
        }
    }

    fn step(&mut self) -> R {
        self.tick()?;
        let top = self.e.len() - 1;
        match &mut self.e[top] {
            Frame::Proc(arr, i) => {
                if *i >= arr.len {
                    self.e.pop();
                    return Ok(());
                }
                let obj = arr.get(*i);
                *i += 1;
                if *i >= arr.len {
                    // Tail call: do not let the frame pile up.
                    self.e.pop();
                }
                self.exec_element(obj)
            }
            Frame::File(f) => {
                let f = f.clone();
                match self.read_token(&f)? {
                    Some(obj) => self.exec_element(obj),
                    None => {
                        // The frame may have moved if the token read ran code.
                        if matches!(self.e.last(), Some(Frame::File(g)) if std::rc::Rc::ptr_eq(g, &f)) {
                            self.e.pop();
                        }
                        Ok(())
                    }
                }
            }
            Frame::For { cur, inc, lim, int, proc } => {
                let done = if *inc >= 0.0 { *cur > *lim } else { *cur < *lim };
                if done {
                    self.e.pop();
                    return Ok(());
                }
                let v = if *int { Obj::int(*cur as i32) } else { Obj::real(*cur) };
                *cur += *inc;
                let p = proc.clone();
                self.push(v)?;
                self.execute(p)
            }
            Frame::Repeat { n, proc } => {
                if *n <= 0 {
                    self.e.pop();
                    return Ok(());
                }
                *n -= 1;
                let p = proc.clone();
                self.execute(p)
            }
            Frame::Loop { proc } => {
                let p = proc.clone();
                self.execute(p)
            }
            Frame::ForallArr { arr, i, proc } => {
                if *i >= arr.len {
                    self.e.pop();
                    return Ok(());
                }
                let v = arr.get(*i);
                *i += 1;
                let p = proc.clone();
                self.push(v)?;
                self.execute(p)
            }
            Frame::ForallStr { s, i, proc } => {
                if *i >= s.len {
                    self.e.pop();
                    return Ok(());
                }
                let v = s.get(*i);
                *i += 1;
                let p = proc.clone();
                self.push(Obj::int(v as i32))?;
                self.execute(p)
            }
            Frame::ForallDict { items, i, proc } => {
                if *i >= items.len() {
                    self.e.pop();
                    return Ok(());
                }
                let (k, v) = items[*i].clone();
                *i += 1;
                let p = proc.clone();
                self.push(k)?;
                self.push(v)?;
                self.execute(p)
            }
            Frame::Stopped => {
                self.e.pop();
                self.push(Obj::bool(false))
            }
        }
    }

    /// Run until the execution stack is back at `base`.
    pub fn run(&mut self, base: usize) -> R {
        while self.e.len() > base {
            if let Err(flow) = self.step() {
                self.unwind(flow, base)?;
            }
        }
        Ok(())
    }

    fn unwind(&mut self, flow: Flow, base: usize) -> R {
        match flow {
            Flow::Exit => {
                while self.e.len() > base {
                    match self.e.pop().unwrap() {
                        Frame::For { .. } | Frame::Repeat { .. } | Frame::Loop { .. } | Frame::ForallArr { .. } | Frame::ForallStr { .. } | Frame::ForallDict { .. } => return Ok(()),
                        Frame::Stopped => {
                            self.e.push(Frame::Stopped);
                            return self.unwind(Flow::Err("invalidexit", String::new()), base);
                        }
                        _ => {}
                    }
                }
                Err(Flow::Exit)
            }
            Flow::Stop | Flow::Err(..) => {
                if let Flow::Err(name, detail) = &flow {
                    self.record_error(name, detail);
                }
                while self.e.len() > base {
                    if let Frame::Stopped = self.e.pop().unwrap() {
                        self.o.push(Obj::bool(true));
                        return Ok(());
                    }
                }
                Err(flow)
            }
            other => {
                self.e.truncate(base);
                Err(other)
            }
        }
    }

    fn record_error(&mut self, name: &'static str, _detail: &str) {
        let de = self.dollar_error.clone();
        let e = self.name_obj(name);
        self.dput(&de, "errorname", e);
        let cmd = Obj::name(self.current_op);
        self.dput(&de, "command", cmd);
        self.dput(&de, "newerror", Obj::bool(true));
    }

    /// Run a whole program.
    pub fn run_program(&mut self, bytes: Vec<u8>) -> R {
        let f = std::rc::Rc::new(std::cell::RefCell::new(PsFile::mem(bytes)));
        self.e.push(Frame::File(f));
        self.run(0)
    }

    /// Call a procedure (or any object) and return when it is done.
    pub fn call(&mut self, proc: &Obj) -> R {
        if self.nested >= self.limits.max_nested_calls {
            return Err(Flow::Fatal(PsError::Limit("procedures called from operators nest too deeply".into())));
        }
        self.nested += 1;
        let base = self.e.len();
        let r = match self.execute(proc.clone()) {
            Ok(()) => self.run(base),
            Err(f) => self.unwind(f, base).and_then(|_| self.run(base)),
        };
        self.nested -= 1;
        r
    }

    // --- reading --------------------------------------------------------

    fn on_comment(&mut self, c: &[u8]) {
        if let Some(t) = c.strip_prefix(b"%Title:") {
            if self.title.is_none() {
                let t = String::from_utf8_lossy(t).trim().to_string();
                let t = t.strip_prefix('(').and_then(|s| s.strip_suffix(')')).map(str::to_string).unwrap_or(t);
                if !t.is_empty() {
                    self.title = Some(t);
                }
            }
        } else if let Some(t) = c.strip_prefix(b"Creating CID Keyed Font:") {
            // "F0 => Arial"
            let t = String::from_utf8_lossy(t).to_string();
            if let Some((ps, real)) = t.split_once("=>") {
                self.font_hints.insert(ps.trim().as_bytes().to_vec(), real.trim().to_string());
            }
        }
    }

    /// Next object of a file; procedures `{…}` come as one object.
    pub fn read_token(&mut self, f: &FileRef) -> R<Option<Obj>> {
        let mut stack: Vec<Vec<Obj>> = Vec::new();
        loop {
            let mut comments: Vec<Vec<u8>> = Vec::new();
            let tok = {
                let mut pf = f.borrow_mut();
                let pf = &mut *pf;
                let mut pos = pf.pos;
                let t = scan(&pf.buf, &mut pos, pf.eof, &mut |c| {
                    if c.starts_with(b"%Title:") || c.starts_with(b"Creating CID") {
                        comments.push(c.to_vec())
                    }
                });
                pf.pos = pos;
                t
            };
            for c in comments {
                self.on_comment(&c);
            }
            let tok = tok.map_err(|m| Flow::Err("syntaxerror", m))?;
            let obj = match tok {
                Tok::More => {
                    self.fill(f)?;
                    continue;
                }
                Tok::Eof => {
                    if stack.is_empty() {
                        return Ok(None);
                    }
                    return err("syntaxerror", "unclosed procedure");
                }
                Tok::ProcOpen => {
                    if stack.len() >= 100 {
                        return err("syntaxerror", "procedures nested too deeply");
                    }
                    stack.push(Vec::new());
                    continue;
                }
                Tok::ProcClose => {
                    let Some(v) = stack.pop() else { return err("syntaxerror", "unexpected }") };
                    self.charge(v.len() * 24 + 16)?;
                    Obj::exec(Val::Arr(Arr::new(v)))
                }
                Tok::Int(i) => Obj::int(i),
                Tok::Real(r) => Obj::real(r),
                Tok::Str(s) => self.new_str(s)?,
                Tok::Name { name, lit, imm } => {
                    let s = self.names.intern(&name);
                    if imm {
                        self.lookup(s)?
                    } else if lit {
                        Obj::name(s)
                    } else {
                        Obj::exec(Val::Name(s))
                    }
                }
            };
            match stack.last_mut() {
                Some(t) => t.push(obj),
                None => return Ok(Some(obj)),
            }
        }
    }

    /// Make more bytes readable in `f`. `false`: there are none (end of file).
    pub fn fill(&mut self, f: &FileRef) -> R<bool> {
        {
            let mut pf = f.borrow_mut();
            if pf.eof {
                return Ok(false);
            }
            if matches!(pf.src, Src::Mem) {
                pf.eof = true;
                return Ok(false);
            }
            if pf.pos > 0 && pf.pos == pf.buf.len() {
                pf.buf.clear();
                pf.pos = 0;
            } else if pf.pos > 1 << 16 {
                let p = pf.pos;
                pf.buf.drain(..p);
                pf.pos = 0;
            }
        }
        enum U {
            File(FileRef),
            Proc(Obj),
            Str,
        }
        let ioerr = |m: String| -> Flow {
            if let Some(rest) = m.strip_prefix("unsupported: ") {
                Flow::Fatal(PsError::Unsupported(rest.to_string()))
            } else {
                Flow::Err("ioerror", m)
            }
        };
        loop {
            self.tick()?;
            let under = {
                let pf = f.borrow();
                let Src::Filter(fl) = &pf.src else { unreachable!() };
                match &fl.under {
                    Under::File(u) => U::File(u.clone()),
                    Under::Proc(p) => U::Proc(p.clone()),
                    Under::Str(_) => U::Str,
                }
            };
            let mut out = Vec::new();
            let (used, done, input_gone);
            match under {
                U::File(u) => {
                    if std::rc::Rc::ptr_eq(&u, f) {
                        return err("ioerror", "filter reads from itself");
                    }
                    let (avail, ueof) = {
                        let ub = u.borrow();
                        (ub.avail(), ub.eof)
                    };
                    if avail == 0 && !ueof {
                        self.fill(&u)?;
                        continue;
                    }
                    let mut pf = f.borrow_mut();
                    let Src::Filter(fl) = &mut pf.src else { unreachable!() };
                    let mut ub = u.borrow_mut();
                    let (n, d) = fl.dec.step(&ub.buf[ub.pos..], &mut out, ub.eof).map_err(ioerr)?;
                    ub.pos += n;
                    used = n;
                    done = d;
                    input_gone = ub.eof && ub.avail() == 0;
                }
                U::Proc(p) => {
                    let need = {
                        let pf = f.borrow();
                        let Src::Filter(fl) = &pf.src else { unreachable!() };
                        fl.pending.is_empty() && !fl.under_eof
                    };
                    if need {
                        self.call(&p)?;
                        let s = self.pop_str()?;
                        let mut pf = f.borrow_mut();
                        let Src::Filter(fl) = &mut pf.src else { unreachable!() };
                        if s.len == 0 {
                            fl.under_eof = true;
                        } else {
                            s.with(|b| fl.pending.extend_from_slice(b));
                        }
                    }
                    let mut pf = f.borrow_mut();
                    let Src::Filter(fl) = &mut pf.src else { unreachable!() };
                    let (n, d) = fl.dec.step(&fl.pending, &mut out, fl.under_eof).map_err(ioerr)?;
                    fl.pending.drain(..n);
                    used = n;
                    done = d;
                    input_gone = fl.under_eof && fl.pending.is_empty();
                }
                U::Str => {
                    let mut pf = f.borrow_mut();
                    let Src::Filter(fl) = &mut pf.src else { unreachable!() };
                    if let Under::Str(s) = &mut fl.under {
                        if let Some(s) = s.take() {
                            s.with(|b| fl.pending.extend_from_slice(b));
                        }
                    }
                    fl.under_eof = true;
                    let (n, d) = fl.dec.step(&fl.pending, &mut out, true).map_err(ioerr)?;
                    fl.pending.drain(..n);
                    used = n;
                    done = d;
                    input_gone = fl.pending.is_empty();
                }
            }
            self.charge(out.len())?;
            let mut pf = f.borrow_mut();
            let pf = &mut *pf;
            let Src::Filter(fl) = &mut pf.src else { unreachable!() };
            let before = pf.buf.len();
            match &mut fl.pred {
                Some(p) => p.feed(&out, &mut pf.buf).map_err(ioerr)?,
                None => pf.buf.extend_from_slice(&out),
            }
            let produced = pf.buf.len() > before;
            if done || (input_gone && used == 0 && out.is_empty()) || (input_gone && !produced && out.is_empty()) {
                pf.eof = true;
                return Ok(produced);
            }
            if produced {
                return Ok(true);
            }
        }
    }

    /// Read exactly `n` decoded bytes (fewer at end of file).
    pub fn read_bytes(&mut self, f: &FileRef, n: usize) -> R<Vec<u8>> {
        let mut out = Vec::with_capacity(n.min(1 << 24));
        loop {
            {
                let mut pf = f.borrow_mut();
                let take = (n - out.len()).min(pf.avail());
                let p = pf.pos;
                out.extend_from_slice(&pf.buf[p..p + take]);
                pf.pos += take;
            }
            if out.len() >= n || !self.fill(f)? && f.borrow().avail() == 0 {
                return Ok(out);
            }
        }
    }

    pub fn new_filter(&mut self, dec: crate::file::Dec, under: Under, pred: Option<crate::file::Predictor>) -> FileRef {
        std::rc::Rc::new(std::cell::RefCell::new(PsFile { buf: Vec::new(), pos: 0, eof: false, src: Src::Filter(Box::new(Filter { dec, under, pending: Vec::new(), under_eof: false, pred })) }))
    }

    /// The file being executed, innermost first.
    pub fn current_file(&self) -> Option<FileRef> {
        self.e.iter().rev().find_map(|f| match f {
            Frame::File(f) => Some(f.clone()),
            _ => None,
        })
    }

    pub fn rand(&mut self) -> i32 {
        self.rand = self.rand.wrapping_mul(1103515245).wrapping_add(12345);
        (self.rand >> 1) as i32
    }
    pub fn srand(&mut self, s: u32) {
        self.rand = s;
    }
    pub fn rrand(&self) -> i32 {
        self.rand as i32
    }
    pub fn packing(&mut self) -> &mut bool {
        &mut self.packing
    }
    pub fn global(&mut self) -> &mut bool {
        &mut self.global
    }
    pub fn warn(&mut self, w: impl Into<String>) {
        let w = w.into();
        if self.warnings.len() < 50 && !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }
}
