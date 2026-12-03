//! PostScript objects.
//!
//! Composite objects (strings, arrays, dictionaries, files) share their
//! storage, as the language requires: `dup` of an array gives a second
//! reference to the same elements, `getinterval` a window into them.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use crate::file::PsFile;

/// An interned name.
pub type Sym = u32;

#[derive(Clone)]
pub enum Val {
    Null,
    Mark,
    Bool(bool),
    Int(i32),
    Real(f64),
    Name(Sym),
    /// Index into the operator table.
    Op(u16),
    Str(Str),
    Arr(Arr),
    Dict(Dict),
    File(FileRef),
    /// A `save` object: index into the interpreter's save levels.
    Save(u32),
}

/// A value with its executable attribute.
#[derive(Clone)]
pub struct Obj {
    pub v: Val,
    pub x: bool,
}

impl Obj {
    pub fn lit(v: Val) -> Obj {
        Obj { v, x: false }
    }
    pub fn exec(v: Val) -> Obj {
        Obj { v, x: true }
    }
    pub fn null() -> Obj {
        Obj::lit(Val::Null)
    }
    pub fn int(i: i32) -> Obj {
        Obj::lit(Val::Int(i))
    }
    pub fn real(r: f64) -> Obj {
        Obj::lit(Val::Real(r))
    }
    pub fn bool(b: bool) -> Obj {
        Obj::lit(Val::Bool(b))
    }
    pub fn name(s: Sym) -> Obj {
        Obj::lit(Val::Name(s))
    }
    pub fn num(&self) -> Option<f64> {
        match self.v {
            Val::Int(i) => Some(i as f64),
            Val::Real(r) => Some(r),
            _ => None,
        }
    }
    pub fn type_name(&self) -> &'static str {
        match self.v {
            Val::Null => "nulltype",
            Val::Mark => "marktype",
            Val::Bool(_) => "booleantype",
            Val::Int(_) => "integertype",
            Val::Real(_) => "realtype",
            Val::Name(_) => "nametype",
            Val::Op(_) => "operatortype",
            Val::Str(_) => "stringtype",
            Val::Arr(_) => "arraytype",
            Val::Dict(_) => "dicttype",
            Val::File(_) => "filetype",
            Val::Save(_) => "savetype",
        }
    }
}

/// A string: a window into shared bytes.
#[derive(Clone)]
pub struct Str {
    pub data: Rc<RefCell<Vec<u8>>>,
    pub off: usize,
    pub len: usize,
}

impl Str {
    pub fn new(bytes: Vec<u8>) -> Str {
        let len = bytes.len();
        Str { data: Rc::new(RefCell::new(bytes)), off: 0, len }
    }
    pub fn to_vec(&self) -> Vec<u8> {
        self.data.borrow()[self.off..self.off + self.len].to_vec()
    }
    pub fn with<R>(&self, f: impl FnOnce(&[u8]) -> R) -> R {
        f(&self.data.borrow()[self.off..self.off + self.len])
    }
    pub fn sub(&self, start: usize, len: usize) -> Str {
        Str { data: self.data.clone(), off: self.off + start, len }
    }
    pub fn get(&self, i: usize) -> u8 {
        self.data.borrow()[self.off + i]
    }
}

/// An array (or procedure): a window into shared elements.
#[derive(Clone)]
pub struct Arr {
    pub data: Rc<RefCell<Vec<Obj>>>,
    pub off: usize,
    pub len: usize,
}

impl Arr {
    pub fn new(items: Vec<Obj>) -> Arr {
        let len = items.len();
        Arr { data: Rc::new(RefCell::new(items)), off: 0, len }
    }
    pub fn get(&self, i: usize) -> Obj {
        self.data.borrow()[self.off + i].clone()
    }
    pub fn to_vec(&self) -> Vec<Obj> {
        self.data.borrow()[self.off..self.off + self.len].to_vec()
    }
    pub fn sub(&self, start: usize, len: usize) -> Arr {
        Arr { data: self.data.clone(), off: self.off + start, len }
    }
    /// The elements as numbers, when all of them are.
    pub fn nums(&self) -> Option<Vec<f64>> {
        self.data.borrow()[self.off..self.off + self.len].iter().map(Obj::num).collect()
    }
}

/// Dictionary key. Strings become names (PLRM 3.3.9); reals that are whole
/// numbers become integers.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Key {
    Name(Sym),
    Int(i32),
    Real(u64),
    Bool(bool),
    Null,
    /// Identity of a composite object.
    Ptr(usize),
}

pub struct DictData {
    pub map: BTreeMap<Key, (Obj, Obj)>,
    pub max: usize,
}

#[derive(Clone)]
pub struct Dict(pub Rc<RefCell<DictData>>);

impl Dict {
    pub fn new(max: usize) -> Dict {
        Dict(Rc::new(RefCell::new(DictData { map: BTreeMap::new(), max })))
    }
    pub fn get(&self, k: Key) -> Option<Obj> {
        self.0.borrow().map.get(&k).map(|(_, v)| v.clone())
    }
    pub fn put(&self, k: Key, key_obj: Obj, v: Obj) {
        self.0.borrow_mut().map.insert(k, (key_obj, v));
    }
    pub fn put_name(&self, s: Sym, v: Obj) {
        self.put(Key::Name(s), Obj::name(s), v);
    }
    pub fn len(&self) -> usize {
        self.0.borrow().map.len()
    }
    pub fn ptr(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }
    pub fn same(&self, o: &Dict) -> bool {
        Rc::ptr_eq(&self.0, &o.0)
    }
    pub fn name(&self, s: Sym) -> Option<Obj> {
        self.get(Key::Name(s))
    }
    pub fn entries(&self) -> Vec<(Obj, Obj)> {
        self.0.borrow().map.values().cloned().collect()
    }
}

pub type FileRef = Rc<RefCell<PsFile>>;

/// The name table.
#[derive(Default)]
pub struct Names {
    map: HashMap<Rc<[u8]>, Sym>,
    list: Vec<Rc<[u8]>>,
}

impl Names {
    pub fn intern(&mut self, s: &[u8]) -> Sym {
        if let Some(&i) = self.map.get(s) {
            return i;
        }
        let rc: Rc<[u8]> = Rc::from(s);
        let i = self.list.len() as Sym;
        self.list.push(rc.clone());
        self.map.insert(rc, i);
        i
    }
    pub fn get(&self, s: Sym) -> &[u8] {
        &self.list[s as usize]
    }
    pub fn text(&self, s: Sym) -> String {
        String::from_utf8_lossy(self.get(s)).into_owned()
    }
    pub fn lookup(&self, s: &[u8]) -> Option<Sym> {
        self.map.get(s).copied()
    }
}
