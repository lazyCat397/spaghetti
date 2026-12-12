//! the typed side of variadic tuple types. the matching rule (the position automaton, and the ambiguity check
//! that refuses a type split two ways) lives in spg-parser, so the parser refuses such a type wherever it is
//! written; this module adapts the checker's resolved types to it.

pub use spg_parser::variadic::{Element, Repeat};

use crate::typed_ast::Ty;

/// the elements of a resolved variadic tuple type: an element's accepted types are the members of a union
pub fn elements_of(elems: &[(Ty, Repeat)]) -> Vec<Element<Ty>> {
    elems
        .iter()
        .map(|(ty, repeat)| {
            let accepts = match ty {
                Ty::Union(members) => members.clone(),
                other => vec![other.clone()],
            };
            Element { accepts, repeat: *repeat }
        })
        .collect()
}

/// whether a sequence of item types fits the variadic tuple type `elems`
pub fn accepts(elems: &[Element<Ty>], items: &[Ty]) -> bool {
    spg_parser::variadic::accepts(elems, items)
}

/// what the checker can say about a value of type `found` going into a `expected` slot
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fit {
    /// the static types prove it fits
    Yes,
    /// the static types prove it does not fit
    No,
    /// it cannot be proven either way from the types: the fit is checked at run time
    Runtime,
}

/// the static decision. a fixed tuple or a variadic tuple found in a variadic slot is decided at run time when
/// the types do not prove it: a variadic value's length is only known when the program runs
pub fn fit(expected: &Ty, found: &Ty) -> Fit {
    if expected.accepts(found) {
        return Fit::Yes;
    }
    match (expected, found) {
        (Ty::TupleVar(_), Ty::TupleVar(_)) | (Ty::Tuple(_), Ty::TupleVar(_)) => Fit::Runtime,
        // a fixed tuple: its items are known, so the rule decides it now when no value of these types could fit,
        // and at run time when a value of a type like int could fit a sized element (an int may be an i8)
        (Ty::TupleVar(elems), Ty::Tuple(items)) => {
            let elements = elements_of(elems);
            if spg_parser::variadic::accepts(&elements, items) {
                Fit::Yes
            } else if spg_parser::variadic::accepts_by(&elements, items, &|accept: &Ty, found: &Ty| may_fit(accept, found)) {
                Fit::Runtime
            } else {
                Fit::No
            }
        }
        _ => Fit::No,
    }
}

/// whether a value of static type `found` could be a value of `accept` once checked at run time: the same type,
/// an int for a sized int (its range is checked then), or a float for an f32 (exact only, checked then)
fn may_fit(accept: &Ty, found: &Ty) -> bool {
    accept == found
        || (*found == Ty::Int && accept.sized_bounds().is_some())
        || (*found == Ty::Float && *accept == Ty::F32)
}

/// the kind codes of a type the run-time check can tell apart. the codes of a value: `i` int, `f` float, `b` bool,
/// `s` string, and the sized types by range (see spg_parser::variadic::item_codes): `1` i8, `2` i16, `3` i32,
/// `4` u8, `5` u16, `6` u32, `7` f32. a u64 is None: at run time it is the same Value as an int with its sign bit
/// set, so no check can tell `u64` from `int` and the type is refused at run time (the static check still works)
fn kind_codes(ty: &Ty) -> Option<Vec<char>> {
    match ty {
        Ty::Int => Some(vec!['i']),
        Ty::Float => Some(vec!['f']),
        Ty::Bool => Some(vec!['b']),
        Ty::String => Some(vec!['s']),
        Ty::I8 => Some(vec!['1']),
        Ty::I16 => Some(vec!['2']),
        Ty::I32 => Some(vec!['3']),
        Ty::U8 => Some(vec!['4']),
        Ty::U16 => Some(vec!['5']),
        Ty::U32 => Some(vec!['6']),
        Ty::F32 => Some(vec!['7']),
        Ty::Union(members) => {
            let mut codes = Vec::new();
            for m in members {
                codes.extend(kind_codes(m)?);
            }
            Some(codes)
        }
        _ => None,
    }
}

/// the codes of an element for a print-time split (see `Shape::Split` in spg-vm): the run-time codes, with `u`
/// for u64, which a print-time split must tell apart too (a u64 is an int at run time, so any int may be one).
/// None for a type no code tells apart, such as a struct or an array
pub fn shape_codes(ty: &Ty) -> Option<Vec<char>> {
    match ty {
        Ty::U64 => Some(vec!['u']),
        Ty::Union(members) => {
            let mut codes = Vec::new();
            for m in members {
                codes.extend(shape_codes(m)?);
            }
            Some(codes)
        }
        other => kind_codes(other),
    }
}

/// the run-time pattern of a tuple type, as text (see spg_parser::variadic::encode). None when an element is a
/// type the run-time check cannot tell apart
pub fn runtime_pattern(expected: &Ty) -> Option<String> {
    let elems: Vec<Element<char>> = match expected {
        Ty::Tuple(items) => items
            .iter()
            .map(|t| kind_codes(t).map(|accepts| Element { accepts, repeat: Repeat::Once }))
            .collect::<Option<_>>()?,
        Ty::TupleVar(elems) => elems
            .iter()
            .map(|(t, r)| kind_codes(t).map(|accepts| Element { accepts, repeat: *r }))
            .collect::<Option<_>>()?,
        _ => return None,
    };
    Some(spg_parser::variadic::encode(&elems))
}
