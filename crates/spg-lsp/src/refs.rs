//! find references and rename, by name. like the highlights, this doesn't resolve
//! scope: every identifier with the name counts, in every file of the set the
//! server hands in (the open documents plus the files they attach). cheap, and
//! right for the common case; a name reused in two unrelated places renames both.

use crate::json::Json;
use crate::navigate::declarations;
use spg_lexer::{Token, TokenKind as T};

/// the identifiers named `name` in one document, as LSP ranges. with
/// `skip_declarations`, the spots where the name is declared are left out
pub fn occurrences(tokens: &[Token], text: &str, name: &str, skip_declarations: bool) -> Vec<Json> {
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let declared: Vec<usize> = if skip_declarations {
        declarations(tokens).into_iter().filter(|d| d.name == name).map(|d| d.index).collect()
    } else {
        Vec::new()
    };
    tokens
        .iter()
        .enumerate()
        .filter(|(i, t)| matches!(&t.kind, T::Ident(n) if n.as_str() == name) && !declared.contains(i))
        .map(|(_, t)| {
            crate::outline::range(
                crate::outline::position(&lines, t.line, t.col),
                crate::outline::position(&lines, t.line, t.col + t.len),
            )
        })
        .collect()
}

/// true when the document declares `name` (a function, struct, enum, `let`, param,
/// field or method)
pub fn declares(tokens: &[Token], name: &str) -> bool {
    declarations(tokens).iter().any(|d| d.name == name)
}

/// a name the language accepts: one identifier, not a keyword, not a literal
pub fn is_identifier(name: &str) -> bool {
    let Ok(tokens) = spg_lexer::Lexer::new(name).tokenize() else {
        return false;
    };
    let mut content = tokens.iter().filter(|t| !matches!(t.kind, T::Eof));
    matches!((content.next(), content.next()), (Some(t), None) if matches!(t.kind, T::Ident(_)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use spg_lexer::Lexer;

    fn lex(text: &str) -> Vec<Token> {
        Lexer::new(text).tokenize().unwrap()
    }

    #[test]
    fn a_plain_name_is_a_valid_identifier() {
        assert!(is_identifier("assist"));
        assert!(is_identifier("_tmp2"));
    }

    #[test]
    fn keywords_literals_and_non_names_are_refused() {
        assert!(!is_identifier("let"), "a keyword");
        assert!(!is_identifier("true"), "a literal");
        assert!(!is_identifier("two words"), "two tokens");
        assert!(!is_identifier("1x"), "a number then a name");
        assert!(!is_identifier(""), "nothing");
    }

    #[test]
    fn occurrences_find_every_use_and_can_skip_the_declaration() {
        let text = "fn total() -> int { return 1 }\nlet a = total()\nlet b = total()\n";
        let tokens = lex(text);
        assert_eq!(occurrences(&tokens, text, "total", false).len(), 3);
        assert_eq!(occurrences(&tokens, text, "total", true).len(), 2, "the `fn total` is not a use");
    }

    #[test]
    fn declares_sees_functions_and_lets() {
        let tokens = lex("fn helper() -> int { return 1 }\n");
        assert!(declares(&tokens, "helper"));
        assert!(!declares(&tokens, "missing"));
    }
}
