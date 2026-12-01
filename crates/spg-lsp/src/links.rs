//! document links (Ctrl+click on a file name the program reads) and selection
//! ranges (grow the selection: word, then each bracket around it, then the file)

use std::path::Path;

use crate::json::Json;
use crate::outline::{position, range};
use spg_lexer::{Token, TokenKind as T};

/// the file-name literals of a program, with the token each one sits in:
/// `attach "x"`, `from "x" use ...` (and `use ... from "x"`), `label.font = "x.ttf"`,
/// and the file of `win.image(x, y, "x.png", w, h)`
pub fn file_literals(tokens: &[Token]) -> Vec<(&Token, String)> {
    let mut out = Vec::new();
    for i in 0..tokens.len() {
        let T::Str(path) = &tokens[i].kind else { continue };
        let before = i.checked_sub(1).map(|j| &tokens[j].kind);
        let before2 = i.checked_sub(2).map(|j| &tokens[j].kind);
        let is_path = matches!(before, Some(T::Attach) | Some(T::From))
            || (matches!(before, Some(T::Eq)) && matches!(before2, Some(T::Ident(n)) if n.as_str() == "font"));
        if is_path {
            out.push((&tokens[i], path.clone()));
        }
    }
    for i in 0..tokens.len() {
        let is_image_call = tokens[i].kind == T::Dot
            && matches!(tokens.get(i + 1).map(|t| &t.kind), Some(T::Ident(n)) if n.as_str() == "image")
            && tokens.get(i + 2).map(|t| &t.kind) == Some(&T::LParen);
        if is_image_call {
            if let Some((t, path)) = crate::diag::third_argument(tokens, i + 2) {
                out.push((t, path.to_string()));
            }
        }
    }
    out
}

/// `textDocument/documentLink`: each file-name literal whose file exists is a link to it
pub fn document_links(tokens: &[Token], text: &str, dir: &Path) -> Json {
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let mut out = Vec::new();
    for (t, path) in file_literals(tokens) {
        if path.is_empty() {
            continue;
        }
        let target = dir.join(path.as_str());
        if !target.is_file() {
            continue;
        }
        out.push(Json::obj(vec![
            ("range", range(position(&lines, t.line, t.col), position(&lines, t.line, t.col + t.len))),
            ("target", Json::Str(crate::uri::path_to_uri(&target))),
            ("tooltip", Json::str("Open this file")),
        ]));
    }
    Json::Arr(out)
}

/// one `textDocument/selectionRange` answer: the chain of ranges around `line0`/`character`
/// (0-based), innermost first, each one the parent of the one before it. the chain is the
/// token under the cursor, then every bracket pair that holds the cursor (inner to outer),
/// then the whole document
pub fn selection_range(tokens: &[Token], text: &str, line0: usize, character: usize) -> Json {
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let cursor = (line0 + 1, character + 1);

    // (start line, start col, end line, end col), 1-based, end exclusive
    let mut chain: Vec<(usize, usize, usize, usize)> = Vec::new();
    let last_line = lines.len().max(1);
    let last_len = lines.last().map(|l| l.chars().count()).unwrap_or(0);
    chain.push((1, 1, last_line, last_len + 1));

    // every bracket pair, outermost first (an outer pair opens before the inner one)
    let mut stack: Vec<usize> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        match t.kind {
            T::LParen | T::LBracket | T::LBrace => stack.push(i),
            T::RParen | T::RBracket | T::RBrace => {
                if let Some(open) = stack.pop() {
                    pairs.push((open, i));
                }
            }
            _ => {}
        }
    }
    pairs.sort();
    for (open, close) in pairs {
        let (o, c) = (&tokens[open], &tokens[close]);
        let start = (o.line, o.col);
        let end = (c.line, c.col + 1);
        if start < cursor && cursor < end {
            chain.push((o.line, o.col, c.line, c.col + 1));
        }
    }

    // the token under the cursor is the innermost level
    if let Some(t) = tokens.iter().find(|t| (t.line, t.col) <= cursor && cursor < (t.line, t.col + t.len)) {
        chain.push((t.line, t.col, t.line, t.col + t.len));
    }

    // drop repeats, then nest: each range's parent is the one before it in the chain
    chain.dedup();
    let mut node: Option<Json> = None;
    for (sl, sc, el, ec) in chain {
        let mut pairs = vec![("range", range(position(&lines, sl, sc), position(&lines, el, ec)))];
        if let Some(parent) = node.take() {
            pairs.push(("parent", parent));
        }
        node = Some(Json::obj(pairs));
    }
    // the innermost node is the last one built
    node.unwrap_or(Json::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spg_lexer::Lexer;

    fn lex(text: &str) -> Vec<Token> {
        Lexer::new(text).tokenize().unwrap()
    }

    #[test]
    fn finds_attach_use_font_and_image_file_names() {
        let text = "attach \"lib.spg\"\nfrom \"m.spg\" use add\nlabel.font = \"./f.ttf\"\nwin.image(1, 2, \"./p.png\", 3, 4)\n";
        let names: Vec<String> = file_literals(&lex(text)).into_iter().map(|(_, p)| p).collect();
        assert_eq!(names, vec!["lib.spg", "m.spg", "./f.ttf", "./p.png"]);
    }

    #[test]
    fn ordinary_strings_are_not_file_names() {
        let tokens = lex("let s = \"hello\"\nprint(\"hi\")\n");
        let names = file_literals(&tokens);
        assert!(names.is_empty(), "{:?}", names.iter().map(|(_, p)| p).collect::<Vec<_>>());
    }

    #[test]
    fn selection_grows_from_the_word_out_to_the_document() {
        let text = "fn f() {\n    let x = (1 + 2)\n}\n";
        let tokens = lex(text);
        // the `1` on line 2 (0-based line 1), character 13
        let root = selection_range(&tokens, text, 1, 13);
        let mut depth = 1;
        let mut node = &root;
        while let Some(p) = node.get("parent") {
            depth += 1;
            node = p;
        }
        // word `1`, the parentheses, the braces of `fn`, the whole document
        assert_eq!(depth, 4, "the chain has four levels");
        // the outermost level is the whole document: it starts at line 0, character 0
        let start = node.get("range").and_then(|r| r.get("start")).unwrap();
        assert_eq!(start.get("line").and_then(Json::as_f64), Some(0.0));
        assert_eq!(start.get("character").and_then(Json::as_f64), Some(0.0));
    }
}
