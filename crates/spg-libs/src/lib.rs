//! spg-libs: the libraries that ship with the engine but are not part of the language.
//!
//! ONE FILE PER LIBRARY. a library is a `NativeModule`: its name, the structs its calls return,
//! and its functions, each one with its signature, its docs and the Rust code that runs it.
//! the language never learns what is inside: the lexer asks `module(name)` whether `install
//! #name` is a native library, the typechecker builds the signatures from `sig`, the
//! VM calls `call`, the editor reads `doc`. to add a library: write `src/<name>.rs` and add one
//! line to `modules` below. that's the whole recipe.
//!
//! this crate depends on no other spg crate, so a library only sees plain Rust values
//! (`LibValue`); the VM converts to and from its own values at the boundary.

mod chars;
#[cfg(feature = "crypto")]
mod crypto;
#[cfg(feature = "csv")]
mod csvtext;
pub mod dynamic;
mod file;
#[cfg(feature = "http")]
mod http;
mod json;
pub use json::{quote as json_quote, stringify as json_stringify};
mod json5lib;
mod cmd;
mod ps;
#[cfg(feature = "gl")]
mod gl;
#[cfg(feature = "gl")]
mod mat4lib;
#[cfg(feature = "interop-test")]
mod interop_test;
#[cfg(feature = "regex")]
mod regexp;
mod socket;
#[cfg(feature = "sqlite")]
mod sqlite;
mod testing;
mod time;
#[cfg(feature = "toml")]
mod tomlcfg;
#[cfg(feature = "ui")]
mod ui;
mod util;

/// a value crossing the boundary between the VM and a library
#[derive(Debug, Clone, PartialEq)]
pub enum LibValue {
    Void,
    /// the program's `nil`
    Nil,
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Array(Vec<LibValue>),
    /// key/value pairs in insertion order
    Map(Vec<(LibValue, LibValue)>),
    /// a struct: the program's own (a library gets one when it is passed in) or one the module
    /// declares in `structs` (a library hands one back). fields by name, so a library that
    /// reads any value (`@json.stringify`) sees the names, and the VM can rebuild the struct
    Struct { name: String, fields: Vec<(String, LibValue)> },
    /// an enum value, as the text the program would print for it
    Enum(String),
    /// a function the program passed in (`win.onClose(...)`). the library keeps the number and
    /// never calls the function itself: it asks the VM with `queue_handler`, and the VM runs it
    Handler(u64),
    /// a value of an enum the program declares, handed back by a library: the enum's name and the
    /// variant's name (`("Align", "Center")`). the VM finds the enum by name
    Variant(String, String),
    /// a value of an enum variant WITH fields (`Antialias.MSAA(2)`): the enum's name, the variant's
    /// name, its fields in order, and the text the program prints for it (what `Enum` carries)
    Data { enum_name: String, variant: String, fields: Vec<LibValue>, text: String },
    /// a value a library can not look inside: "fn", "task", or "deep" (nested too deeply,
    /// does it contain itself?)
    Opaque(&'static str),
}

impl LibValue {
    /// a struct value with its fields in declaration order
    pub fn record(name: &str, fields: Vec<(&str, LibValue)>) -> LibValue {
        LibValue::Struct { name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() }
    }
}

/// what the VM tells a call about where it happens
pub struct CallCtx<'a> {
    /// the script file that made the call (relative paths are relative to its folder)
    pub caller_file: Option<&'a str>,
    /// the line of the call in that file (0 when unknown)
    pub caller_line: u32,
}

/// a failure to do the job. becomes a runtime error, which the program can `catch`.
#[derive(Debug)]
pub struct LibError {
    /// `"ps.run"`, `"http.get"`: where it came from
    pub function: &'static str,
    pub reason: String,
    /// the file or folder involved, for IO errors: shown as `function("path"): reason`
    pub path: Option<String>,
}

impl LibError {
    pub fn new(function: &'static str, reason: impl Into<String>) -> LibError {
        LibError { function, reason: reason.into(), path: None }
    }

    /// an error about a path (`@file.read("a.txt"): no such file or directory`)
    pub fn io(function: &'static str, path: &str, reason: impl Into<String>) -> LibError {
        LibError { function, reason: reason.into(), path: Some(path.to_string()) }
    }
}

/// how a library shows up in a program
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// always there, written with `@` (`@file.read`): part of what the engine gives for free
    Core,
    /// needs `attach #name`, written without `@` (`ps.run`)
    Attach,
}

pub type LibFn = fn(&CallCtx, Vec<LibValue>) -> Result<LibValue, LibError>;

/// one overload of one function. a name with several shapes (`run(cmd)`, `run(cmd, timeout)`)
/// is several `NativeFn` with the same `name`, tried in order.
pub struct NativeFn {
    pub name: &'static str,
    /// `"(string, int) -> PsResult"`. types: int, float, bool, string, void, array<T>, map<K, V>,
    /// or the name of one of the module's structs
    pub sig: &'static str,
    pub doc: &'static str,
    pub call: LibFn,
}

/// a field of a native object: `win.background`, `red.x`. the program never holds the value:
/// each read is a call of `get`, each write a call of `set`, so the library always has the
/// current value and the program always sees it
pub struct NativeField {
    pub name: &'static str,
    /// the function of the module that reads it: `(Object) -> T`. its return type is the field's type
    pub get: &'static str,
    /// the function that writes it: `(Object, T) -> void`. `None` means the field is read-only
    pub set: Option<&'static str>,
}

/// a struct the library declares whose fields and methods are the library's own: the program
/// holds a small handle (the struct's data), and the engine turns every use into a call of the
/// module's functions. nothing in the VM knows about it: `red.x = 1.0` is `ui._setX(red, 1.0)`.
/// only programs that install the library see it, so a program's own `struct Window` is safe.
pub struct NativeObject {
    /// the struct's name in the program, one of the module's `structs` (`"Window"`)
    pub name: &'static str,
    pub fields: &'static [NativeField],
    /// the methods, as (name in the program, function of the module). `win.rect(...)` is
    /// `ui.rect(win, ...)`: the first parameter of the function is the object. the name and the
    /// function differ when two objects have a method of the same name (`box.mouseDown` is
    /// `ui.shapeMouseDown`)
    pub methods: &'static [(&'static str, &'static str)],
}

pub struct NativeModule {
    pub kind: Kind,
    /// the namespace, and the name in `attach #name`
    pub name: &'static str,
    /// what the library is for, shown by the editor
    pub doc: &'static str,
    /// spg source of the structs the calls return. the engine puts them in any program that
    /// installs the library, and the editor reads the same text for completions
    pub structs: &'static [&'static str],
    /// the structs above whose fields and methods are served by the library (see `NativeObject`)
    pub objects: &'static [NativeObject],
    pub functions: &'static [NativeFn],
}

/// every native library this build has. adding one = one line in `modules`.
/// the heavy ones are behind features (see Cargo.toml): a build without them lists fewer
pub fn modules() -> &'static [&'static NativeModule] {
    static LIST: std::sync::OnceLock<Vec<&'static NativeModule>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        #[allow(unused_mut)]
        let mut list: Vec<&'static NativeModule> = vec![
            &ps::MODULE,
            &file::MODULE,
            &json::MODULE,
            &time::MODULE,
            &chars::MODULE,
            &testing::MODULE,
            &socket::MODULE,
            &cmd::MODULE,
            &json5lib::MODULE,
        ];
        #[cfg(feature = "http")]
        list.push(&http::MODULE);
        #[cfg(feature = "regex")]
        list.push(&regexp::MODULE);
        #[cfg(feature = "crypto")]
        list.push(&crypto::MODULE);
        #[cfg(feature = "csv")]
        list.push(&csvtext::MODULE);
        #[cfg(feature = "toml")]
        list.push(&tomlcfg::MODULE);
        #[cfg(feature = "sqlite")]
        list.push(&sqlite::MODULE);
        #[cfg(feature = "ui")]
        list.push(&ui::MODULE);
        #[cfg(feature = "interop-test")]
        list.push(&interop_test::MODULE);
        #[cfg(feature = "gl")]
        list.push(&gl::MODULE);
        #[cfg(feature = "gl")]
        list.push(&mat4lib::MODULE);
        list
    })
    .as_slice()
}

/// the native library called `name`, if there is one
pub fn module(name: &str) -> Option<&'static NativeModule> {
    modules().iter().copied().find(|m| m.name == name)
}

/// every function of every library, each with its global index (what the bytecode stores)
pub fn all_functions() -> Vec<(u16, &'static NativeModule, &'static NativeFn)> {
    let mut out = Vec::new();
    for m in modules().iter().copied() {
        for f in m.functions {
            out.push((out.len() as u16, m, f));
        }
    }
    out
}

/// the function behind a global index (no allocation: this runs on every library call)
pub fn function(index: u16) -> Option<(&'static NativeModule, &'static NativeFn)> {
    // built once: the VM looks a function up on every call, so a scan over the modules is too slow
    static TABLE: std::sync::OnceLock<Vec<(&'static NativeModule, &'static NativeFn)>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut out = Vec::new();
        for m in modules().iter().copied() {
            for f in m.functions {
                out.push((m, f));
            }
        }
        out
    });
    table.get(index as usize).copied()
}

thread_local! {
    static HANDLERS: std::cell::RefCell<Vec<(u64, Vec<LibValue>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// asks the VM to run the handler `id` (a `LibValue::Handler` the library was given) with
/// `args`, once the library call in progress returns. handlers run in the order they were queued
pub fn queue_handler(id: u64, args: Vec<LibValue>) {
    HANDLERS.with(|queue| queue.borrow_mut().push((id, args)));
}

/// the handlers queued since the last call, in order, each with its arguments. the VM takes
/// them after each library call
/// true when a library has asked for handlers to run. a cheap check, so the VM can skip `take_handlers`
pub fn handlers_pending() -> bool {
    HANDLERS.with(|queue| !queue.borrow().is_empty())
}

pub fn take_handlers() -> Vec<(u64, Vec<LibValue>)> {
    HANDLERS.with(|queue| std::mem::take(&mut *queue.borrow_mut()))
}

pub fn index_of(module: &str, function: &str) -> Option<u16> {
    all_functions().into_iter().find(|(_, m, f)| m.name == module && f.name == function).map(|(i, _, _)| i)
}

/// `#> safe-party`: set once by the CLI from the entry file's header
pub use ps::set_safe_party;

/// `Vm::new` calls this so `@time.elapsed` counts from when the program started
pub use time::mark_program_start;

/// `attach #test`: the checks of the running program, for the CLI to report at the end
pub use testing::{take_report as take_test_report, TestFailure, TestReport};
