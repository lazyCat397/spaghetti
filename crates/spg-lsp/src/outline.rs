//! cheap features read straight from the tokens, with no semantic resolve (like
//! hover and go-to-definition): the outline (`documentSymbol`), the folding
//! ranges and the same-name highlights (`documentHighlight`).
//!
//! the outline reuses `navigate::declarations`, so it lists the names the editor
//! already knows. it takes the top-level declarations and the members of a struct
//! (fields and methods). locals and params stay out, like rust-analyzer's outline.

use crate::json::Json;
use crate::navigate::{declarations, Decl, Kind};
use spg_lexer::{Token, TokenKind as T};

/// LSP `SymbolKind` numbers (the values fixed by the spec)
fn symbol_kind(kind: Kind) -> i64 {
    match kind {
        Kind::Function => 12,
        Kind::Method => 6,
        Kind::Struct => 23,
        Kind::Enum => 10,
        Kind::Let => 13,
        Kind::Field => 8,
        Kind::Param => 13,
    }
}

/// the lines of the document, without the `\r` of a Windows line ending
fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n').map(|l| l.trim_end_matches('\r')).collect()
}

/// an LSP position for a 1-based lexer (line, column). LSP counts UTF-16 units,
/// so the column is converted through the text of its line
fn position(lines: &[&str], line: usize, col: usize) -> Json {
    let line0 = line.saturating_sub(1);
    let text = lines.get(line0).copied().unwrap_or("");
    let character: usize = text.chars().take(col.saturating_sub(1)).map(char::len_utf16).sum();
    Json::obj(vec![("line", Json::int(line0 as i64)), ("character", Json::int(character as i64))])
}

fn range(start: Json, end: Json) -> Json {
    Json::obj(vec![("start", start), ("end", end)])
}

/// the brace depth before each token (a `{` opens a level for the tokens after it)
fn depths(tokens: &[Token]) -> Vec<usize> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut depth = 0usize;
    for t in tokens {
        out.push(depth);
        match &t.kind {
            T::LBrace => depth += 1,
            T::RBrace => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    out
}

/// index of the `}` that closes the first `{` at or after `from`. None when the
/// block never closes (a half-typed file)
fn block_end(tokens: &[Token], from: usize) -> Option<usize> {
    let open = (from..tokens.len()).find(|&i| matches!(tokens[i].kind, T::LBrace))?;
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate().skip(open) {
        match &t.kind {
            T::LBrace => depth += 1,
            T::RBrace => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// the span of the name alone, for the outline's `selectionRange`
fn name_range(lines: &[&str], d: &Decl) -> Json {
    let len = d.name.chars().count();
    range(position(lines, d.line, d.col), position(lines, d.line, d.col + len))
}

/// the span of the whole declaration, for the outline's `range`: from its keyword
/// to its closing brace for blocks (functions, methods, structs, enums), else the name
fn full_range(tokens: &[Token], lines: &[&str], d: &Decl) -> Json {
    let is_block = matches!(d.kind, Kind::Function | Kind::Method | Kind::Struct | Kind::Enum);
    if !is_block {
        return name_range(lines, d);
    }
    // the keyword sits right before the name (`fn`, `struct`, `enum`)
    let (start_line, start_col) = d
        .index
        .checked_sub(1)
        .and_then(|i| tokens.get(i))
        .map(|t| (t.line, t.col))
        .unwrap_or((d.line, d.col));
    let end = match block_end(tokens, d.index) {
        Some(i) => (tokens[i].line, tokens[i].col + 1),
        None => (d.line, d.col + d.name.chars().count()),
    };
    range(position(lines, start_line, start_col), position(lines, end.0, end.1))
}

/// what the outline shows next to the name: the signature of a callable, the type
/// of a field or `let`, the type parameters of a struct
fn detail(d: &Decl) -> String {
    match d.kind {
        Kind::Struct if !d.ty.is_empty() => format!("<{}>", d.ty.replace(',', ", ")),
        Kind::Function | Kind::Method | Kind::Let | Kind::Field => d.ty.clone(),
        _ => String::new(),
    }
}

fn symbol(tokens: &[Token], lines: &[&str], d: &Decl, children: Vec<Json>) -> Json {
    Json::obj(vec![
        ("name", Json::Str(d.name.clone())),
        ("detail", Json::Str(detail(d))),
        ("kind", Json::int(symbol_kind(d.kind))),
        ("range", full_range(tokens, lines, d)),
        ("selectionRange", name_range(lines, d)),
        ("children", Json::Arr(children)),
    ])
}

/// `textDocument/documentSymbol`: a tree. each top-level function, struct, enum and
/// `let`/`const` is a root; a struct or enum holds its fields and methods as children
pub fn document_symbols(tokens: &[Token], text: &str) -> Json {
    let lines = split_lines(text);
    let depth = depths(tokens);
    let decls = declarations(tokens);
    let mut out = Vec::new();
    for d in decls.iter().filter(|d| d.kind != Kind::Param && d.owner.is_none() && depth[d.index] == 0) {
        let children: Vec<Json> = decls
            .iter()
            .filter(|c| matches!(c.kind, Kind::Method | Kind::Field) && c.owner.as_deref() == Some(d.name.as_str()))
            .map(|c| symbol(tokens, &lines, c, Vec::new()))
            .collect();
        out.push(symbol(tokens, &lines, d, children));
    }
    Json::Arr(out)
}

/// `textDocument/foldingRange`: every block that spans more than one line. the fold
/// ends on the line before the closing `}`, so the brace stays visible
pub fn folding_ranges(tokens: &[Token]) -> Json {
    let mut open_lines: Vec<usize> = Vec::new();
    let mut out = Vec::new();
    for t in tokens {
        match &t.kind {
            T::LBrace => open_lines.push(t.line),
            T::RBrace => {
                if let Some(open) = open_lines.pop() {
                    if t.line > open + 1 {
                        out.push(Json::obj(vec![
                            ("startLine", Json::int(open as i64 - 1)),
                            ("endLine", Json::int(t.line as i64 - 2)),
                        ]));
                    }
                }
            }
            _ => {}
        }
    }
    Json::Arr(out)
}

/// `textDocument/documentHighlight`: every identifier with the name under the
/// cursor (`at` is its token index, from `navigate::word_at`). an approximation:
/// it doesn't check scope, so a name reused in two functions lights up in both
pub fn highlights(tokens: &[Token], text: &str, at: usize) -> Json {
    let lines = split_lines(text);
    let name = match tokens.get(at).map(|t| &t.kind) {
        Some(T::Ident(n)) => n.clone(),
        _ => return Json::Arr(Vec::new()),
    };
    let out: Vec<Json> = tokens
        .iter()
        .filter(|t| matches!(&t.kind, T::Ident(n) if n == &name))
        .map(|t| {
            range_item(range(position(&lines, t.line, t.col), position(&lines, t.line, t.col + t.len)))
        })
        .collect();
    Json::Arr(out)
}

fn range_item(r: Json) -> Json {
    Json::obj(vec![("range", r)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navigate::word_at;
    use spg_lexer::Lexer;

    fn lex(text: &str) -> Vec<Token> {
        Lexer::new(text).tokenize().unwrap()
    }

    fn name_of(j: &Json) -> String {
        j.get("name").and_then(Json::as_str).unwrap_or("").to_string()
    }

    fn kind_of(j: &Json) -> i64 {
        j.get("kind").and_then(Json::as_f64).unwrap_or(-1.0) as i64
    }

    fn children_of(j: &Json) -> Vec<Json> {
        j.get("children").and_then(Json::as_array).cloned().unwrap_or_default()
    }

    #[test]
    fn outline_lists_top_level_names_and_struct_members_only() {
        let text = "struct Point {\n    x: int\n    fn len() -> int {\n        let inside = 1\n        return inside\n    }\n}\nfn main() -> int {\n    let local = 2\n    return local\n}\n";
        let symbols = document_symbols(&lex(text), text);
        let roots = symbols.as_array().unwrap();
        let names: Vec<String> = roots.iter().map(name_of).collect();
        assert_eq!(names, vec!["Point", "main"], "{:?}", names);
        assert_eq!(kind_of(&roots[0]), 23, "a struct is kind 23");
        assert_eq!(kind_of(&roots[1]), 12, "a function is kind 12");
        let members = children_of(&roots[0]);
        let member_names: Vec<String> = members.iter().map(name_of).collect();
        assert_eq!(member_names, vec!["x", "len"]);
        assert_eq!(kind_of(&members[0]), 8, "a field is kind 8");
        assert_eq!(kind_of(&members[1]), 6, "a method is kind 6");
    }

    #[test]
    fn outline_range_spans_the_whole_block() {
        let text = "fn a() -> int {\n    return 1\n}\n";
        let symbols = document_symbols(&lex(text), text);
        let r = symbols.as_array().unwrap()[0].get("range").unwrap();
        let end_line = r.get("end").and_then(|p| p.get("line")).and_then(Json::as_f64).unwrap();
        assert_eq!(end_line, 2.0, "the closing brace is on line 3 (0-based 2)");
    }

    #[test]
    fn folding_skips_single_line_blocks_and_keeps_the_brace_visible() {
        let text = "fn a() {\n    return 1\n}\nfn b() {\n}\n";
        let folds = folding_ranges(&lex(text));
        let list = folds.as_array().unwrap();
        assert_eq!(list.len(), 1, "only `a` spans lines that can fold");
        let start = list[0].get("startLine").and_then(Json::as_f64).unwrap();
        let end = list[0].get("endLine").and_then(Json::as_f64).unwrap();
        assert_eq!((start, end), (0.0, 1.0));
    }

    #[test]
    fn highlight_marks_every_use_of_the_name_under_the_cursor() {
        let text = "let total = 1\nlet other = total + total\n";
        let tokens = lex(text);
        let at = word_at(&tokens, 0, 5).expect("cursor is on `total`");
        let hits = highlights(&tokens, text, at);
        assert_eq!(hits.as_array().unwrap().len(), 3);
    }

    #[test]
    fn highlight_of_a_non_name_is_empty() {
        let text = "let total = 1\n";
        let tokens = lex(text);
        // token 0 is `let`: a keyword, not an identifier, so there is nothing to mark
        assert!(highlights(&tokens, text, 0).as_array().unwrap().is_empty());
    }
}
