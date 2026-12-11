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

    /// the states reached from `s` by taking `item`
    fn next(&self, s: usize, item: &T) -> Vec<usize> {
        let qs = if s == 0 { self.firsts() } else { self.follows(s - 1) };
        qs.into_iter().filter(|&q| self.elems[q].accepts.contains(item)).map(|q| q + 1).collect()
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

/// whether a sequence of item types is one the variadic tuple type `elems` accepts
pub fn accepts<T: PartialEq + Clone>(elems: &[Element<T>], items: &[T]) -> bool {
    let auto = Positions { elems };
    let mut current = vec![0usize];
    for item in items {
        let mut next = Vec::new();
        for s in &current {
            for t in auto.next(*s, item) {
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
}
