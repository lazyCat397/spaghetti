//! Runtime values the VM works on. not the same as `spg_typecheck::Ty`,
//! which is a compile-time type. `Value` is what actually lives on the
//! stack and in slots while the program runs. the real stuff.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

/// `Rc<RefCell<>>` for arrays: cheap clone (shared handle) plus
/// interior mutability, matching the single-thread model we use for
/// now. `Arc<Mutex<>>` is the plan once real threads show up. (lol, threads.)
pub type ArrayRef = Rc<RefCell<Vec<Value>>>;

/// the kind of a tuple item that printing and run-time checks need to tell apart, when the value alone cannot:
/// a u64 and an int are the same Value (the sign bit), and an f32 is a float
pub const TAG_PLAIN: u8 = b'-';
pub const TAG_U64: u8 = b'u';
pub const TAG_F32: u8 = b'f';

/// a variadic tuple with a u64 or f32 item. `tags[i]` is the kind of item `i` (`TAG_*`). the tags are set when the
/// tuple is built, from the static types of its items, and never change after: an item keeps its element's type
/// (the checker only lets a write keep it), so a write keeps the tag too. the items are shared like any tuple's
#[derive(Debug)]
pub struct MarkedTuple {
    pub items: ArrayRef,
    pub tags: Vec<u8>,
}

impl MarkedTuple {
    /// the shape of the tuple's items, read from the tags: a u64 item prints unsigned, an f32 as f32, the rest plain
    pub fn shape(&self) -> Shape {
        Shape::Tuple(
            self.tags
                .iter()
                .map(|&t| match t {
                    TAG_U64 => Shape::U64,
                    TAG_F32 => Shape::F32,
                    _ => Shape::Plain,
                })
                .collect(),
        )
    }
}

impl Value {
    /// the shared item storage of an array or a tuple (plain or marked), or None for any other value
    pub fn storage(&self) -> Option<&ArrayRef> {
        match self {
            Value::Array(a) | Value::Tuple(a) => Some(a),
            Value::MarkedTuple(m) => Some(&m.items),
            _ => None,
        }
    }
}

/// what a map hashes on. only int, string, bool and enum can be keys
/// (the typechecker rejects everything else), so building one from any
/// other `Value` is a compiler bug, and `from_value` returns `None`. blame the compiler.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MapKey {
    Int(i64),
    Str(Rc<String>),
    Bool(bool),
    Enum(u32, u32),
}

impl MapKey {
    pub fn from_value(v: &Value) -> Option<MapKey> {
        match v {
            Value::Int(n) => Some(MapKey::Int(*n)),
            Value::String(s) => Some(MapKey::Str(s.clone())),
            Value::Bool(b) => Some(MapKey::Bool(*b)),
            Value::Enum(d, i) => Some(MapKey::Enum(*d, *i)),
            _ => None,
        }
    }
}

/// an insertion-ordered hash map: `entries` keeps the order keys were first
/// inserted (that's the order `@map.keys`, `@map.values` and `print` show),
/// `index` finds an entry by key. overwriting keeps its
/// position. `remove` is O(n): it shifts everything after it. ouch, but fine.
/// lookups, inserts and overwrites are O(1). the good part.
#[derive(Debug, Default)]
pub struct SpgMap {
    index: HashMap<MapKey, usize>,
    entries: Vec<(Value, Value)>,
}

impl SpgMap {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn get(&self, key: &Value) -> Option<&Value> {
        let pos = *self.index.get(&MapKey::from_value(key)?)?;
        Some(&self.entries[pos].1)
    }

    pub fn contains(&self, key: &Value) -> bool {
        self.get(key).is_some()
    }

    /// inserts or overwrites; `false` only if `key` cannot be a key (compiler bug)
    pub fn insert(&mut self, key: Value, value: Value) -> bool {
        let Some(k) = MapKey::from_value(&key) else { return false };
        match self.index.get(&k) {
            Some(&pos) => self.entries[pos].1 = value,
            None => {
                self.index.insert(k, self.entries.len());
                self.entries.push((key, value));
            }
        }
        true
    }

    /// removes `key`; `true` if it was there
    pub fn remove(&mut self, key: &Value) -> bool {
        let Some(k) = MapKey::from_value(key) else { return false };
        let Some(pos) = self.index.remove(&k) else { return false };
        self.entries.remove(pos);
        for slot in self.index.values_mut() {
            if *slot > pos {
                *slot -= 1;
            }
        }
        true
    }

    pub fn entries(&self) -> &[(Value, Value)] {
        &self.entries
    }

    /// the position of `key`, if it is there. native code reads and undoes entries by position (see the JIT)
    pub fn position(&self, key: &Value) -> Option<usize> {
        MapKey::from_value(key).and_then(|k| self.index.get(&k).copied())
    }

    /// the value at position `pos`
    pub fn value_at(&self, pos: usize) -> Value {
        self.entries[pos].1.clone()
    }

    /// overwrites the value at position `pos`, keeping its place in the order
    pub fn set_at(&mut self, pos: usize, value: Value) {
        self.entries[pos].1 = value;
    }

    /// removes the last inserted entry and returns its key. the undo of an insert: an insert is always the last
    /// entry when it is undone (undo runs newest first), so this takes back exactly that insert
    pub fn pop_last(&mut self) -> Option<Value> {
        let (key, _) = self.entries.pop()?;
        if let Some(k) = MapKey::from_value(&key) {
            self.index.remove(&k);
        }
        Some(key)
    }
}

/// maps share by handle, like arrays: `let b = a` and passing to a function
/// both see the same map. spooky, but intended.
pub type MapRef = Rc<RefCell<SpgMap>>;

/// a struct's field storage: positional (`Vec<Value>`, indexed by
/// the slot `spg-compiler` resolved from the field name at compile
/// time. see `OpCode::FieldGet`/`FieldSet`) not name-keyed, so
/// field access is a plain index, no hash lookup. `def` carries
/// the struct's name and its field names (same order as `values`)
/// purely for `Display` and debugging. nothing at runtime looks a field up
/// by name through it. ever.
#[derive(Debug)]
pub struct StructDef {
    pub name: String,
    pub field_names: Vec<String>,
    /// native kind of each field (`None` for fields native can't read or write)
    pub field_kinds: Vec<Option<crate::chunk::NativeKind>>,
    /// the shape of each field's numbers (see Shape): a u64 or an f32 inside a field prints right
    pub field_shapes: Vec<Shape>,
}
pub type StructRef = Rc<RefCell<(Rc<StructDef>, Vec<Value>)>>;

/// an enum type: its name and its variants in declaration order. a variant's
/// position is its identity at runtime (`Value::Enum(def, index)`).
#[derive(Debug)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<String>,
    /// each variant's value (`c.value`), same order as `variants`. nothing fancy.
    pub values: Vec<Value>,
    /// `field_shapes[variant][field]`: the shape of each field's numbers, so a u64 or f32 field prints as its type says
    pub field_shapes: Vec<Vec<Shape>>,
}

thread_local! {
    /// every enum of the running program, indexed by `Value::Enum`'s first
    /// field. `Display` can't reach the VM, and an enum must print
    /// its variant name even nested in an array or struct, so the
    /// table lives here. `Vm::new` fills it (one thread, so no races. yet.)
    static ENUM_DEFS: RefCell<Vec<Rc<EnumDef>>> = RefCell::new(Vec::new());
}

/// registers the program's enums for printing (`Vm::new` calls this)
pub fn install_enum_defs(defs: &[Rc<EnumDef>]) {
    ENUM_DEFS.with(|d| *d.borrow_mut() = defs.to_vec());
}

/// the declared name of the enum at `index` (the first field of `Value::Enum`), if the program has it
/// the code of a name `type()` can give for a value that is not a struct or an enum. no value of
/// such a kind is named this way: `NO_TYPE_CODE` (every other name, sized ints and user names too)
pub const NO_TYPE_CODE: u8 = 255;

pub fn type_code_of_name(name: &str) -> u8 {
    match name {
        "int" => 0,
        "float" => 1,
        "bool" => 2,
        "string" => 3,
        "array" => 4,
        "map" => 5,
        "fn" => 6,
        "task" => 7,
        "void" => 8,
        "none" => 9,
        _ => NO_TYPE_CODE,
    }
}

/// `type(v) == name` for a value and a name whose code is `code`, with no string built. a code
/// answers for every value that has one; only a struct or an enum compares its declared name
pub fn type_is(v: &Value, code: u8, name: &str) -> bool {
    match v {
        Value::Cell(cell) => type_is(&cell.borrow(), code, name),
        Value::Struct(s) => s.borrow().0.name == name,
        Value::Enum(index, _) => ENUM_DEFS.with(|defs| defs.borrow().get(*index as usize).map_or(false, |d| d.name == name)),
        Value::Data(d) => ENUM_DEFS.with(|defs| defs.borrow().get(d.def as usize).map_or(false, |e| e.name == name)),
        other => other.type_code() == code,
    }
}

pub fn enum_name(index: u32) -> Option<String> {
    ENUM_DEFS.with(|defs| defs.borrow().get(index as usize).map(|d| d.name.clone()))
}

/// the value of `variant` in the enum named `enum_name`, if the running program declares both
pub fn enum_value_by_name(enum_name: &str, variant: &str) -> Option<Value> {
    ENUM_DEFS.with(|defs| {
        let defs = defs.borrow();
        let index = defs.iter().position(|d| d.name == enum_name)?;
        let variant_index = defs[index].variants.iter().position(|v| v == variant)?;
        Some(Value::Enum(index as u32, variant_index as u32))
    })
}

/// the enum's name and the variant's name, from the indexes a `Value::Data` keeps
pub fn enum_and_variant_names(def: u32, variant: u32) -> (String, String) {
    ENUM_DEFS.with(|defs| {
        let defs = defs.borrow();
        match defs.get(def as usize) {
            Some(e) => (e.name.clone(), e.variants.get(variant as usize).cloned().unwrap_or_default()),
            None => (String::new(), String::new()),
        }
    })
}

/// an enum value with fields, built from its names. the enum and the variant must exist in the
/// running program; the fields are the caller's to get right (a library builds its own)
pub fn enum_data_by_name(enum_name: &str, variant: &str, fields: Vec<Value>) -> Option<Value> {
    ENUM_DEFS.with(|defs| {
        let defs = defs.borrow();
        let index = defs.iter().position(|d| d.name == enum_name)?;
        let variant_index = defs[index].variants.iter().position(|v| v == variant)?;
        Some(Value::Data(Rc::new(EnumData { def: index as u32, variant: variant_index as u32, fields })))
    })
}

/// an enum value of a variant WITH fields (`Shape.Circle(2.0)`). immutable: the fields are set
/// when it is built and never written, so sharing it (an `Rc` clone) is always safe, and a
/// `const` needs no copy. enums without fields never use this: they stay `Value::Enum`.
#[derive(Debug)]
pub struct EnumData {
    pub def: u32,
    pub variant: u32,
    pub fields: Vec<Value>,
}

#[derive(Debug, Clone)]
pub enum Value {
    Int(i64),
    Float(f64),
    Bool(bool),
    String(Rc<String>),
    Array(ArrayRef),
    /// `(a, b)`: a tuple. its own variant so it prints as `(a, b)` and reads as a tuple. the
    /// same storage as an array (a shared, mutable list), and the checker keeps it to positions
    Tuple(ArrayRef),
    /// a tuple of a variadic type that holds a u64 or an f32 item: its items and each item's kind (see
    /// `MarkedTuple`). a plain tuple stays `Tuple` and pays nothing for this
    MarkedTuple(Rc<MarkedTuple>),
    Map(MapRef),
    Struct(StructRef),
    /// `(enum index, variant index)`. see `EnumDef`. 8 bytes, so `Value` doesn't
    /// grow, and it's as cheap to copy as an `Int`
    Enum(u32, u32),
    /// a variant with fields: see `EnumData`. shared, so copying copies a pointer
    Data(Rc<EnumData>),
    /// a function value: a function (named or lambda) plus the values its
    /// lambda captured. shared like arrays, so copying copies a pointer
    Func(Rc<Closure>),
    /// a `task<T>`: the outcome of a `-> task<T>` call. see `TaskCell`
    Task(Rc<TaskCell>),
    /// a local variable that closures share (see `OpCode::MakeCell`). never a user-visible value
    Cell(Rc<std::cell::RefCell<Value>>),
    /// `none`: the absent value of an optional type (`T?`). nothing here, nowhere.
    Nil,
    Void,
}

/// the outcome of a `-> task<T>` call. a task starts at once (the body runs until it
/// blocks or ends), and `.wait()` reads the outcome. a failed task re-throws its
/// error (and trace) there.
#[derive(Debug)]
pub struct TaskCell {
    /// the task's thread id (see `sched`). waiting on it means waiting for this id
    pub id: u64,
    /// `None` while the task is still running (or blocked). set once, right before it finishes
    pub outcome: RefCell<Option<TaskOutcome>>,
    /// has anyone called `.wait()` (or `@task.all`) on it. a failed task nobody waited on gets a warning
    pub waited: std::cell::Cell<bool>,
}

#[derive(Debug, Clone)]
pub enum TaskOutcome {
    Done(Value),
    /// the error, and the trace it had when the task body gave up on it
    Failed(crate::error::RuntimeError, Vec<crate::vm::TraceFrame>, usize),
}

/// the code of a function value: an index into `Program::functions`, and the
/// captured values that come before the args when it's called
#[derive(Debug)]
pub struct Closure {
    pub index: usize,
    pub captures: Vec<Value>,
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Bool(_) => "bool",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Tuple(_) | Value::MarkedTuple(_) => "tuple",
            Value::Map(_) => "map",
            Value::Struct(_) => "struct",
            Value::Enum(..) | Value::Data(_) => "enum",
            Value::Func(_) => "fn",
            Value::Cell(cell) => cell.borrow().type_name(),
            Value::Task(_) => "task",
            Value::Void => "void",
            Value::Nil => "none",
        }
    }

    /// the code of what `type(x)` gives for this value, when that is one of the fixed names of
    /// `type_code_of_name`. a struct or an enum is named by its declaration: they give `NO_TYPE_CODE`
    /// and are told apart by name (see `type_is`)
    pub fn type_code(&self) -> u8 {
        match self {
            Value::Int(_) => 0,
            Value::Float(_) => 1,
            Value::Bool(_) => 2,
            Value::String(_) => 3,
            Value::Array(_) => 4,
            Value::Tuple(_) | Value::MarkedTuple(_) => 4,
            Value::Map(_) => 5,
            Value::Func(_) => 6,
            Value::Task(_) => 7,
            Value::Void => 8,
            Value::Nil => 9,
            Value::Cell(cell) => cell.borrow().type_code(),
            Value::Struct(_) | Value::Enum(..) | Value::Data(_) => NO_TYPE_CODE,
        }
    }

    /// what the builtin `type(x)` gives: the basic names, and the declared name of a struct or
    /// an enum (so two structs can be told apart). `void` is internal and is never shown to a program
    pub fn type_label(&self) -> String {
        match self {
            // the declared name, as written: a type of a module is stored under its mangled name
            Value::Struct(s) => spg_parser::ast::display_name(&s.borrow().0.name).to_string(),
            Value::Enum(def, _) => enum_name(*def)
                .map(|n| spg_parser::ast::display_name(&n).to_string())
                .unwrap_or_else(|| "enum".to_string()),
            Value::Data(d) => enum_name(d.def)
                .map(|n| spg_parser::ast::display_name(&n).to_string())
                .unwrap_or_else(|| "enum".to_string()),
            other => other.type_name().to_string(),
        }
    }

    pub fn as_bool(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            // the typechecker guarantees conditions are Bool before this
            // ever runs, so another variant here is a compiler bug. blame the compiler, again.
            other => panic!("VM bug: expected bool, got {}", other.type_name()),
        }
    }

    /// structural equality for builtins like `contains`/`indexOf`. not a
    /// derived `PartialEq` because `Array` holds `Rc<RefCell<Vec<Value>>>`,
    /// and arrays need their CONTENTS compared, not pointers,
    /// or a borrow-hostile derive. not used for the `==`
    /// operator itself (typechecked separately, same-type pairs only).
    pub fn structurally_equal(&self, other: &Value) -> bool {
        // two values that are not containers are decided at once, with no allocation: the common case
        if let Some(answer) = scalar_equal(self, other) {
            return answer;
        }
        // containers: an explicit work list instead of recursion, so the depth of a value is limited by
        // memory and not by the native stack. a pair of containers already seen is taken as equal. that is
        // sound: any difference found anywhere makes the answer false, and every pair reachable from the two
        // values is compared once (coinductive equality, so a cycle terminates). identity is not a shortcut:
        // a float NaN is not equal to itself, and `[nan] == [nan]` stays false.
        // the list and the set are only built when a container holds another container
        let mut pending: Vec<(Value, Value)> = Vec::new();
        let mut seen: std::collections::HashSet<(usize, usize)> = std::collections::HashSet::new();
        if !compare_containers(self, other, &mut pending) {
            return false;
        }
        while let Some((a, b)) = pending.pop() {
            match pair_key(&a, &b) {
                Some(key) => {
                    if !seen.insert(key) {
                        continue;
                    }
                }
                None => return false,
            }
            if !compare_containers(&a, &b, &mut pending) {
                return false;
            }
        }
        true
    }
}

/// the answer for two values that are not containers (see `Value::structurally_equal`). `None` when either
/// one is a container, which needs the work list. kinds that have no equality (functions, tasks, cells) are
/// never equal, as they always were
fn scalar_equal(a: &Value, b: &Value) -> Option<bool> {
    let container = |v: &Value| matches!(v, Value::Array(_) | Value::Tuple(_) | Value::MarkedTuple(_) | Value::Map(_) | Value::Struct(_) | Value::Data(_));
    if container(a) || container(b) {
        return None;
    }
    Some(match (a, b) {
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x == y,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Void, Value::Void) | (Value::Nil, Value::Nil) => true,
        (Value::Enum(d1, v1), Value::Enum(d2, v2)) => d1 == d2 && v1 == v2,
        _ => false,
    })
}

/// the identity of a pair of containers of the same kind (their two allocations), for the set of pairs seen
fn pair_key(a: &Value, b: &Value) -> Option<(usize, usize)> {
    match (a, b) {
        (Value::Array(_), Value::Array(_)) | (Value::Tuple(_) | Value::MarkedTuple(_), Value::Tuple(_) | Value::MarkedTuple(_)) => {
            let (x, y) = (a.storage()?, b.storage()?);
            Some((Rc::as_ptr(x) as usize, Rc::as_ptr(y) as usize))
        }
        (Value::Map(x), Value::Map(y)) => Some((Rc::as_ptr(x) as usize, Rc::as_ptr(y) as usize)),
        (Value::Struct(x), Value::Struct(y)) => Some((Rc::as_ptr(x) as usize, Rc::as_ptr(y) as usize)),
        (Value::Data(x), Value::Data(y)) => Some((Rc::as_ptr(x) as usize, Rc::as_ptr(y) as usize)),
        _ => None,
    }
}

/// one level of a pair of containers: their own shape (length, type, variant) and the pairs of their parts.
/// a part that is not a container is decided here; a part that is one is pushed on the work list
fn compare_containers(a: &Value, b: &Value, pending: &mut Vec<(Value, Value)>) -> bool {
    match (a, b) {
        // a tuple compares by position, like an array (same kind of storage; its type is checked statically)
        (Value::Array(_), Value::Array(_)) | (Value::Tuple(_) | Value::MarkedTuple(_), Value::Tuple(_) | Value::MarkedTuple(_)) => {
            // a marked tuple compares by its items, like a plain one: the types are checked statically
            let (x, y) = (a.storage().expect("an array or a tuple has storage").borrow(), b.storage().expect("an array or a tuple has storage").borrow());
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| compare_part(p, q, pending))
        }
        (Value::Map(x), Value::Map(y)) => {
            // same keys and equal values. insertion order doesn't matter
            let (x, y) = (x.borrow(), y.borrow());
            x.len() == y.len()
                && x.entries().iter().all(|(k, v)| match y.get(k) {
                    Some(w) => compare_part(v, w, pending),
                    None => false,
                })
        }
        (Value::Struct(x), Value::Struct(y)) => {
            // same struct type and every field equal. field names are not compared: same-type structs
            // always have the same field names in the same order
            let (x, y) = (x.borrow(), y.borrow());
            x.0.name == y.0.name && x.1.len() == y.1.len() && x.1.iter().zip(y.1.iter()).all(|(p, q)| compare_part(p, q, pending))
        }
        (Value::Data(x), Value::Data(y)) => {
            // same enum, same variant, and every field equal (fields compare by their own type's rule)
            x.def == y.def
                && x.variant == y.variant
                && x.fields.len() == y.fields.len()
                && x.fields.iter().zip(y.fields.iter()).all(|(p, q)| compare_part(p, q, pending))
        }
        _ => false,
    }
}

/// a part of a container: decided at once when it is not a container, otherwise queued for its own comparison
fn compare_part(a: &Value, b: &Value, pending: &mut Vec<(Value, Value)>) -> bool {
    match scalar_equal(a, b) {
        Some(answer) => answer,
        None => {
            pending.push((a.clone(), b.clone()));
            true
        }
    }
}

impl fmt::Display for Value {
    /// how a value is PRINTED: floats use `print_float` (scientific when huge or tiny). no size limit here:
    /// the limit belongs to `print` and to string conversion (see `shaped_text`)
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match render(self, print_float, &Shape::Plain, usize::MAX) {
            Ok(text) => f.write_str(&text),
            Err(_) => Err(fmt::Error),
        }
    }
}

/// what the static type says about the numbers inside a value. the checker writes it as text
/// (`u` a u64, `f` an f32, `a(..)` an array, `m(k,v)` a map, `o(..)` an optional, `p` anything else),
/// because at run time a u64 and an int are the same Value. only the leaves that differ matter
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Plain,
    U64,
    F32,
    Array(Box<Shape>),
    Map(Box<Shape>, Box<Shape>),
    /// a tuple: one shape per position, in order (`t(u,p)` for `(u64, int)`)
    Tuple(Vec<Shape>),
    /// a variadic tuple whose elements all have this shape: every item has it (`e(f)`)
    Each(Box<Shape>),
    /// a variadic tuple whose elements differ: the element that takes each item gives its shape, found when the
    /// tuple is printed (`v(...)`, see `SplitElem`)
    Split(Vec<SplitElem>),
}

/// one element of a `Shape::Split`: the codes of the types it accepts, how many items it takes, and its shape
#[derive(Debug, Clone, PartialEq)]
pub struct SplitElem {
    pub codes: Vec<char>,
    pub repeat: spg_parser::variadic::Repeat,
    pub shape: Shape,
}

/// the shape of a value that has none: every position or item without its own
static PLAIN_SHAPE: Shape = Shape::Plain;

/// the shape of item `i` of a sequence. a tuple has one shape per position; an array has one shape
/// for all its items. `tuple` says which one `inner` is (the same cursor serves both)
pub(crate) fn item_shape(inner: &Shape, tuple: bool, i: usize) -> &Shape {
    if !tuple {
        return inner;
    }
    match inner {
        Shape::Tuple(parts) => parts.get(i).unwrap_or(&PLAIN_SHAPE),
        _ => &PLAIN_SHAPE,
    }
}

impl Shape {
    pub fn parse(text: &str) -> Shape {
        let mut chars = text.chars().peekable();
        parse_shape(&mut chars)
    }
}

fn parse_shape(chars: &mut std::iter::Peekable<std::str::Chars>) -> Shape {
    match chars.next() {
        Some('u') => Shape::U64,
        Some('f') => Shape::F32,
        Some('a') => {
            chars.next(); // (
            let inner = parse_shape(chars);
            chars.next(); // )
            Shape::Array(Box::new(inner))
        }
        // `t(a,b,...)`: the shapes of the positions, comma-separated, in order
        Some('t') => {
            chars.next(); // (
            let mut parts = Vec::new();
            loop {
                parts.push(parse_shape(chars));
                if chars.next() != Some(',') {
                    break; // the closing ')'
                }
            }
            Shape::Tuple(parts)
        }
        Some('m') => {
            chars.next(); // (
            let k = parse_shape(chars);
            chars.next(); // ,
            let v = parse_shape(chars);
            chars.next(); // )
            Shape::Map(Box::new(k), Box::new(v))
        }
        // `e(S)`: every item of a variadic tuple has the shape S
        Some('e') => {
            chars.next(); // (
            let inner = parse_shape(chars);
            chars.next(); // )
            Shape::Each(Box::new(inner))
        }
        // `v(codes:repeat shape;...)`: the elements of a variadic tuple, each closed by `;`
        Some('v') => {
            chars.next(); // (
            let mut elems = Vec::new();
            while let Some(&c) = chars.peek() {
                if c == ')' {
                    break;
                }
                let mut codes = Vec::new();
                while let Some(&c) = chars.peek() {
                    chars.next();
                    if c == ':' {
                        break;
                    }
                    codes.push(c);
                }
                let repeat = match chars.next() {
                    Some('z') => spg_parser::variadic::Repeat::ZeroOrMore,
                    Some('n') => spg_parser::variadic::Repeat::OneOrMore,
                    _ => spg_parser::variadic::Repeat::Once,
                };
                let shape = parse_shape(chars);
                chars.next(); // ;
                elems.push(SplitElem { codes, repeat, shape });
            }
            chars.next(); // )
            Shape::Split(elems)
        }
        // an optional is its value (or none): its shape is the value's
        Some('o') => {
            chars.next(); // (
            let inner = parse_shape(chars);
            chars.next(); // )
            inner
        }
        _ => Shape::Plain,
    }
}

/// the text of a value for `@into.string` or `print`, with the static shape (see `Shape`).
/// `print` picks the scientific float text, `@into.string` the plain one, as before
pub fn shaped_text(v: &Value, shape: &str, print: bool) -> Result<String, TextError> {
    let float: fn(f64) -> String = if print { print_float } else { format_float };
    render(v, float, &Shape::parse(shape), PRINT_LIMIT_BYTES)
}

/// the text of a value for `@into.string` (and the string conversions): the same
/// layout as printing, but every float keeps its old text (`format_float`).
pub fn plain_text(v: &Value) -> Result<String, TextError> {
    render(v, format_float, &Shape::Plain, PRINT_LIMIT_BYTES)
}

/// the most text one `print` or one string conversion may build: 16 MiB. checked while the text is being built,
/// so a value that would be larger stops at the limit instead of filling memory first
pub const PRINT_LIMIT_BYTES: usize = 16 * 1024 * 1024;

/// why a value could not be turned into text
#[derive(Debug, Clone, PartialEq)]
pub enum TextError {
    /// the text would be longer than `limit` bytes
    TooLarge { limit: usize },
}

/// one step of the text being built (see `render`). a container is written as a cursor: it is popped, writes
/// its next part, and goes back on the list until all its parts are written. nothing recurses
enum Piece {
    /// a value still to write, and the shape of its numbers
    Value(Value, Shape),
    /// fixed or already built text
    Text(std::borrow::Cow<'static, str>),
    /// the end of a container: it is no longer one of the open containers on the path
    Leave(usize),
    /// the next item of an array (or of a tuple, closed with `)`), and the shape of its items
    Items(ArrayRef, usize, Shape, bool),
    /// the next entry of a map, and the shapes of its keys and values
    Pairs(MapRef, usize, Shape, Shape),
    /// the next field of a struct
    Fields(StructRef, usize),
    /// the next field of a variant with fields
    Variant(Rc<EnumData>, usize),
}

/// the text of a value, in the layout printing has always had. see `render_into`
pub fn render(v: &Value, float: fn(f64) -> String, shape: &Shape, limit: usize) -> Result<String, TextError> {
    let mut out = String::new();
    render_into(&mut out, v, float, shape, limit)?;
    Ok(out)
}

/// writes the text of a value at the end of `out`, the layout printing has always had. iterative: the parts of
/// a container go on an explicit work list, so a deep value costs memory and not the native stack. a container
/// that is already open on the path from the root (a cycle) is written as `...`. a container that is shared, but
/// not on the path (a DAG), is written in full at each place it appears. scalars are written straight into `out`.
/// `float` picks the text of floats; `limit` is the most bytes `out` may have after this value
pub fn render_into(out: &mut String, v: &Value, float: fn(f64) -> String, shape: &Shape, limit: usize) -> Result<(), TextError> {
    use std::fmt::Write as _;
    if write_scalar(out, v, shape, float) {
        return if out.len() > limit { Err(TextError::TooLarge { limit }) } else { Ok(()) };
    }
    let mut open: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut stack: Vec<Piece> = vec![Piece::Value(v.clone(), shape.clone())];
    while let Some(piece) = stack.pop() {
        match piece {
            Piece::Text(t) => out.push_str(&t),
            Piece::Leave(key) => {
                open.remove(&key);
            }
            Piece::Items(items, next, inner, tuple) => {
                // a run of scalars is written in one go, while the array is borrowed; the work list is only
                // used when a container comes up (it goes back on the list, with its own cursor)
                let found = {
                    let b = items.borrow();
                    let mut i = next;
                    loop {
                        match b.get(i) {
                            None => break None,
                            Some(item) => {
                                if i > 0 {
                                    out.push_str(", ");
                                }
                                if write_scalar(out, item, item_shape(&inner, tuple, i), float) {
                                    if out.len() > limit {
                                        return Err(TextError::TooLarge { limit });
                                    }
                                    i += 1;
                                } else {
                                    break Some((i, item.clone()));
                                }
                            }
                        }
                    }
                };
                match found {
                    None => {
                        // `(x,)`: a one-item tuple keeps its comma, so it reads as a tuple and not a group
                        if tuple && items.borrow().len() == 1 {
                            out.push(',');
                        }
                        out.push(if tuple { ')' } else { ']' });
                    }
                    Some((i, item)) => {
                        let shape = item_shape(&inner, tuple, i).clone();
                        stack.push(Piece::Items(items.clone(), i + 1, inner.clone(), tuple));
                        stack.push(Piece::Value(item, shape));
                    }
                }
            }
            Piece::Pairs(map, next, ks, vs) => {
                let entry = map.borrow().entries().get(next).cloned();
                match entry {
                    Some((k, v)) => {
                        if next > 0 {
                            out.push_str(", ");
                        }
                        stack.push(Piece::Pairs(map.clone(), next + 1, ks.clone(), vs.clone()));
                        stack.push(Piece::Value(v, vs));
                        stack.push(Piece::Text(": ".into()));
                        stack.push(Piece::Value(k, ks));
                    }
                    None => out.push(']'),
                }
            }
            Piece::Fields(s, next) => {
                // a run of scalar fields is written in one go, while the struct is borrowed (the name of a field
                // is written from the struct itself, not copied); a container field goes back on the list
                let found = {
                    let b = s.borrow();
                    let mut i = next;
                    loop {
                        match (b.0.field_names.get(i), b.1.get(i)) {
                            (Some(name), Some(value)) => {
                                if i > 0 {
                                    out.push_str(", ");
                                }
                                out.push_str(name);
                                out.push_str(": ");
                                let shape = b.0.field_shapes.get(i).unwrap_or(&Shape::Plain);
                                if write_scalar(out, value, shape, float) {
                                    if out.len() > limit {
                                        return Err(TextError::TooLarge { limit });
                                    }
                                    i += 1;
                                } else {
                                    break Some((i, value.clone(), shape.clone()));
                                }
                            }
                            _ => break None,
                        }
                    }
                };
                match found {
                    None => out.push_str(" }"),
                    Some((i, value, field_shape)) => {
                        stack.push(Piece::Fields(s.clone(), i + 1));
                        stack.push(Piece::Value(value, field_shape));
                    }
                }
            }
            Piece::Variant(d, next) => match d.fields.get(next).cloned() {
                Some(value) => {
                    if next > 0 {
                        out.push_str(", ");
                    }
                    let shape = variant_field_shape(&d, next);
                    if write_scalar(out, &value, &shape, float) {
                        stack.push(Piece::Variant(d, next + 1));
                    } else {
                        stack.push(Piece::Variant(d.clone(), next + 1));
                        stack.push(Piece::Value(value, shape));
                    }
                }
                None => out.push(')'),
            },
            Piece::Value(value, shape) => match value {
                Value::Cell(cell) => {
                    let inner = cell.borrow().clone();
                    stack.push(Piece::Value(inner, shape));
                }
                Value::Array(items) => {
                    let key = Rc::as_ptr(&items) as usize;
                    if open.contains(&key) {
                        out.push_str("...");
                    } else {
                        let inner = match &shape {
                            Shape::Array(inner) => inner.as_ref().clone(),
                            _ => Shape::Plain,
                        };
                        out.push('[');
                        open.insert(key);
                        stack.push(Piece::Leave(key));
                        stack.push(Piece::Items(items, 0, inner, false));
                    }
                }
                // a marked tuple prints as a plain one, with the shape its tags give: the tags are exact, so they
                // replace the static shape (a u64 in a variadic tuple is known only from its tag)
                Value::MarkedTuple(m) => {
                    let shape = m.shape();
                    stack.push(Piece::Value(Value::Tuple(m.items.clone()), shape));
                }
                Value::Tuple(items) => {
                    let key = Rc::as_ptr(&items) as usize;
                    if open.contains(&key) {
                        out.push_str("...");
                    } else {
                        // the tuple's own shape (one entry per position); anything else reads as plain. a variadic
                        // tuple's shape turns into one entry per item here, where the items are known
                        let inner = match &shape {
                            Shape::Tuple(_) => shape.clone(),
                            Shape::Each(s) => Shape::Tuple(vec![(**s).clone(); items.borrow().len()]),
                            Shape::Split(elems) => Shape::Tuple(split_item_shapes(&items.borrow(), elems)),
                            _ => Shape::Plain,
                        };
                        out.push('(');
                        open.insert(key);
                        stack.push(Piece::Leave(key));
                        stack.push(Piece::Items(items, 0, inner, true));
                    }
                }
                Value::Map(m) => {
                    let key = Rc::as_ptr(&m) as usize;
                    if open.contains(&key) {
                        out.push_str("...");
                    } else if m.borrow().len() == 0 {
                        out.push_str("[:]");
                    } else {
                        let (ks, vs) = match &shape {
                            Shape::Map(k, v) => (k.as_ref().clone(), v.as_ref().clone()),
                            _ => (Shape::Plain, Shape::Plain),
                        };
                        out.push('[');
                        open.insert(key);
                        stack.push(Piece::Leave(key));
                        stack.push(Piece::Pairs(m, 0, ks, vs));
                    }
                }
                Value::Data(d) => {
                    let key = Rc::as_ptr(&d) as usize;
                    if open.contains(&key) {
                        out.push_str("...");
                    } else {
                        let name = ENUM_DEFS.with(|defs| {
                            defs.borrow()
                                .get(d.def as usize)
                                .and_then(|e| e.variants.get(d.variant as usize))
                                .cloned()
                        });
                        match name {
                            Some(name) => {
                                let _ = write!(out, "{}(", name);
                                open.insert(key);
                                stack.push(Piece::Leave(key));
                                stack.push(Piece::Variant(d, 0));
                            }
                            None => {
                                let _ = write!(out, "<enum {}.{}>", d.def, d.variant);
                            }
                        }
                    }
                }
                Value::Struct(s) => {
                    // a struct whose fields are all scalars can't be the ancestor of anything (to be open it must
                    // contain a container being printed): it is printed without the set of open containers
                    let key = Rc::as_ptr(&s) as usize;
                    let nests = s.borrow().1.iter().any(is_container);
                    if nests && open.contains(&key) {
                        out.push_str("...");
                    } else {
                        let _ = write!(out, "{} {{ ", spg_parser::ast::display_name(&s.borrow().0.name));
                        if nests {
                            open.insert(key);
                            stack.push(Piece::Leave(key));
                        }
                        stack.push(Piece::Fields(s, 0));
                    }
                }
                // scalars were written by `write_scalar` when they were met: a scalar never reaches the stack
                other => {
                    write_scalar(out, &other, &shape, float);
                }
            },
        }
        // checked after every step, so a text over the limit stops at once
        if out.len() > limit {
            return Err(TextError::TooLarge { limit });
        }
    }
    Ok(())
}

/// the shape of each item of a variadic tuple whose elements differ: the element that takes the item gives it its
/// shape. a u64 is an int at run time, so every int may be a u64 here too (the split then follows the static types
/// only as far as the codes tell them apart: the values are never changed, only which shape each prints with)
fn split_item_shapes(items: &[Value], elems: &[SplitElem]) -> Vec<Shape> {
    let elements: Vec<spg_parser::variadic::Element<char>> = elems
        .iter()
        .map(|e| spg_parser::variadic::Element { accepts: e.codes.clone(), repeat: e.repeat })
        .collect();
    let codes: Vec<Vec<char>> = items.iter().map(shape_item_codes).collect();
    match spg_parser::variadic::split_by(&elements, &codes, &|a: &char, c: &Vec<char>| c.contains(a)) {
        Some(split) => split.iter().map(|&k| elems[k].shape.clone()).collect(),
        None => vec![Shape::Plain; items.len()],
    }
}

/// the codes an item can take when a variadic tuple's shape is split (see `split_item_shapes`)
fn shape_item_codes(v: &Value) -> Vec<char> {
    match v {
        Value::Int(n) => {
            let mut codes = spg_parser::variadic::item_codes(Some(*n), None);
            codes.push('u');
            codes
        }
        Value::Float(x) => spg_parser::variadic::item_codes(None, Some(*x)),
        Value::Bool(_) => vec!['b'],
        Value::String(_) => vec!['s'],
        _ => vec!['?'],
    }
}

/// the shape of field `index` of a variant with fields (see `EnumDef::field_shapes`); plain when unknown
fn variant_field_shape(d: &EnumData, index: usize) -> Shape {
    ENUM_DEFS.with(|defs| {
        defs.borrow()
            .get(d.def as usize)
            .and_then(|e| e.field_shapes.get(d.variant as usize))
            .and_then(|fields| fields.get(index))
            .cloned()
            .unwrap_or(Shape::Plain)
    })
}

/// a value that is an array, a map, a struct or a variant with fields (a cell is not: it holds one of those)
fn is_container(v: &Value) -> bool {
    matches!(v, Value::Array(_) | Value::Tuple(_) | Value::MarkedTuple(_) | Value::Map(_) | Value::Struct(_) | Value::Data(_) | Value::Cell(_))
}

/// writes a value that is not a container, and returns true; returns false (writing nothing) for a container or
/// a cell, which `render_into` handles. the text of each kind is the one printing has always had
fn write_scalar(out: &mut String, v: &Value, shape: &Shape, float: fn(f64) -> String) -> bool {
    use std::fmt::Write as _;
    match v {
        // a u64 is its bits read unsigned
        Value::Int(n) if *shape == Shape::U64 => {
            let _ = write!(out, "{}", *n as u64);
        }
        Value::Int(n) => {
            let _ = write!(out, "{}", n);
        }
        Value::Float(n) if *shape == Shape::F32 => out.push_str(&format_f32(*n)),
        Value::Float(n) => out.push_str(&float(*n)),
        Value::Bool(b) => {
            let _ = write!(out, "{}", b);
        }
        Value::String(s) => out.push_str(s),
        Value::Void => out.push_str("void"),
        Value::Nil => out.push_str("none"),
        Value::Func(_) => out.push_str("<fn>"),
        Value::Task(_) => out.push_str("<task>"),
        Value::Enum(def, variant) => ENUM_DEFS.with(|d| {
            match d.borrow().get(*def as usize).and_then(|e| e.variants.get(*variant as usize)) {
                Some(name) => out.push_str(name),
                None => {
                    let _ = write!(out, "<enum {}.{}>", def, variant);
                }
            }
        }),
        Value::Cell(_) | Value::Array(_) | Value::Tuple(_) | Value::MarkedTuple(_) | Value::Map(_) | Value::Struct(_) | Value::Data(_) => return false,
    }
    true
}

/// how a float is PRINTED (`print`, arrays and maps inside it, error messages).
/// very large and very small floats use scientific notation, so `float::max`
/// shows as `1.7976931348623157e308`, not 309 digits. only the text changes: the
/// number is the same. `format_float` below (the `@into.string` path) is untouched.
pub fn print_float(n: f64) -> String {
    let a = n.abs();
    if n.is_finite() && a != 0.0 && (a >= 1e16 || a < 1e-4) {
        return format!("{:e}", n);
    }
    format_float(n)
}

/// how a float shows up on screen. Rust prints `2.0` as `2`, which looks
/// like an int, so a whole float keeps its `.0` (`-0.0` included). floats, man.
/// a u64 as text: its bits read as unsigned (`u64::MAX` is 18446744073709551615)
pub fn format_u64(bits: i64) -> String {
    format!("{}", bits as u64)
}

/// `f32` as text: the shortest decimal that reads back as the same f32 (0.1f32 is "0.1", not
/// the f64 it is stored in). whole numbers keep the `.0` of `format_float`.
pub fn format_f32(n: f64) -> String {
    if !n.is_finite() {
        return format_float(n);
    }
    // whole numbers too: the shortest f32 text, then the `.0` that format_float gives whole floats
    let text = format!("{}", n as f32);
    if text.contains('.') { text } else { format!("{}.0", text) }
}

pub fn format_float(n: f64) -> String {
    if n.is_finite() && n.fract() == 0.0 {
        if n == 0.0 && n.is_sign_negative() {
            return "-0.0".to_string();
        }
        return format!("{:.1}", n);
    }
    format!("{}", n)
}

// the size of a Value is the cost of every register, stack slot and array item: a new variant must not grow it
const _: () = assert!(std::mem::size_of::<Value>() == 16);
