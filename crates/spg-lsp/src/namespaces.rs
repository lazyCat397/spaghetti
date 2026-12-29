//! the namespaces a standard module declares, for `attach #name`. a module writes
//! `public namespace cmp { public fn nearInt(...) ... }`, and the program calls
//! `cmp.nearInt(...)`. only the `public` members leave the module, so only those
//! are offered after `cmp.`; the `///` docs of the namespace and of its members are kept

use crate::docs::item_doc;
use crate::navigate::{declarations, Decl, Kind};
use spg_lexer::{Token, TokenKind as T};

pub struct StdNamespace {
    pub name: String,
    /// the `///` doc above the namespace (above its `public`, when there is one)
    pub doc: Option<String>,
    /// the `public fn` members, each with its `///` doc and whether it is generic (`fn name<T>`)
    pub functions: Vec<(Decl, Option<String>, bool)>,
}

/// the namespaces a module declares, with their public functions
pub fn namespaces_in(tokens: &[Token], text: &str) -> Vec<StdNamespace> {
    let decls = declarations(tokens);
    let mut out = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        if t.kind != T::NamespaceKw {
            continue;
        }
        let Some(name) = tokens.get(i + 1).and_then(|n| match &n.kind {
            T::Ident(s) => Some(s.clone()),
            _ => None,
        }) else {
            continue;
        };
        let Some(open) = (i + 2..tokens.len()).find(|&j| tokens[j].kind == T::LBrace) else {
            continue;
        };
        let Some(close) = matching_brace(tokens, open) else {
            continue;
        };
        let head_line = if i > 0 && tokens[i - 1].kind == T::Public { tokens[i - 1].line } else { t.line };
        let mut functions = Vec::new();
        for d in decls.iter().filter(|d| d.kind == Kind::Function && d.index > open && d.index < close) {
            // a member of this namespace, not a function nested in another one's body
            if open_braces(tokens, open, d.index) != 1 {
                continue;
            }
            // only `public fn` leaves the module
            if !(d.index >= 2 && tokens[d.index - 2].kind == T::Public) {
                continue;
            }
            let generic = tokens.get(d.index + 1).map(|t| &t.kind) == Some(&T::Lt);
            functions.push((d.clone(), item_doc(text, d.line), generic));
        }
        out.push(StdNamespace { name, doc: item_doc(text, head_line), functions });
    }
    out
}

/// index of the `}` that closes the `{` at `open`
fn matching_brace(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (j, t) in tokens.iter().enumerate().skip(open) {
        match t.kind {
            T::LBrace => depth += 1,
            T::RBrace => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
    }
    None
}

/// how many braces are still open at token `to`, counting from the `{` at `from`
fn open_braces(tokens: &[Token], from: usize, to: usize) -> i64 {
    tokens[from..to]
        .iter()
        .map(|t| match t.kind {
            T::LBrace => 1,
            T::RBrace => -1,
            _ => 0,
        })
        .sum()
}
