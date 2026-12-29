//! `spg fmt --expand`: a block written on one line opens up. `while (true) { print(1) }` becomes
//! three lines, and every statement of a block gets a line of its own. only line breaks are added.
//! the tokens, the comments, the directives and the parsed tree must come out the same, and the
//! output must be a fixed point: the same proof the canonical layout carries.
//!
//! a break goes where the parser reads a statement boundary, so a line break never changes
//! what the program means. curly braces (`P { x: 1 }`, `{1, 2}`) and parentheses are never opened.

use super::{comments, format_pieces, format_source, program_shape, remember_generic_structs, scan, token_kinds, Atom, Class, FmtError, Piece};

/// the keywords that begin a statement. an identifier begins one too, except the words that join
/// two operands (`or`, `as`, `from`, `in`, `step`, `use`, `then`)
const STATEMENT_KEYWORDS: &[&str] = &[
    "let", "const", "fn", "return", "if", "while", "for", "try", "throw", "break", "continue", "when", "guard", "attach", "public",
    "struct", "enum", "namespace", "do",
];

/// what a bracket opened: a block of statements, a body of declarations (struct, enum, namespace),
/// or anything else (a parenthesis, a bracket, a literal) where a break would change the meaning
#[derive(Clone, Copy, PartialEq, Debug)]
enum Frame {
    Block,
    Decl,
    Other,
}

/// the frame of a `{`, read from the atoms before it. a block follows `)`, `]`, `}`, a type,
/// `else`, `try`, `do`, a number or a string (a `when` arm); a declaration follows `struct`, `enum`
/// or `namespace` and a name; a literal follows a name, an operator, `=`, `(`, `,`, `return`...
fn open_frame(prev: Option<&Atom>, prev2: Option<&Atom>) -> Frame {
    let Some(p) = prev else { return Frame::Block };
    match p.class {
        Class::Punct => match p.text.as_str() {
            ")" | "]" | "}" | "?" | "<" | ">" | ">>" | "->" => Frame::Block,
            _ => Frame::Other,
        },
        Class::Keyword => match p.text.as_str() {
            // `let { x, y } = p` is a pattern, not a block: it stays on its line
            "return" | "throw" | "attach" | "let" => Frame::Other,
            _ => Frame::Block,
        },
        Class::Number | Class::Str => Frame::Block,
        Class::Ident => {
            if prev2.is_some_and(|q| q.text == "->") {
                Frame::Block
            } else if prev2.is_some_and(|q| matches!(q.text.as_str(), "struct" | "enum" | "namespace")) {
                Frame::Decl
            } else {
                Frame::Other
            }
        }
        Class::Namespace | Class::Directive => Frame::Other,
    }
}

/// an atom that can be the last one of a statement (or of an operand)
fn ends_value(a: &Atom) -> bool {
    match a.class {
        // `namespace`, `type` and `do` are plain identifiers to the formatter: the name that follows
        // them is part of the same statement, so they do not end one
        Class::Ident => !matches!(a.text.as_str(), "or" | "as" | "namespace" | "type" | "do"),
        Class::Keyword => matches!(a.text.as_str(), "true" | "false" | "break" | "continue"),
        Class::Number | Class::Str | Class::Namespace => true,
        Class::Punct => matches!(a.text.as_str(), ")" | "]" | "}"),
        Class::Directive => false,
    }
}

/// an atom that can begin a statement
fn starts_statement(a: &Atom) -> bool {
    if STATEMENT_KEYWORDS.contains(&a.text.as_str()) {
        return matches!(a.class, Class::Keyword | Class::Ident);
    }
    match a.class {
        Class::Ident => !matches!(a.text.as_str(), "or" | "as" | "from" | "in" | "step" | "use" | "then"),
        Class::Number | Class::Str | Class::Namespace => true,
        _ => false,
    }
}

/// the pieces with a line break added wherever a block or a statement needs one
fn expand_pieces(pieces: Vec<Piece>) -> Vec<Piece> {
    let atoms: Vec<(usize, &Atom)> = pieces
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match p {
            Piece::Atom(a) => Some((i, a)),
            _ => None,
        })
        .collect();
    // the piece indices that get a line break in front of them
    let mut breaks = vec![false; pieces.len()];
    let mut stack: Vec<Frame> = Vec::new();
    // the atom before was a `{` that opens a block or a declaration body
    let mut opened_body = false;
    // the atom before was a `,` directly inside a declaration body (struct fields, enum variants)
    let mut comma_in_decl = false;

    for k in 0..atoms.len() {
        let (pi, a) = atoms[k];
        let prev = if k >= 1 { Some(atoms[k - 1]) } else { None };
        let prev2 = if k >= 2 { Some(atoms[k - 2].1) } else { None };
        let adjacent = prev.is_some_and(|(pp, _)| pp + 1 == pi);
        let top = stack.last().copied();
        let inside_brackets = top == Some(Frame::Other);

        if let (true, Some((_, p))) = (adjacent, prev) {
            // `{` then a statement: the body opens
            if opened_body && p.text == "{" && a.text != "}" {
                breaks[pi] = true;
            }
            // a statement then `}`: the body closes on its own line
            if a.text == "}" && p.text != "{" && matches!(top, Some(Frame::Block) | Some(Frame::Decl)) {
                breaks[pi] = true;
            }
            // a field or a variant, then the next one
            if comma_in_decl && a.text != "}" {
                breaks[pi] = true;
            }
            // one statement, then the next: they share a line only in the source
            if !inside_brackets && ends_value(p) && starts_statement(a) {
                breaks[pi] = true;
            }
        }

        opened_body = false;
        comma_in_decl = false;
        if a.class == Class::Punct {
            match a.text.as_str() {
                "{" => {
                    let frame = open_frame(prev.map(|(_, p)| p), prev2);
                    stack.push(frame);
                    opened_body = frame != Frame::Other;
                }
                "}" => {
                    stack.pop();
                }
                "(" | "[" => stack.push(Frame::Other),
                ")" | "]" => {
                    stack.pop();
                }
                "," => comma_in_decl = top == Some(Frame::Decl),
                _ => {}
            }
        }
    }

    let mut out = Vec::with_capacity(pieces.len() + 8);
    for (i, piece) in pieces.into_iter().enumerate() {
        if breaks[i] {
            out.push(Piece::Gap(1));
        }
        out.push(piece);
    }
    out
}

/// `src` with its blocks opened up, in the canonical layout. checked like `spg fmt`: same tokens,
/// same comments, same directives, the same parsed tree, and a fixed point
pub fn expand_blocks(src: &str) -> Result<String, FmtError> {
    remember_generic_structs(src);
    let src = &crate::spelled_as_symbols(src);
    let before = token_kinds(src).map_err(FmtError::Lex)?;
    let out = format_pieces(expand_pieces(scan(src)), src);
    if token_kinds(&out).map_err(FmtError::Lex)? != before {
        return Err(FmtError::TokensChanged);
    }
    if comments(&out) != comments(src) {
        return Err(FmtError::CommentsChanged);
    }
    match (spg_lexer::read_file_spec(src), spg_lexer::read_file_spec(&out)) {
        (Ok(a), Ok(b)) if a.strict == b.strict && a.timeout_ms == b.timeout_ms => {}
        _ => return Err(FmtError::DirectivesChanged),
    }
    let shape = program_shape(src).ok_or(FmtError::NotParsed)?;
    if program_shape(&out).ok_or(FmtError::AstChanged)? != shape {
        return Err(FmtError::AstChanged);
    }
    if format_source(&out) != out {
        return Err(FmtError::NotStable);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(src: &str) -> String {
        expand_blocks(src).expect("a well-formed file expands")
    }

    #[test]
    fn a_one_line_while_opens_up() {
        assert_eq!(expand("while (true) { print(1) }\n"), "while (true) {\n    print(1)\n}\n");
    }

    #[test]
    fn an_if_else_opens_up_and_keeps_else_on_the_closing_line() {
        assert_eq!(
            expand("if (x) { a() } else { b() }\n"),
            "if (x) {\n    a()\n} else {\n    b()\n}\n"
        );
    }

    #[test]
    fn two_statements_on_one_line_get_a_line_each() {
        assert_eq!(expand("let r = f(1) print(r)\n"), "let r = f(1)\nprint(r)\n");
    }

    #[test]
    fn a_function_body_opens_and_its_return_is_a_statement() {
        assert_eq!(expand("fn f() -> int { return 1 }\n"), "fn f() -> int {\n    return 1\n}\n");
    }

    #[test]
    fn struct_fields_and_enum_variants_get_a_line_each() {
        assert_eq!(expand("struct P { x: int, y: int }\n"), "struct P {\n    x: int,\n    y: int\n}\n");
        assert_eq!(expand("enum C { Red, Green = 2, Blue }\n"), "enum C {\n    Red,\n    Green = 2,\n    Blue\n}\n");
    }

    #[test]
    fn a_struct_literal_and_a_curly_stay_on_one_line() {
        assert_eq!(expand("let p = P { x: 1, y: 2 }\n"), "let p = P { x: 1, y: 2 }\n");
        assert_eq!(expand("f({1, 2})\n"), "f({1, 2})\n");
    }

    #[test]
    fn a_for_loop_body_opens() {
        assert_eq!(expand("for (i in 0..3) { print(i) }\n"), "for (i in 0..3) {\n    print(i)\n}\n");
    }

    #[test]
    fn a_namespace_or_type_name_stays_on_its_keyword_line() {
        assert_eq!(expand("namespace som { let calls = 0 }\n"), "namespace som {\n    let calls = 0\n}\n");
        assert_eq!(expand("type Ids = int\n"), "type Ids = int\n");
    }

    #[test]
    fn an_empty_block_stays_empty() {
        assert_eq!(expand("while (x) {}\n"), "while (x) {}\n");
    }

    #[test]
    fn an_already_expanded_file_is_unchanged() {
        let src = "while (true) {\n    print(1)\n}\n";
        assert_eq!(expand(src), src);
    }

    #[test]
    fn a_union_or_and_a_name_after_it_are_not_split() {
        assert_eq!(expand("fn show(v: int or float) {\n    print(v)\n}\n"), "fn show(v: int | float) {\n    print(v)\n}\n");
    }

    #[test]
    fn comments_and_directives_are_kept() {
        let out = expand("#> strict\n// note\nwhile (true) { print(1) } // done\n");
        assert!(out.starts_with("#> strict\n// note\n"), "{}", out);
        assert!(out.contains("// done"), "{}", out);
    }
}
