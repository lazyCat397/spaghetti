//! `@json.stringify` and `@json.pretty` over the VM's own values. the JSON text is written by an explicit work
//! list, not by recursion. the values are read where they live, so a container that is open on the path from the
//! root (a cycle) is an error, and a container that is shared (a DAG) is written in full at each place. the text
//! has the same limit as a print (16 MiB), checked while it is built. the text of each kind is the one the
//! reference writer (`spg_libs::json_stringify`) writes; the unit tests below compare the two.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::rc::Rc;

use crate::value::{format_f32, format_u64, item_shape, ArrayRef, MapRef, Shape, StructRef, Value, PRINT_LIMIT_BYTES};

/// why a value has no JSON text
#[derive(Debug, Clone, PartialEq)]
pub enum JsonError {
    /// the value has no JSON form, or contains itself: the reason, as the library reports it
    Reason(String),
    /// the text would be longer than `limit` bytes
    TooLarge { limit: usize },
}

const CIRCULAR: &str = "circular reference (a value contains itself)";

/// one step of the text being built. a container is written as a cursor, and goes back on the list until all its
/// parts are written
enum Job {
    /// a value still to write, the level of the line it is on (`pretty` indents by level), and the shape of
    /// its numbers: a u64 is written unsigned and an f32 as its own text, as print writes them
    Value(Value, usize, Shape),
    /// the end of a container: it is no longer one of the open containers on the path
    Leave(usize),
    /// the next item of an array or tuple: its level, the shape of its items (`inner`, see item_shape), and
    /// whether it is a tuple
    Items(ArrayRef, usize, usize, Shape, bool),
    /// the next entry of a map: its level, and the shapes of its keys and of its values
    Entries(MapRef, usize, usize, Shape, Shape),
    /// the next field of a struct, and its level
    Fields(StructRef, usize, usize),
}

fn newline(out: &mut String, pretty: bool, level: usize) {
    if pretty {
        out.push('\n');
        for _ in 0..level {
            out.push_str("  ");
        }
    }
}

/// a map key's text: a string, an int, a bool, a float or an enum (the rule of the reference writer).
/// `shape` is the key type's: a u64 key is unsigned, an f32 key is its own text
fn key_text(k: &Value, shape: &Shape) -> Result<String, JsonError> {
    Ok(match k {
        Value::String(s) => s.to_string(),
        Value::Int(n) if *shape == Shape::U64 => format_u64(*n),
        Value::Int(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Float(x) if *shape == Shape::F32 => format_f32(*x),
        Value::Float(x) => x.to_string(),
        Value::Enum(..) | Value::Data(_) => k.to_string(),
        Value::Cell(cell) => {
            let inner = cell.borrow().clone();
            key_text(&inner, shape)?
        }
        _ => return Err(JsonError::Reason("a map key has no JSON form".to_string())),
    })
}

/// the JSON text of `v` (`pretty`: one item per line, two spaces per level), numbers read as the plain values they are
// mantida para uso futuro
#[allow(dead_code)]
pub fn json_text(v: &Value, pretty: bool) -> Result<String, JsonError> {
    json_text_shaped(v, pretty, &Shape::Plain)
}

/// the JSON text of `v`, with its numbers read by `shape`: the static type's shape (see Shape). a u64 comes out
/// unsigned (an int of the same bits would be negative), and an f32 as its own shortest text, not as the f64 it is stored in
pub fn json_text_shaped(v: &Value, pretty: bool, shape: &Shape) -> Result<String, JsonError> {
    let mut out = String::new();
    let mut open: HashSet<usize> = HashSet::new();
    let mut stack: Vec<Job> = vec![Job::Value(v.clone(), 0, shape.clone())];
    while let Some(job) = stack.pop() {
        match job {
            Job::Leave(key) => {
                open.remove(&key);
            }
            Job::Items(items, next, level, inner, tuple) => {
                let item = items.borrow().get(next).cloned();
                match item {
                    Some(item) => {
                        if next > 0 {
                            out.push(',');
                        }
                        newline(&mut out, pretty, level + 1);
                        let item_shape = item_shape(&inner, tuple, next).clone();
                        stack.push(Job::Items(items.clone(), next + 1, level, inner.clone(), tuple));
                        stack.push(Job::Value(item, level + 1, item_shape));
                    }
                    None => {
                        newline(&mut out, pretty, level);
                        out.push(']');
                    }
                }
            }
            Job::Entries(map, next, level, kshape, vshape) => {
                let entry = map.borrow().entries().get(next).cloned();
                match entry {
                    Some((k, v)) => {
                        let key = key_text(&k, &kshape)?;
                        if next > 0 {
                            out.push(',');
                        }
                        newline(&mut out, pretty, level + 1);
                        spg_libs::json_quote(&key, &mut out);
                        out.push(':');
                        if pretty {
                            out.push(' ');
                        }
                        stack.push(Job::Entries(map.clone(), next + 1, level, kshape.clone(), vshape.clone()));
                        stack.push(Job::Value(v, level + 1, vshape));
                    }
                    None => {
                        newline(&mut out, pretty, level);
                        out.push('}');
                    }
                }
            }
            Job::Fields(s, next, level) => {
                // the name is written from the struct itself, while it is borrowed
                let part = {
                    let b = s.borrow();
                    match (b.0.field_names.get(next), b.1.get(next)) {
                        (Some(name), Some(value)) => Some((
                            name.to_string(),
                            value.clone(),
                            b.0.field_shapes.get(next).cloned().unwrap_or(Shape::Plain),
                        )),
                        _ => None,
                    }
                };
                match part {
                    Some((name, value, shape)) => {
                        if next > 0 {
                            out.push(',');
                        }
                        newline(&mut out, pretty, level + 1);
                        spg_libs::json_quote(&name, &mut out);
                        out.push(':');
                        if pretty {
                            out.push(' ');
                        }
                        stack.push(Job::Fields(s.clone(), next + 1, level));
                        stack.push(Job::Value(value, level + 1, shape));
                    }
                    None => {
                        newline(&mut out, pretty, level);
                        out.push('}');
                    }
                }
            }
            Job::Value(value, level, shape) => match value {
                Value::Nil => out.push_str("null"),
                Value::Int(n) => {
                    if shape == Shape::U64 {
                        out.push_str(&format_u64(n));
                    } else {
                        let _ = write!(out, "{}", n);
                    }
                }
                Value::Float(x) => {
                    if !x.is_finite() {
                        return Err(JsonError::Reason(format!("{} has no JSON form (JSON has no NaN or infinity)", x)));
                    }
                    if shape == Shape::F32 {
                        // the f32 text: shortest, the number a reader of f32 gets back
                        out.push_str(&format_f32(x));
                    } else {
                        // `{:?}` keeps `1.0` a float
                        let _ = write!(out, "{:?}", x);
                    }
                }
                Value::Bool(b) => out.push_str(if b { "true" } else { "false" }),
                Value::String(s) => spg_libs::json_quote(&s, &mut out),
                // an enum value (and a variant with fields) is written as its text, as a string
                Value::Enum(..) | Value::Data(_) => spg_libs::json_quote(&value.to_string(), &mut out),
                Value::Void => return Err(JsonError::Reason("void has no JSON form".to_string())),
                Value::Func(_) => return Err(JsonError::Reason("a function has no JSON form".to_string())),
                Value::Task(_) => return Err(JsonError::Reason("a task has no JSON form (call .wait() first)".to_string())),
                Value::Cell(cell) => {
                    let inner = cell.borrow().clone();
                    stack.push(Job::Value(inner, level, shape));
                }
                // a tuple is a JSON array: JSON has no tuples. its shape is one per position (Shape::Tuple);
                // an array's shape is its items' (Shape::Array)
                // a marked tuple: its items as a plain tuple, with the shape its tags give (see MarkedTuple::shape)
                Value::MarkedTuple(m) => {
                    stack.push(Job::Value(Value::Tuple(m.items.clone()), level, m.shape()));
                }
                Value::Array(items) | Value::Tuple(items) => {
                    let key = Rc::as_ptr(&items) as usize;
                    if open.contains(&key) {
                        return Err(JsonError::Reason(CIRCULAR.to_string()));
                    }
                    if items.borrow().is_empty() {
                        out.push_str("[]");
                    } else {
                        let tuple = matches!(shape, Shape::Tuple(_));
                        let inner = match &shape {
                            Shape::Tuple(_) => shape.clone(),
                            Shape::Array(elem) => (**elem).clone(),
                            _ => Shape::Plain,
                        };
                        out.push('[');
                        open.insert(key);
                        stack.push(Job::Leave(key));
                        stack.push(Job::Items(items, 0, level, inner, tuple));
                    }
                }
                Value::Map(m) => {
                    let key = Rc::as_ptr(&m) as usize;
                    if open.contains(&key) {
                        return Err(JsonError::Reason(CIRCULAR.to_string()));
                    }
                    if m.borrow().len() == 0 {
                        out.push_str("{}");
                    } else {
                        let (kshape, vshape) = match &shape {
                            Shape::Map(k, v) => ((**k).clone(), (**v).clone()),
                            _ => (Shape::Plain, Shape::Plain),
                        };
                        out.push('{');
                        open.insert(key);
                        stack.push(Job::Leave(key));
                        stack.push(Job::Entries(m, 0, level, kshape, vshape));
                    }
                }
                Value::Struct(s) => {
                    let key = Rc::as_ptr(&s) as usize;
                    if open.contains(&key) {
                        return Err(JsonError::Reason(CIRCULAR.to_string()));
                    }
                    if s.borrow().1.is_empty() {
                        out.push_str("{}");
                    } else {
                        out.push('{');
                        open.insert(key);
                        stack.push(Job::Leave(key));
                        stack.push(Job::Fields(s, 0, level));
                    }
                }
            },
        }
        if out.len() > PRINT_LIMIT_BYTES {
            return Err(JsonError::TooLarge { limit: PRINT_LIMIT_BYTES });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spg_libs::LibValue;
    use std::cell::RefCell;

    fn s(text: &str) -> Value {
        Value::String(Rc::new(text.to_string()))
    }

    fn arr(items: Vec<Value>) -> Value {
        Value::Array(Rc::new(RefCell::new(items)))
    }

    /// the same plain value, as the reference writer reads it
    fn reference(v: &LibValue, pretty: bool) -> String {
        spg_libs::json_stringify(v, pretty).unwrap()
    }

    #[test]
    fn scalars_and_arrays_match_the_reference_writer() {
        let vm = arr(vec![Value::Int(-3), Value::Float(1.0), Value::Float(9.5), Value::Bool(true), s("a\"b\n\u{1}"), Value::Nil]);
        let plain = LibValue::Array(vec![
            LibValue::Int(-3),
            LibValue::Float(1.0),
            LibValue::Float(9.5),
            LibValue::Bool(true),
            LibValue::Str("a\"b\n\u{1}".to_string()),
            LibValue::Nil,
        ]);
        for pretty in [false, true] {
            assert_eq!(json_text(&vm, pretty).unwrap(), reference(&plain, pretty));
        }
        let empty = arr(vec![]);
        assert_eq!(json_text(&empty, true).unwrap(), "[]");
    }

    #[test]
    fn nested_arrays_match_the_reference_writer() {
        let vm = arr(vec![arr(vec![Value::Int(1), Value::Int(2)]), arr(vec![]), arr(vec![Value::Int(3)])]);
        let plain = LibValue::Array(vec![
            LibValue::Array(vec![LibValue::Int(1), LibValue::Int(2)]),
            LibValue::Array(vec![]),
            LibValue::Array(vec![LibValue::Int(3)]),
        ]);
        for pretty in [false, true] {
            assert_eq!(json_text(&vm, pretty).unwrap(), reference(&plain, pretty));
        }
    }

    #[test]
    fn a_value_that_contains_itself_is_an_error() {
        let cell = Rc::new(RefCell::new(Vec::new()));
        let me = Value::Array(cell.clone());
        cell.borrow_mut().push(me.clone());
        assert_eq!(json_text(&me, false), Err(JsonError::Reason(CIRCULAR.to_string())));
    }

    #[test]
    fn a_shared_value_is_written_in_full_at_each_place() {
        let shared = arr(vec![Value::Int(7), Value::Int(8)]);
        let outer = arr(vec![shared.clone(), shared]);
        assert_eq!(json_text(&outer, false).unwrap(), "[[7,8],[7,8]]");
    }

    #[test]
    fn a_function_or_a_nan_has_no_json_form_with_the_reference_reason() {
        assert_eq!(
            json_text(&Value::Float(f64::NAN), false),
            Err(JsonError::Reason(match spg_libs::json_stringify(&LibValue::Float(f64::NAN), false) {
                Err(reason) => reason,
                Ok(_) => unreachable!(),
            }))
        );
        assert_eq!(json_text(&Value::Void, false), Err(JsonError::Reason("void has no JSON form".to_string())));
    }
}

#[cfg(test)]
mod shape_tests {
    use super::*;
    use std::cell::RefCell;

    fn arr(items: Vec<Value>) -> Value {
        Value::Array(Rc::new(RefCell::new(items)))
    }

    fn tuple(items: Vec<Value>) -> Value {
        Value::Tuple(Rc::new(RefCell::new(items)))
    }

    /// the f32 `x` as the VM stores it: an f64 holding exactly the f32's value
    fn f32_value(x: f32) -> Value {
        Value::Float(x as f64)
    }

    #[test]
    fn a_u64_is_written_unsigned_inside_an_array() {
        let shape = Shape::Array(Box::new(Shape::U64));
        let v = arr(vec![Value::Int(-1), Value::Int(1)]);
        assert_eq!(json_text_shaped(&v, false, &shape).unwrap(), "[18446744073709551615,1]");
    }

    #[test]
    fn an_f32_is_written_as_its_own_shortest_text() {
        assert_eq!(json_text_shaped(&f32_value(0.1), false, &Shape::F32).unwrap(), "0.1");
        // the same value without its shape is the f64 it is stored in: the plain writer keeps that
        assert_eq!(json_text(&f32_value(0.1), false).unwrap(), "0.10000000149011612");
    }

    #[test]
    fn a_tuple_takes_its_shape_position_by_position() {
        let shape = Shape::Tuple(vec![Shape::U64, Shape::F32]);
        let v = tuple(vec![Value::Int(-1), f32_value(0.1)]);
        assert_eq!(json_text_shaped(&v, false, &shape).unwrap(), "[18446744073709551615,0.1]");
    }

    #[test]
    fn a_plain_value_is_written_as_before() {
        // no shape: an int is signed, a float is the f64 text
        assert_eq!(json_text_shaped(&Value::Int(-1), false, &Shape::Plain).unwrap(), "-1");
        assert_eq!(json_text_shaped(&Value::Float(2.0), false, &Shape::Plain).unwrap(), "2.0");
    }

    #[test]
    fn a_shape_does_not_leak_into_items_that_have_none() {
        // array of tuples: the tuple's own positions are shaped, the array's count is not
        let shape = Shape::Array(Box::new(Shape::Tuple(vec![Shape::U64, Shape::Plain])));
        let v = arr(vec![tuple(vec![Value::Int(-1), Value::Int(5)]), tuple(vec![Value::Int(2), Value::Int(-7)])]);
        assert_eq!(json_text_shaped(&v, false, &shape).unwrap(), "[[18446744073709551615,5],[2,-7]]");
    }
}
