//! the boundary with the native libraries (`spg-libs`): the VM's values go in as plain
//! `LibValue`s, the answer comes back and becomes a VM value again. a library never sees
//! the VM, and the VM never knows what a library does. that's the whole deal.

use crate::value::Closure;
use std::cell::RefCell;
use std::rc::Rc;

use spg_libs::{CallCtx, LibValue};

use crate::chunk::Program;
use crate::error::RuntimeError;
use crate::value::{Shape, SpgMap, Value};

/// how deep a value is followed before it counts as "contains itself"
const MAX_DEPTH: usize = 512;

/// runs function number `index` of the library registry. `caller_file` is the script that
/// made the call (a library may resolve relative paths from its folder).
pub fn call(
    program: &Program,
    index: u16,
    args: &mut Vec<Value>,
    handlers: &mut Vec<Rc<Closure>>,
    caller_file: Option<&str>,
    caller_line: u32,
) -> Result<Value, RuntimeError> {
    // a function of a native binary: its index is past the static libraries
    let Some((module, function)) = spg_libs::function(index) else {
        return call_native_binary(index, args);
    };
    // `@json.stringify` and `@json.pretty` read the VM's values themselves: a cycle is only visible where the
    // values live (a plain copy has no identity), and the text is written without a copy of the whole value
    if module.name == "json" && (function.name == "stringify" || function.name == "pretty") && !args.is_empty() {
        let pretty = function.name == "pretty";
        let label = if pretty { "@json.pretty" } else { "@json.stringify" };
        // the checker passes the static shape of the value as a second argument, when the value holds a u64 or an f32
        let shape = match args.get(1) {
            Some(Value::String(text)) => Shape::parse(text.as_str()),
            _ => Shape::Plain,
        };
        let text = crate::serial::json_text_shaped(&args[0], pretty, &shape).map_err(|e| match e {
            crate::serial::JsonError::Reason(reason) => RuntimeError::Process { function: label, reason },
            crate::serial::JsonError::TooLarge { limit } => RuntimeError::OutputTooLarge { limit },
        })?;
        return Ok(Value::String(Rc::new(text)));
    }
    // a function passed straight to the library becomes a handler: the VM keeps the closure and
    // the library keeps its number (see `spg_libs::queue_handler`)
    let args: Vec<LibValue> = args
        .drain(..)
        .map(|v| match v {
            Value::Func(closure) => {
                handlers.push(closure);
                LibValue::Handler((handlers.len() - 1) as u64)
            }
            other => to_lib(other, 0),
        })
        .collect();
    let answer = (function.call)(&CallCtx { caller_file, caller_line }, args).map_err(|e| match e.path {
        Some(path) => RuntimeError::Io { function: e.function, path, reason: e.reason },
        None => RuntimeError::Process { function: e.function, reason: e.reason },
    })?;
    from_lib(program, answer, function.name)
}

/// a VM value as a plain one. never fails: what a library can not look inside becomes `Opaque`
fn to_lib(value: Value, depth: usize) -> LibValue {
    if depth > MAX_DEPTH {
        return LibValue::Opaque("deep");
    }
    match value {
        Value::Nil => LibValue::Nil,
        Value::Void => LibValue::Void,
        Value::Int(n) => LibValue::Int(n),
        Value::Float(x) => LibValue::Float(x),
        Value::Bool(b) => LibValue::Bool(b),
        Value::String(s) => LibValue::Str(s.to_string()),
        // a tuple reaches a library as the list of its items (libraries have no tuples)
        Value::Array(items) | Value::Tuple(items) => {
            LibValue::Array(items.borrow().iter().cloned().map(|v| to_lib(v, depth + 1)).collect())
        }
        Value::MarkedTuple(m) => LibValue::Array(m.items.borrow().iter().cloned().map(|v| to_lib(v, depth + 1)).collect()),
        Value::Map(map) => LibValue::Map(
            map.borrow().entries().iter().map(|(k, v)| (to_lib(k.clone(), depth + 1), to_lib(v.clone(), depth + 1))).collect(),
        ),
        Value::Struct(s) => {
            let guard = s.borrow();
            let (def, values) = &*guard;
            LibValue::Struct {
                name: def.name.to_string(),
                fields: def.field_names.iter().zip(values.iter()).map(|(n, v)| (n.to_string(), to_lib(v.clone(), depth + 1))).collect(),
            }
        }
        Value::Enum(..) => LibValue::Enum(value.to_string()),
        Value::Data(d) => {
            let (enum_name, variant) = crate::value::enum_and_variant_names(d.def, d.variant);
            LibValue::Data {
                enum_name,
                variant,
                fields: d.fields.iter().map(|f| to_lib(f.clone(), depth + 1)).collect(),
                text: Value::Data(d.clone()).to_string(),
            }
        }
        Value::Func(_) => LibValue::Opaque("fn"),
        // a cell is never seen by user code: its contents are what a value means
        Value::Cell(cell) => to_lib(cell.borrow().clone(), depth),
        Value::Task(_) => LibValue::Opaque("task"),
    }
}

/// a call of a native binary's function. `use` checked the signature: every argument and the
/// result are `int` for now
/// a value as it crosses to a native binary: an int, a float as its bits, a bool as 0 or 1
pub fn to_abi(value: Value) -> Result<i64, RuntimeError> {
    match value {
        Value::Int(n) => Ok(n),
        Value::Float(f) => Ok(f.to_bits() as i64),
        Value::Bool(b) => Ok(b as i64),
        other => Err(RuntimeError::TypeMismatch { expected: "int, float or bool", found: other.type_name() }),
    }
}

/// a result back from a native binary, read as the kind its signature declares. a string result
/// is copied out of the binary's record, and the binary frees its own memory
pub fn from_abi(raw: i64, kind: spg_libs::dynamic::Kind) -> Value {
    use spg_libs::dynamic::{Kind, StrOut};
    match kind {
        Kind::Int => Value::Int(raw),
        Kind::Float => Value::Float(f64::from_bits(raw as u64)),
        Kind::Bool => Value::Bool(raw != 0),
        Kind::String => {
            if raw == 0 {
                return Value::String(std::rc::Rc::new(String::new()));
            }
            let out = raw as *mut StrOut;
            // SAFETY: a string result is a StrOut the binary built; it stays valid until its own
            // `free` runs, and that happens only after the bytes are copied
            let text = unsafe {
                let bytes = std::slice::from_raw_parts((*out).ptr, (*out).len);
                let text = String::from_utf8_lossy(bytes).into_owned();
                ((*out).free)(out);
                text
            };
            Value::String(std::rc::Rc::new(text))
        }
        Kind::Void => Value::Void,
    }
}

/// a call to a native binary's function with its argument values. a string argument is handed over
/// as a record that points at its text, and the text is kept alive until the call returns
pub fn call_native_values(index: u16, args: Vec<Value>) -> Result<Value, RuntimeError> {
    use spg_libs::dynamic::StrIn;
    let mut raw = Vec::with_capacity(args.len());
    // the records and the texts they point at live until the call returns, so the addresses are valid
    let mut records: Vec<Box<StrIn>> = Vec::new();
    let mut texts: Vec<std::rc::Rc<String>> = Vec::new();
    for arg in args {
        match arg {
            Value::String(text) => {
                let record = Box::new(StrIn { ptr: text.as_ptr(), len: text.len() });
                raw.push(&*record as *const StrIn as i64);
                records.push(record);
                texts.push(text);
            }
            other => raw.push(to_abi(other)?),
        }
    }
    let answer = spg_libs::dynamic::call(index, &raw);
    drop(records);
    drop(texts);
    match answer {
        Some(Ok((n, kind))) => Ok(from_abi(n, kind)),
        Some(Err(reason)) => Err(RuntimeError::Process { function: "native", reason }),
        None => Err(RuntimeError::Process { function: "lib", reason: format!("internal: no library function #{index}") }),
    }
}

fn call_native_binary(index: u16, args: &mut Vec<Value>) -> Result<Value, RuntimeError> {
    call_native_values(index, args.drain(..).collect())
}

fn from_lib(program: &Program, value: LibValue, function: &'static str) -> Result<Value, RuntimeError> {
    Ok(match value {
        LibValue::Void => Value::Void,
        LibValue::Nil => Value::Nil,
        LibValue::Int(n) => Value::Int(n),
        LibValue::Float(x) => Value::Float(x),
        LibValue::Bool(b) => Value::Bool(b),
        LibValue::Str(s) => Value::String(Rc::new(s)),
        LibValue::Array(items) => Value::Array(Rc::new(RefCell::new(
            items.into_iter().map(|i| from_lib(program, i, function)).collect::<Result<Vec<_>, _>>()?,
        ))),
        LibValue::Map(pairs) => {
            let mut map = SpgMap::default();
            for (k, v) in pairs {
                map.insert(from_lib(program, k, function)?, from_lib(program, v, function)?);
            }
            Value::Map(Rc::new(RefCell::new(map)))
        }
        LibValue::Struct { name, mut fields } => {
            let internal = |reason: String| RuntimeError::Process { function, reason };
            let def = program
                .struct_defs
                .iter()
                .find(|d| d.name == name)
                .cloned()
                .ok_or_else(|| internal(format!("{name} is not declared (internal error)")))?;
            // the library names its fields; the program's declaration decides the order
            let mut values = Vec::with_capacity(def.field_names.len());
            for field in def.field_names.iter() {
                let field = field.to_string();
                let at = fields
                    .iter()
                    .position(|(n, _)| *n == field)
                    .ok_or_else(|| internal(format!("{name} has no value for `{field}` (internal error)")))?;
                let (_, v) = fields.remove(at);
                values.push(from_lib(program, v, function)?);
            }
            Value::Struct(Rc::new(RefCell::new((def, values))))
        }
        LibValue::Variant(enum_name, variant) => crate::value::enum_value_by_name(&enum_name, &variant).ok_or_else(|| {
            RuntimeError::Process { function, reason: format!("internal: the program has no {enum_name}.{variant}") }
        })?,
        LibValue::Data { enum_name, variant, fields, .. } => {
            let mut values = Vec::with_capacity(fields.len());
            for field in fields {
                values.push(from_lib(program, field, function)?);
            }
            crate::value::enum_data_by_name(&enum_name, &variant, values).ok_or_else(|| {
                RuntimeError::Process { function, reason: format!("internal: the program has no {enum_name}.{variant}") }
            })?
        }
        LibValue::Enum(_) | LibValue::Opaque(_) | LibValue::Handler(_) => {
            return Err(RuntimeError::Process { function, reason: "a library can not hand back this kind of value".to_string() })
        }
    })
}

/// a value a library hands back to a handler call (an argument of `queue_handler`)
pub fn from_handler_arg(program: &Program, value: LibValue) -> Result<Value, RuntimeError> {
    from_lib(program, value, "handler")
}
