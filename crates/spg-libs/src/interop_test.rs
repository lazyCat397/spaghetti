//! Passo B: interop contract tests (`attach #interop`). Built only with the
//! `interop-test` feature. Each function checks one Rust-Spaghetti boundary.
//!
//! Native objects follow the `ui` model: the program holds a struct with an `id`, and the
//! library keeps the real value in a registry keyed by that id.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::{CallCtx, Kind, LibError, LibValue, NativeFn, NativeModule, NativeObject};

pub static MODULE: NativeModule = NativeModule {
    kind: Kind::Attach,
    name: "interop",
    doc: "interop contract tests (test build only)",
    structs: &[
        "struct NativeProbe {\n    public value: int,\n    public label: string\n}\n",
        "struct Mat4Probe {\n    id: int\n}\n",
    ],
    objects: &[NativeObject {
        name: "Mat4Probe",
        fields: &[],
        methods: &[("trace", "trace")],
    }],
    functions: &[
        NativeFn { name: "readUniforms", sig: "(u: any) -> string", doc: "B1", call: read_uniforms },
        NativeFn { name: "readHolder", sig: "(h: any) -> string", doc: "B2a", call: read_holder },
        NativeFn { name: "fail", sig: "(message: string) -> int", doc: "B3", call: fail },
        NativeFn { name: "probe", sig: "(n: int) -> NativeProbe", doc: "B4", call: probe },
        NativeFn { name: "identity", sig: "() -> Mat4Probe", doc: "B2b: makes a Mat4Probe", call: identity },
        NativeFn { name: "trace", sig: "(m: Mat4Probe) -> float", doc: "B2b: sum of the diagonal", call: trace },
        NativeFn { name: "created", sig: "() -> int", doc: "B2b: how many Mat4Probe were made", call: created },
        NativeFn { name: "inspect", sig: "(t: any) -> string", doc: "B2b: reads time and model from a struct", call: inspect },
    ],
};

const IDENTITY: [f64; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

#[derive(Default)]
struct Mats {
    created: i64,
    items: HashMap<i64, [f64; 16]>,
}

thread_local! {
    static MATS: RefCell<Mats> = RefCell::new(Mats::default());
}

fn field<'a>(value: &'a LibValue, name: &str) -> Option<&'a LibValue> {
    match value {
        LibValue::Struct { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn get_float(v: &LibValue, name: &str, f: &'static str) -> Result<f64, LibError> {
    match field(v, name) {
        Some(LibValue::Float(x)) => Ok(*x),
        _ => Err(LibError::new(f, format!("field {name} missing or not a float"))),
    }
}

fn get_int(v: &LibValue, name: &str, f: &'static str) -> Result<i64, LibError> {
    match field(v, name) {
        Some(LibValue::Int(x)) => Ok(*x),
        _ => Err(LibError::new(f, format!("field {name} missing or not an int"))),
    }
}

fn get_str(v: &LibValue, name: &str, f: &'static str) -> Result<String, LibError> {
    match field(v, name) {
        Some(LibValue::Str(s)) => Ok(s.clone()),
        _ => Err(LibError::new(f, format!("field {name} missing or not a string"))),
    }
}

// the id of a Mat4Probe handle: the struct must be the right type and carry an int `id`
fn mat_id(v: &LibValue, f: &'static str) -> Result<i64, LibError> {
    match v {
        LibValue::Struct { name, .. } if name == "Mat4Probe" => get_int(v, "id", f),
        LibValue::Struct { name, .. } => Err(LibError::new(f, format!("expected a Mat4Probe, got a {name}"))),
        _ => Err(LibError::new(f, "expected a Mat4Probe, got a value of another type")),
    }
}

// looks the object up by id: a handle whose id is not in the registry is invalid
fn trace_of(id: i64, f: &'static str) -> Result<f64, LibError> {
    MATS.with(|m| {
        let m = m.borrow();
        match m.items.get(&id) {
            Some(mat) => Ok(mat[0] + mat[5] + mat[10] + mat[15]),
            None => Err(LibError::new(f, format!("invalid Mat4Probe: id {id} does not exist"))),
        }
    })
}

// B1: a native function receives a user struct (sig type `any`) and reads its fields by name
fn read_uniforms(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    let f = "interop.readUniforms";
    let u = &args[0];
    let time = get_float(u, "time", f)?;
    let count = get_int(u, "count", f)?;
    let name = get_str(u, "name", f)?;
    Ok(LibValue::Str(format!("time={time} count={count} name={name}")))
}

// B2a: a user struct holds a plain native struct value
fn read_holder(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    let f = "interop.readHolder";
    let h = &args[0];
    let probe = field(h, "probe").ok_or_else(|| LibError::new(f, "field probe missing"))?;
    let value = get_int(probe, "value", f)?;
    let label = get_str(probe, "label", f)?;
    Ok(LibValue::Str(format!("value={value} label={label}")))
}

// B3: a Rust failure with a message, which the program must catch
fn fail(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    let message = match &args[0] {
        LibValue::Str(s) => s.clone(),
        _ => "no message".to_string(),
    };
    Err(LibError::new("interop.fail", message))
}

// B4: the library hands back a struct with fields the program can read
fn probe(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    let n = match args[0] {
        LibValue::Int(n) => n,
        _ => 0,
    };
    Ok(LibValue::record(
        "NativeProbe",
        vec![("value", LibValue::Int(n)), ("label", LibValue::Str(format!("probe-{n}")))],
    ))
}

// B2b: makes a new object, keeps the real value in the registry, gives back the handle
fn identity(_: &CallCtx, _: Vec<LibValue>) -> Result<LibValue, LibError> {
    let id = MATS.with(|m| {
        let mut m = m.borrow_mut();
        m.created += 1;
        let id = m.created;
        m.items.insert(id, IDENTITY);
        id
    });
    Ok(LibValue::record("Mat4Probe", vec![("id", LibValue::Int(id))]))
}

// the method `m.trace()`: the object is the first argument, found by its id
fn trace(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    let f = "interop.trace";
    let id = mat_id(&args[0], f)?;
    Ok(LibValue::Float(trace_of(id, f)?))
}

fn created(_: &CallCtx, _: Vec<LibValue>) -> Result<LibValue, LibError> {
    Ok(LibValue::Int(MATS.with(|m| m.borrow().created)))
}

// B2b: a user struct with `time` and `model`; `model` must be a live Mat4Probe. the handle
// is read, never rebuilt: the id goes to the registry and the object is found there
fn inspect(_: &CallCtx, args: Vec<LibValue>) -> Result<LibValue, LibError> {
    let f = "interop.inspect";
    let t = &args[0];
    let time = get_float(t, "time", f)?;
    let model = field(t, "model").ok_or_else(|| LibError::new(f, "field model missing"))?;
    let id = mat_id(model, f)?;
    let trace = trace_of(id, f)?;
    Ok(LibValue::Str(format!("time={time} model={id} trace={trace}")))
}
