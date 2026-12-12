//! the matching rule of variadic tuple types (`tuple<int.., string..>`, `tuple<int+, string>`).
//!
//! a type is refused when some sequence of item types can be split between its elements in two different ways:
//! such a type cannot say which element took which item. the check is exact: the elements form a position
//! automaton with no epsilon moves (Glushkov), a split is a path through it, and a type is ambiguous when some
//! sequence has two different accepting paths, found by a search over pairs of positions. generic over the
//! item type, so the parser (with type syntax) and the checker (with resolved types) use the same rule.

/// how many items one element takes: `int` takes one, `int..` any number, `int+` one or more
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Repeat {
    Once,
    ZeroOrMore,
    OneOrMore,
}

/// one element of a variadic tuple type: the item types it accepts (a union accepts several) and how many it takes
#[derive(Clone, Debug, PartialEq)]
pub struct Element<T> {
    pub accepts: Vec<T>,
    pub repeat: Repeat,
}

fn nullable<T>(e: &Element<T>) -> bool {
    e.repeat == Repeat::ZeroOrMore
}

/// the position automaton of a variadic tuple type. states: 0 is the start, `k + 1` is element `k`.
/// a sequence of item types is a split of the tuple when some path from the start ends in a final state
struct Positions<'a, T> {
    elems: &'a [Element<T>],
}

impl<'a, T: PartialEq + Clone> Positions<'a, T> {
    /// the elements that may take the first item: every element before them can take nothing
    fn firsts(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for k in 0..self.elems.len() {
            out.push(k);
            if !nullable(&self.elems[k]) {
                break;
            }
        }
        out
    }

    /// the elements that may take the item after element `p`: the next ones, through nullable gaps, and `p`
    /// itself when it repeats
    fn follows(&self, p: usize) -> Vec<usize> {
        let mut out = Vec::new();
        for q in p + 1..self.elems.len() {
            out.push(q);
            if !nullable(&self.elems[q]) {
                break;
            }
        }
        if self.elems[p].repeat != Repeat::Once {
            out.push(p);
        }
        out
    }

    /// a split may stop after state `s` when every element still to come can take nothing
    fn is_final(&self, s: usize) -> bool {
        (s..self.elems.len()).all(|k| nullable(&self.elems[k]))
    }

    /// the states reached from `s` by taking `item`, where `matches` says whether an accepted type takes it
    fn next_by<I>(&self, s: usize, item: &I, matches: &dyn Fn(&T, &I) -> bool) -> Vec<usize> {
        let qs = if s == 0 { self.firsts() } else { self.follows(s - 1) };
        qs.into_iter().filter(|&q| self.elems[q].accepts.iter().any(|a| matches(a, item))).map(|q| q + 1).collect()
    }

    /// the states reached from `s` by taking `item`, for item types compared by equality
    fn next(&self, s: usize, item: &T) -> Vec<usize> {
        self.next_by(s, item, &|a, i| a == i)
    }

    /// every item type some element accepts, each once
    fn alphabet(&self) -> Vec<T> {
        let mut items: Vec<T> = Vec::new();
        for e in self.elems {
            for a in &e.accepts {
                if !items.contains(a) {
                    items.push(a.clone());
                }
            }
        }
        items
    }
}

/// whether some sequence of items has more than one way to be split between `elems`: a search over pairs
/// of states, which finds a witness of any length
pub fn is_ambiguous<T: PartialEq + Clone>(elems: &[Element<T>]) -> bool {
    let auto = Positions { elems };
    let items = auto.alphabet();
    // a pair of states, and whether the two splits have already differed
    let mut seen = std::collections::HashSet::new();
    let mut todo = vec![(0usize, 0usize, false)];
    seen.insert((0usize, 0usize, false));
    while let Some((p, q, diverged)) = todo.pop() {
        if diverged && auto.is_final(p) && auto.is_final(q) {
            return true;
        }
        for item in &items {
            for p2 in auto.next(p, item) {
                for q2 in auto.next(q, item) {
                    let state = (p2, q2, diverged || p2 != q2);
                    if seen.insert(state) {
                        todo.push(state);
                    }
                }
            }
        }
    }
    false
}

/// whether a sequence of items is one the variadic tuple type `elems` accepts. an item is accepted by an
/// element when `matches(accepted, item)`: the checker uses it when one item can be more than one type
pub fn accepts_by<T: PartialEq + Clone, I>(elems: &[Element<T>], items: &[I], matches: &dyn Fn(&T, &I) -> bool) -> bool {
    let auto = Positions { elems };
    let mut current = vec![0usize];
    for item in items {
        let mut next = Vec::new();
        for s in &current {
            for t in auto.next_by(*s, item, matches) {
                if !next.contains(&t) {
                    next.push(t);
                }
            }
        }
        if next.is_empty() {
            return false;
        }
        current = next;
    }
    current.iter().any(|&s| auto.is_final(s))
}

/// whether a sequence of item types is one the variadic tuple type `elems` accepts
pub fn accepts<T: PartialEq + Clone>(elems: &[Element<T>], items: &[T]) -> bool {
    accepts_by(elems, items, &|a, i| a == i)
}

/// the element that takes each item, for a sequence the type accepts (`matches` as in `accepts_by`). None when
/// no split exists. the split is found by a forward pass that keeps, per state, the step that reached it, then a
/// walk back from an accepting state, so it is one fixed split of the items
pub fn split_by<T: PartialEq + Clone, I>(elems: &[Element<T>], items: &[I], matches: &dyn Fn(&T, &I) -> bool) -> Option<Vec<usize>> {
    use std::collections::BTreeMap;
    let auto = Positions { elems };
    // layers[i] maps each state after i items to (the state before, the element that took item i - 1)
    let mut layers: Vec<BTreeMap<usize, (usize, usize)>> = Vec::with_capacity(items.len());
    let mut current: Vec<usize> = vec![0];
    for item in items {
        let mut layer = BTreeMap::new();
        for &s in &current {
            for t in auto.next_by(s, item, matches) {
                layer.entry(t).or_insert((s, t - 1));
            }
        }
        if layer.is_empty() {
            return None;
        }
        current = layer.keys().copied().collect();
        layers.push(layer);
    }
    let end = current.into_iter().find(|&s| auto.is_final(s))?;
    let mut split = vec![0usize; items.len()];
    let mut state = end;
    for i in (0..items.len()).rev() {
        let (prev, elem) = layers[i][&state];
        split[i] = elem;
        state = prev;
    }
    Some(split)
}

/// the sized int types a run-time check can tell by range: their kind code and their bounds (see `item_codes`)
const SIZED_INTS: [(char, i64, i64); 6] = [
    ('1', i8::MIN as i64, i8::MAX as i64),
    ('2', i16::MIN as i64, i16::MAX as i64),
    ('3', i32::MIN as i64, i32::MAX as i64),
    ('4', 0, u8::MAX as i64),
    ('5', 0, u16::MAX as i64),
    ('6', 0, u32::MAX as i64),
];

/// the kind codes an item takes at run time, when the static types cannot say more. a Value::Int is every
/// int type whose range holds it: `i` (int) and each sized int that fits (`1` i8 .. `6` u32). a Value::Float is
/// `f` (float), and `7` (f32) when the float is one an f32 holds exactly. an item matches an element when one
/// of its codes is one the element accepts, so an int 5 is both an int and an i8
pub fn item_codes(int: Option<i64>, float: Option<f64>) -> Vec<char> {
    let mut codes = Vec::new();
    if let Some(n) = int {
        codes.push('i');
        for (code, lo, hi) in SIZED_INTS {
            if n >= lo && n <= hi {
                codes.push(code);
            }
        }
    }
    if let Some(x) = float {
        codes.push('f');
        if x.is_nan() || (x as f32) as f64 == x {
            codes.push('7');
        }
    }
    codes
}

/// the text of a pattern of kinds, for a check at run time: one element per `,`, each as its accepted kind codes
/// with a repeat suffix (`*` zero or more, `+` one or more, none for one). `i` int, `f` float, `b` bool, `s` string:
/// `i*,s*` is `tuple<int.., string..>`, `is,f` is `tuple<(int | string), float>`. an empty pattern is `""`
pub fn encode(elems: &[Element<char>]) -> String {
    let parts: Vec<String> = elems
        .iter()
        .map(|e| {
            let codes: String = e.accepts.iter().collect();
            let suffix = match e.repeat {
                Repeat::Once => "",
                Repeat::ZeroOrMore => "*",
                Repeat::OneOrMore => "+",
            };
            format!("{}{}", codes, suffix)
        })
        .collect();
    parts.join(",")
}

/// the elements of a text written by `encode`. None for a text that is not one
pub fn decode(text: &str) -> Option<Vec<Element<char>>> {
    if text.is_empty() {
        return Some(Vec::new());
    }
    text.split(',')
        .map(|part| {
            let (codes, repeat) = match part.chars().last()? {
                '*' => (&part[..part.len() - 1], Repeat::ZeroOrMore),
                '+' => (&part[..part.len() - 1], Repeat::OneOrMore),
                _ => (part, Repeat::Once),
            };
            if codes.is_empty() {
                return None;
            }
            Some(Element { accepts: codes.chars().collect(), repeat })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(accepts: &[&'static str], repeat: Repeat) -> Element<&'static str> {
        Element { accepts: accepts.to_vec(), repeat }
    }

    #[test]
    fn adjacent_variadics_over_the_same_type_are_ambiguous() {
        // (1, 2): int..[1] int+[2], or int..[1, 2] and nothing for int+
        assert!(is_ambiguous(&[el(&["int"], Repeat::ZeroOrMore), el(&["int"], Repeat::OneOrMore)]));
    }

    #[test]
    fn a_variadic_with_an_empty_variadic_between_is_ambiguous() {
        // int.. string.. int..: string.. can be empty, so the two int.. share the ints
        assert!(is_ambiguous(&[
            el(&["int"], Repeat::ZeroOrMore),
            el(&["string"], Repeat::ZeroOrMore),
            el(&["int"], Repeat::ZeroOrMore),
        ]));
    }

    #[test]
    fn a_fixed_item_between_different_types_is_not_ambiguous() {
        // int.. string int..: the string is always there, so the boundary cannot move
        assert!(!is_ambiguous(&[
            el(&["int"], Repeat::ZeroOrMore),
            el(&["string"], Repeat::Once),
            el(&["int"], Repeat::ZeroOrMore),
        ]));
    }

    #[test]
    fn a_union_that_overlaps_a_later_variadic_is_ambiguous() {
        // string.. (int | string) int+
        assert!(is_ambiguous(&[
            el(&["string"], Repeat::ZeroOrMore),
            el(&["int", "string"], Repeat::Once),
            el(&["int"], Repeat::OneOrMore),
        ]));
    }

    #[test]
    fn a_fixed_last_element_is_forced_and_not_ambiguous() {
        assert!(!is_ambiguous(&[el(&["string"], Repeat::ZeroOrMore), el(&["int", "string"], Repeat::Once)]));
        assert!(!is_ambiguous(&[el(&["int"], Repeat::ZeroOrMore), el(&["int"], Repeat::Once)]));
        assert!(!is_ambiguous(&[el(&["int", "string"], Repeat::ZeroOrMore), el(&["int"], Repeat::Once)]));
    }

    #[test]
    fn different_types_in_sequence_are_not_ambiguous() {
        assert!(!is_ambiguous(&[el(&["int"], Repeat::ZeroOrMore), el(&["string"], Repeat::ZeroOrMore)]));
        assert!(!is_ambiguous(&[el(&["int"], Repeat::OneOrMore), el(&["string"], Repeat::Once)]));
    }

    #[test]
    fn a_long_witness_is_still_found() {
        // the shortest ambiguous sequence here has six items: the search does not stop at a fixed length
        assert!(is_ambiguous(&[
            el(&["string"], Repeat::OneOrMore),
            el(&["int", "string"], Repeat::OneOrMore),
            el(&["string"], Repeat::OneOrMore),
            el(&["bool", "int"], Repeat::OneOrMore),
            el(&["int", "string"], Repeat::Once),
        ]));
    }

    #[test]
    fn the_examples_of_the_spec_accept_and_refuse() {
        let ints_then_strings = [el(&["int"], Repeat::ZeroOrMore), el(&["string"], Repeat::ZeroOrMore)];
        assert!(accepts(&ints_then_strings, &["int", "int", "int", "int", "string", "string"]));
        assert!(accepts(&ints_then_strings, &["int", "string"]));
        assert!(accepts(&ints_then_strings, &["string", "string"]));
        assert!(accepts(&ints_then_strings, &["int", "int", "int"]));
        assert!(accepts(&ints_then_strings, &[]));
        assert!(!accepts(&ints_then_strings, &["int", "string", "int", "string"]));
        assert!(!accepts(&ints_then_strings, &["string", "int"]));
        let one_or_more = [el(&["int"], Repeat::OneOrMore), el(&["string"], Repeat::Once)];
        assert!(accepts(&one_or_more, &["int", "string"]));
        assert!(accepts(&one_or_more, &["int", "int", "string"]));
        assert!(!accepts(&one_or_more, &["string"]));
        assert!(!accepts(&one_or_more, &[]));
        let mixed = [el(&["int", "string"], Repeat::ZeroOrMore)];
        assert!(accepts(&mixed, &["string", "int", "string"]));
        assert!(!accepts(&mixed, &["bool"]));
    }

    #[test]
    fn split_gives_the_element_of_each_item() {
        // tuple<int.., i16.., string>: the first items are ints (by their range), then i16s, then one string
        let elems = vec![
            el(&["int"], Repeat::ZeroOrMore),
            el(&["i16"], Repeat::ZeroOrMore),
            el(&["string"], Repeat::Once),
        ];
        let items = vec![vec!["int", "i16"], vec!["i16"], vec!["string"]];
        let matches = |a: &&str, cands: &Vec<&str>| cands.contains(a);
        assert_eq!(split_by(&elems, &items, &matches), Some(vec![0, 1, 2]));
        // an item that no element takes: no split
        let bad = vec![vec!["string"], vec!["int"]];
        assert_eq!(split_by(&elems, &bad, &matches), None);
        // accepts_by agrees with split_by on the same items
        assert!(accepts_by(&elems, &items, &matches));
        assert!(!accepts_by(&elems, &bad, &matches));
    }
}
