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
        _ => Fit::No,
    }
}

/// the kind codes of a type the run-time check can tell apart: int, float, bool, string, and a union of them.
/// sized ints and f32 are not here: a value's range is checked at compile time only, so they are refused
fn kind_codes(ty: &Ty) -> Option<Vec<char>> {
    match ty {
        Ty::Int => Some(vec!['i']),
        Ty::Float => Some(vec!['f']),
        Ty::Bool => Some(vec!['b']),
        Ty::String => Some(vec!['s']),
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
