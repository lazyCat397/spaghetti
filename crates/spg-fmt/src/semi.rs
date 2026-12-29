//! `spg fmt --full` (the last step): a `;` ends each statement that the layout ends with a line
//! break. the places are the ones the compact layout already proves safe (`compact_semi`), so
//! the canonical layout only gains the `;` and keeps its lines. `;` is never added after
//! an operator, a `,`, inside parentheses, brackets or a declaration body, or before `else`.
//!
//! the tokens change (a `;` each), so the proof here compares the tokens without the `;`.
//! the comments, the directives and the parsed tree must come out the same, and the output
//! must be a fixed point.

use super::{comments, format_pieces, format_source, program_shape, remember_generic_structs, scan, semicolon_sites, token_kinds, Atom, Class, FmtError, Piece};
use spg_lexer::TokenKind;

/// `src` with a `;` at the end of each statement, in the canonical layout
pub fn add_semicolons(src: &str) -> Result<String, FmtError> {
    remember_generic_structs(src);
    let src = &crate::spelled_as_symbols(src);
    let before = token_kinds(src).map_err(FmtError::Lex)?;
    let pieces = scan(src);
    let sites = semicolon_sites(&pieces);
    let out = format_pieces(insert_semicolons(pieces, &sites), src);
    if without_semis(&token_kinds(&out).map_err(FmtError::Lex)?) != without_semis(&before) {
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

/// the pieces with a `;` atom right after each site (the atom before the break)
fn insert_semicolons(pieces: Vec<Piece>, sites: &[usize]) -> Vec<Piece> {
    let mut marked = vec![false; pieces.len()];
    for &i in sites {
        marked[i] = true;
    }
    let mut out = Vec::with_capacity(pieces.len() + sites.len());
    for (i, piece) in pieces.into_iter().enumerate() {
        out.push(piece);
        if marked[i] {
            out.push(Piece::Atom(Atom { text: ";".to_string(), class: Class::Punct }));
        }
    }
    out
}

fn without_semis(kinds: &[TokenKind]) -> Vec<&TokenKind> {
    kinds.iter().filter(|k| !matches!(k, TokenKind::Semicolon)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full(src: &str) -> String {
        add_semicolons(src).expect("a well-formed file takes its semicolons")
    }

    #[test]
    fn each_statement_gets_a_semicolon_at_its_end() {
        assert_eq!(full("let a = 1\nprint(a)\n"), "let a = 1;\nprint(a);\n");
    }

    #[test]
    fn a_block_body_gets_them_and_its_closing_brace_does_not() {
        assert_eq!(full("while (true) {\n    print(1)\n}\n"), "while (true) {\n    print(1);\n}\n");
    }

    #[test]
    fn a_line_that_continues_an_expression_gets_none() {
        assert_eq!(full("let a = 1 +\n    2\n"), "let a = 1 +\n    2;\n");
    }

    #[test]
    fn struct_fields_and_enum_variants_get_none() {
        assert_eq!(full("struct P {\n    x: int,\n    y: int\n}\n"), "struct P {\n    x: int,\n    y: int\n}\n");
    }

    #[test]
    fn else_stays_on_the_closing_line_with_no_semicolon_before_it() {
        assert_eq!(full("if (x) {\n    a()\n} else {\n    b()\n}\n"), "if (x) {\n    a();\n} else {\n    b();\n}\n");
    }

    #[test]
    fn a_semicolon_already_in_the_source_is_not_doubled() {
        assert_eq!(full("let a = 1;\nlet b = 2\n"), "let a = 1;\nlet b = 2;\n");
    }

    #[test]
    fn a_trailing_comment_keeps_its_place_after_the_semicolon() {
        assert_eq!(full("let a = 1 // one\nlet b = 2\n"), "let a = 1;  // one\nlet b = 2;\n");
    }

    #[test]
    fn an_already_marked_file_is_unchanged() {
        let src = "let a = 1;\nprint(a);\n";
        assert_eq!(full(src), src);
    }
}
