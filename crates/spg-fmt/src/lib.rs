//! `spg fmt`: the one true layout of a Spaghetti file. no debates.
//!
//! the formatter only changes WHITESPACE: spaces inside a line, the indentation
//! of each line, blank lines, and the spelling of a `#>` directive line. it never
//! joins or splits lines, never touches a token, keeps every comment. those
//! promises aren't trusted, they're checked: `check` lexes the input and the
//! output and compares tokens, comments and directives. a result
//! that doesn't pass is an error, and the file stays as it was. untouched.
//!
//! the scanner is a plain character scanner, not the real lexer, because
//! a formatter must keep comments, and the lexer throws them away.

use spg_lexer::TokenKind;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Class {
    Ident,
    Keyword,
    Number,
    Str,
    Namespace,
    Punct,
    Directive,
}

#[derive(Debug, Clone, PartialEq)]
struct Atom {
    text: String,
    class: Class,
}

#[derive(Debug, Clone, PartialEq)]
enum Piece {
    /// whitespace containing this many newlines (spaces alone don't count)
    Gap(usize),
    /// a line comment `// ...`: it ends its line
    Comment(String),
    /// a block comment `/* ... */`: it may span lines and does not end the line
    Block(String),
    Atom(Atom),
}

const KEYWORDS: &[&str] = &[
    "let", "const", "fn", "return", "if", "else", "while", "for", "in", "try", "catch", "throw", "break",
    "continue", "when", "elif", "guard", "use", "public", "from", "attach", "struct", "enum", "true", "false", "int", "float", "step",
    "bool", "string", "void", "array",
];

/// keywords followed by a space when a `(` comes after them: `if (x)`,
/// but a call `f(x)` and a lambda or type `function(x)` take none
const SPACED_PAREN_KEYWORDS: &[&str] = &["if", "elif", "while", "for", "return", "catch", "when", "else", "in", "try", "throw", "guard", "use", "public", "let"];

const TWO_CHAR: &[&str] = &["==", "!=", "<=", ">=", "->", "=>", "+=", "-=", "*=", "/=", "%=", "**", "..", "&&", "||", "??", "|>", "::", "++", "--", "&=", "|=", "^=", "<<", ">>"];

/// the three-character operators: `<<=` and `>>=` (the shift compounds)
const THREE_CHAR: &[&str] = &["<<=", ">>="];

/// how many type-argument brackets an atom closes: `>` one, `>>` two (`array<array<int>>`), anything else none.
/// `>>` only ever closes brackets inside a type: a shift never sits inside one
fn closes_generic(text: &str) -> usize {
    match text {
        ">" => 1,
        ">>" => 2,
        _ => 0,
    }
}

/// the end (exclusive) of the `"..."` string that starts at `i`
fn scan_double_quoted(c: &[char], mut i: usize) -> usize {
    i += 1;
    while i < c.len() {
        match c[i] {
            '\\' => i += 2,
            '"' => return i + 1,
            '$' if c.get(i + 1) == Some(&'{') => i = scan_interpolation(c, i + 2),
            _ => i += 1,
        }
    }
    c.len()
}

/// the end (exclusive) of an interpolation body `${ ... }` starting at `i`
fn scan_interpolation(c: &[char], mut i: usize) -> usize {
    let mut depth = 0usize;
    while i < c.len() {
        match c[i] {
            '}' if depth == 0 => return i + 1,
            '}' => {
                depth -= 1;
                i += 1;
            }
            '{' => {
                depth += 1;
                i += 1;
            }
            '"' => i = scan_double_quoted(c, i),
            '\'' => {
                i += 1;
                while i < c.len() && c[i] != '\'' {
                    i += 1;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    c.len()
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn scan(src: &str) -> Vec<Piece> {
    let c: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch == '\n' {
            // consecutive newlines (and the spaces between) form one gap
            let mut n = 0;
            while i < c.len() && c[i].is_whitespace() {
                if c[i] == '\n' {
                    n += 1;
                }
                i += 1;
            }
            out.push(Piece::Gap(n));
            continue;
        }
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch == '/' && c.get(i + 1) == Some(&'*') {
            // `/* ... */` ends at the first `*/` (no nesting, as the lexer reads it)
            let start = i;
            let mut j = i + 2;
            while j + 1 < c.len() && !(c[j] == '*' && c[j + 1] == '/') {
                j += 1;
            }
            if j + 1 < c.len() {
                let text: String = c[start..j + 2].iter().collect();
                out.push(Piece::Block(text));
                i = j + 2;
                continue;
            }
        }
        if ch == '/' && c.get(i + 1) == Some(&'/') {
            let start = i;
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            let text: String = c[start..i].iter().collect();
            out.push(Piece::Comment(text.trim_end().to_string()));
            continue;
        }
        if ch == '#' && c.get(i + 1) == Some(&'>') {
            let start = i;
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            let raw: String = c[start..i].iter().collect();
            let words: Vec<&str> = raw.split_whitespace().collect();
            out.push(Piece::Atom(Atom { text: words.join(" "), class: Class::Directive }));
            continue;
        }
        if ch == '"' {
            let end = scan_double_quoted(&c, i);
            out.push(Piece::Atom(Atom { text: c[i..end].iter().collect(), class: Class::Str }));
            i = end;
            continue;
        }
        if ch == '\'' {
            let mut end = i + 1;
            while end < c.len() && c[end] != '\'' {
                end += 1;
            }
            let end = (end + 1).min(c.len());
            out.push(Piece::Atom(Atom { text: c[i..end].iter().collect(), class: Class::Str }));
            i = end;
            continue;
        }
        // `#name` (right after `attach`): a standard library, one atom like `@name`
        if ch == '#' && c.get(i + 1).is_some_and(|n| is_word_char(*n)) {
            let start = i;
            i += 1;
            while i < c.len() && is_word_char(c[i]) {
                i += 1;
            }
            out.push(Piece::Atom(Atom { text: c[start..i].iter().collect(), class: Class::Namespace }));
            continue;
        }
        if ch == '@' {
            let start = i;
            i += 1;
            while i < c.len() && is_word_char(c[i]) {
                i += 1;
            }
            out.push(Piece::Atom(Atom { text: c[start..i].iter().collect(), class: Class::Namespace }));
            continue;
        }
        if ch.is_ascii_digit() {
            let start = i;
            while i < c.len() && is_word_char(c[i]) {
                i += 1;
            }
            out.push(Piece::Atom(Atom { text: c[start..i].iter().collect(), class: Class::Number }));
            continue;
        }
        if is_word_char(ch) {
            let start = i;
            while i < c.len() && is_word_char(c[i]) {
                i += 1;
            }
            let text: String = c[start..i].iter().collect();
            // verbose spellings of the operators are canonicalized to their
            // symbols: `and`->`&&`, `not`->`!`, `then`->`|>`. `or` is handled by the
            // parser's spots (`logical_or_as_symbols`, `union_or_as_pipe`), not here
            let symbol = match text.as_str() {
                "and" => Some("&&"),
                "not" => Some("!"),
                "then" => Some("|>"),
                _ => None,
            };
            if let Some(sym) = symbol {
                out.push(Piece::Atom(Atom { text: sym.to_string(), class: Class::Punct }));
                continue;
            }
            let class = if KEYWORDS.contains(&text.as_str()) { Class::Keyword } else { Class::Ident };
            out.push(Piece::Atom(Atom { text, class }));
            continue;
        }
        // `...` (inclusive range) is one token, so it is not split into `..` and `.`
        if c.get(i..i + 3).map(|s| s.iter().collect::<String>()) == Some("...".to_string()) {
            out.push(Piece::Atom(Atom { text: "...".to_string(), class: Class::Punct }));
            i += 3;
            continue;
        }
        // three-character operators (`<<=`, `>>=`), then two-character, then a single character
        if let Some(three) = c.get(i..i + 3).map(|s| s.iter().collect::<String>()) {
            if THREE_CHAR.contains(&three.as_str()) {
                out.push(Piece::Atom(Atom { text: three, class: Class::Punct }));
                i += 3;
                continue;
            }
        }
        if let Some(two) = c.get(i..i + 2).map(|s| s.iter().collect::<String>()) {
            if TWO_CHAR.contains(&two.as_str()) {
                out.push(Piece::Atom(Atom { text: two, class: Class::Punct }));
                i += 2;
                continue;
            }
        }
        out.push(Piece::Atom(Atom { text: ch.to_string(), class: Class::Punct }));
        i += 1;
    }
    out
}

/// `-` or `!` in front of an operand (`-3`, `return -x`), not a binary minus
fn is_unary_position(prev: Option<&Atom>) -> bool {
    match prev {
        None => true,
        Some(a) if a.class == Class::Punct => !matches!(a.text.as_str(), ")" | "]" | "}"),
        Some(a) => a.class == Class::Keyword,
    }
}

/// whether a space goes between two atoms on the same line
/// a `{` that opens a curly, not a block: it comes after a token that starts a value (`(`, `,`, `=`,
/// `:`, an operator, `return`, `throw`, `attach`). a block comes after `)`, a name, `else`, `do`, ...
fn is_curly_open(prev: Option<&Atom>) -> bool {
    match prev {
        None => false,
        Some(p) => match p.class {
            // `?`, `<`, `>` and `->` end a type (`-> int? {`, `map<K, V> {`): a block follows them
            Class::Punct => !matches!(p.text.as_str(), ")" | "]" | "}" | "?" | "<" | ">" | ">>" | "->"),
            Class::Keyword => matches!(p.text.as_str(), "return" | "throw" | "attach"),
            _ => false,
        },
    }
}

/// `curly` is true when `prev` is the `{` of a curly or `next` is the `}` that closes one: a curly
/// hugs its braces, `{1, 2}`, unlike a block, `{ x }`
fn needs_space(prev: &Atom, next: &Atom, prev_unary: bool, generic: usize, curly: bool, prev_closed_generic: bool) -> bool {
    let p = prev.text.as_str();
    let n = next.text.as_str();
    if prev_unary && (p == "-" || p == "!" || p == "~") {
        return false;
    }
    if matches!(p, "(" | "[") || matches!(n, ")" | "]" | "," | ";" | ":" | ".") {
        return false;
    }
    // `n++`, `++n`: the increment hugs its operand (after a name, a number or a closing bracket)
    if p == "++" || p == "--" {
        return false;
    }
    if (n == "++" || n == "--") && (matches!(prev.class, Class::Ident | Class::Namespace) || matches!(p, "]" | ")")) {
        return false;
    }
    // `int?`: the question mark of an optional type hugs its type
    if n == "?" {
        return false;
    }
    if p == "." || n == ".." || p == ".." || n == "..." || p == "..." {
        return false;
    }
    // `int::max`: the property operator hugs both sides
    if p == "::" || n == "::" {
        return false;
    }
    if n == "(" {
        // `array<(int, string)>`: the paren opens a type argument, so it hugs the `<`
        if p == "<" && generic > 0 {
            return false;
        }
        // after an operator (`a + (b)`, `x & (y)`, `= (z)`) the paren opens a new operand: it is spaced
        // `>` is left out: it may close type parameters (`fn add<T>(`), which hug the paren
        // `,` is not in this list: `(1, (2))` keeps the space after the comma, like `[1, (2)]`
        // `a > (b)` is a comparison: its `>` does not close anything, so the paren is spaced like after `+`
        let closing_gt = matches!(p, ">" | ">>") && prev_closed_generic;
        if prev.class == Class::Punct && !matches!(p, ")" | "]" | "}" | "(" | "[") && !closing_gt {
            return true;
        }
        return prev.class == Class::Keyword && SPACED_PAREN_KEYWORDS.contains(&p);
    }
    if n == "[" {
        return !matches!(prev.class, Class::Ident | Class::Namespace) && !matches!(p, ")" | "]");
    }
    // generic brackets: array<int>, map<string, int>, task<int>
    if n == "<" && opens_generic(p) {
        return false;
    }
    if (p == "<" || closes_generic(n) > 0) && generic > 0 {
        return false;
    }
    if p == "{" {
        return !curly && n != "}";
    }
    if n == "}" {
        return !curly && p != "{";
    }
    true
}

// the file in canonical layout. leading and trailing blank lines go, runs of
// blank lines shrink to one, and the file ends with one newline
thread_local! {
    /// the generic structs declared in the file being formatted (`struct Box<T>`): `Box<` opens a
    /// type argument list like `array<`
    static GENERIC_STRUCTS: std::cell::RefCell<std::collections::HashSet<String>> = Default::default();
}

/// remembers the generic structs of `src` before it is formatted or checked
fn remember_generic_structs(src: &str) {
    let mut names = std::collections::HashSet::new();
    let mut rest = src;
    while let Some(i) = rest.find("struct ") {
        let after = rest[i + "struct ".len()..].trim_start();
        let name: String = after.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        let tail = after[name.len()..].trim_start();
        if !name.is_empty() && tail.starts_with('<') {
            names.insert(name);
        }
        rest = &rest[i + "struct ".len()..];
    }
    // a function called with type arguments (`add<int>(3)`) opens one at its call, as a generic struct does
    if let Ok(tokens) = spg_lexer::Lexer::new(src).tokenize() {
        if let Some(callees) = spg_parser::type_app_callees(tokens) {
            names.extend(callees);
        }
    }
    GENERIC_STRUCTS.with(|g| *g.borrow_mut() = names);
}

/// true for the names that open a type argument list: the built-in generic types and the file's generic structs
fn opens_generic(name: &str) -> bool {
    matches!(name, "array" | "map" | "task" | "tuple") || GENERIC_STRUCTS.with(|g| g.borrow().contains(name))
}

pub fn format_source(src: &str) -> String {
    remember_generic_structs(src);
    let src = &spelled_as_symbols(src);
    format_pieces(scan(src), src)
}

/// every `or` written as the language prefers: `||` in an expression, `|` in a union. each formatting
/// entry point starts with this, so a second run changes nothing
pub fn spelled_as_symbols(src: &str) -> String {
    logical_or_as_symbols(&union_or_as_pipe(src))
}

/// a union in a type is written `|`, the symbol the language prefers: `string or int` and `string || int`
/// become `string | int`. the parser says which `or` are unions, so an `or` in an expression is never touched.
/// a file that does not parse keeps its text
fn union_or_as_pipe(src: &str) -> String {
    let Ok(tokens) = spg_lexer::Lexer::new(src).tokenize() else { return src.to_string() };
    let Some(mut spots) = spg_parser::union_or_spots(tokens) else { return src.to_string() };
    if spots.is_empty() {
        return src.to_string();
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    // right to left inside a line: a spot shortened here does not move the columns of the spots before it
    spots.sort_unstable_by(|a, b| b.cmp(a));
    let mut out: Vec<String> = Vec::new();
    for (n, line) in src.split('\n').enumerate() {
        let mut chars: Vec<char> = line.chars().collect();
        for &(_, c) in spots.iter().filter(|s| s.0 == n + 1) {
            // columns are 1-based, in characters, as the lexer counts them
            if c == 0 || c + 1 > chars.len() {
                continue;
            }
            let at = c - 1;
            let is_or = chars[at] == 'o' && chars[at + 1] == 'r' && chars.get(at + 2).map_or(true, |x| !is_word(*x));
            let is_oror = chars[at] == '|' && chars[at + 1] == '|';
            if is_or || is_oror {
                chars.remove(at + 1);
                chars[at] = '|';
            }
        }
        out.push(chars.into_iter().collect());
    }
    out.join("\n")
}

/// the `or` that the parser reads as the logical operator is written `||`, the way `and` is written `&&`.
/// a file that does not parse keeps its text
fn logical_or_as_symbols(src: &str) -> String {
    let Ok(tokens) = spg_lexer::Lexer::new(src).tokenize() else { return src.to_string() };
    let Some(spots) = spg_parser::logical_or_spots(tokens) else { return src.to_string() };
    if spots.is_empty() {
        return src.to_string();
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out: Vec<String> = Vec::new();
    for (n, line) in src.split('\n').enumerate() {
        let mut chars: Vec<char> = line.chars().collect();
        for &(l, c) in &spots {
            // columns are 1-based, in characters, as the lexer counts them
            if l != n + 1 || c == 0 || c + 1 > chars.len() {
                continue;
            }
            let at = c - 1;
            let is_or = chars[at] == 'o' && chars[at + 1] == 'r' && chars.get(at + 2).map_or(true, |x| !is_word(*x));
            if is_or {
                chars[at] = '|';
                chars[at + 1] = '|';
            }
        }
        out.push(chars.into_iter().collect());
    }
    out.join("\n")
}

/// the canonical layout of already scanned pieces. `src` only tells the line ending the file uses
fn format_pieces(pieces: Vec<Piece>, src: &str) -> String {
    let mut out = String::new();
    let mut started = false;
    let mut at_line_start = true;
    let mut pending_blank = false;
    let mut brace: i64 = 0;
    let mut paren: i64 = 0;
    // the paren depth at each open `{`: a block inside `f(fn() { ... })` is indented by its braces,
    // not by the call's parens that were already open when the block began
    let mut open_paren: Vec<i64> = Vec::new();
    // one entry per open `(` or `[`: the continuation level of the line where it opened (see `line_levels`)
    let mut paren_cont: Vec<i64> = Vec::new();
    // the continuation level of the current line, read when a bracket opens on it
    let mut line_cont: i64 = 0;
    // one entry per open `{`: true when it opens a curly (see `is_curly_open`)
    let mut curly_stack: Vec<bool> = Vec::new();
    let mut generic: usize = 0;
    // the atom just written closed a type argument list (`>` of `Box<T>`), so `(` after it hugs
    let mut prev_closed_generic = false;
    let mut prev: Option<Atom> = None;
    // the line that was just left ends with a binary operator: the next line is a continuation, one level deeper.
    // it is set at the line break and read once by the next atom, so consecutive continuation lines stay one level
    let mut continued = false;
    // the last code atom is a continuing operator. a comment does not change it: `1 + // why` still continues
    let mut code_ends_in_operator = false;
    let mut prev_unary = false;
    // the atom before `prev` is `fn`: `prev` is a function's name, so a `<` after it opens type parameters
    let mut fn_name_prev = false;

    for piece in pieces {
        match piece {
            Piece::Gap(newlines) => {
                if !started || newlines == 0 {
                    continue;
                }
                if !at_line_start {
                    out.push('\n');
                    at_line_start = true;
                    continued = code_ends_in_operator;
                }
                pending_blank = newlines > 1;
            }
            Piece::Comment(text) | Piece::Block(text) => {
                if !started {
                    started = true;
                }
                if at_line_start {
                    let (inner, cont) = line_levels(paren, open_paren.last().copied().unwrap_or(0), &paren_cont, continued);
                    line_cont = cont;
                    emit_indent(&mut out, brace, inner + cont, None, pending_blank, &mut started);
                    pending_blank = false;
                    at_line_start = false;
                    continued = false;
                    out.push_str(&text);
                } else {
                    out.push_str("  ");
                    out.push_str(&text);
                }
                prev = None;
            }
            Piece::Atom(atom) => {
                // a line break ends a statement, so an operator that opens a line has nothing before it
                let starts_line = at_line_start;
                if at_line_start {
                    // inside a `(` or `[` the bracket already indents the line: the continuation adds nothing there
                    let (inner, cont) = line_levels(paren, open_paren.last().copied().unwrap_or(0), &paren_cont, continued);
                    line_cont = cont;
                    emit_indent(&mut out, brace, inner + cont, Some(&atom.text), pending_blank, &mut started);
                    pending_blank = false;
                    at_line_start = false;
                    continued = false;
                } else if let Some(p) = &prev {
                    // `fn add<T: Numeric>`: the type parameters hug the name
                    let hug_type_params = fn_name_prev && atom.text == "<";
                    // a curly's own braces hug its values: `{1, 2}`, `{}`
                    let curly_edge = (p.text == "{" && curly_stack.last() == Some(&true))
                        || (atom.text == "}" && curly_stack.last() == Some(&true));
                    if !hug_type_params && needs_space(p, &atom, prev_unary, generic, curly_edge, prev_closed_generic) {
                        out.push(' ');
                    }
                }
                out.push_str(&atom.text);

                match atom.text.as_str() {
                    "{" => {
                        brace += 1;
                        open_paren.push(paren);
                        curly_stack.push(is_curly_open(prev.as_ref()));
                    }
                    "}" => {
                        brace -= 1;
                        open_paren.pop();
                        curly_stack.pop();
                    }
                    "(" | "[" => {
                        paren += 1;
                        paren_cont.push(line_cont);
                    }
                    ")" | "]" => {
                        paren -= 1;
                        paren_cont.pop();
                    }
                    _ => {}
                }
                let mut closed_now = false;
                if atom.text == "<" && (fn_name_prev || prev.as_ref().is_some_and(|p| opens_generic(&p.text))) {
                    generic += 1;
                } else if closes_generic(&atom.text) > 0 && generic > 0 {
                    closed_now = true;
                    generic = generic.saturating_sub(closes_generic(&atom.text));
                }
                prev_closed_generic = closed_now;
                prev_unary = atom.class == Class::Punct
                    && matches!(atom.text.as_str(), "-" | "!" | "~")
                    && is_unary_position(if starts_line { None } else { prev.as_ref() });
                fn_name_prev = atom.class == Class::Ident && prev.as_ref().is_some_and(|p| p.text == "fn");
                code_ends_in_operator = continues_line(&atom);
                prev = Some(atom);
            }
        }
    }
    if !at_line_start {
        out.push('\n');
    }
    // a file with Windows line endings keeps them: the formatter writes its lines with `\n`, and the
    // file's own `\r\n` style is put back, so a CRLF file that is already formatted is not reported as changed
    if src.contains("\r\n") {
        out = out.replace('\n', "\r\n");
    }
    out
}

/// the levels of a line that starts while `paren` brackets are open, the last `{` having `block_paren` of them open
/// before it. returns (levels inside the brackets, continuation): a line inside a `(` or `[` gets one level per
/// bracket, and the level of the line where the outermost of them opened (`2 * (3 +` on a continued line is one
/// level deeper), so its inner lines stay under it. outside brackets the line gets the continuation when the line
/// before ended in an operator
fn line_levels(paren: i64, block_paren: i64, paren_cont: &[i64], continued: bool) -> (i64, i64) {
    let inner = paren - block_paren;
    if inner > 0 {
        let base = usize::try_from(block_paren).ok().and_then(|i| paren_cont.get(i)).copied().unwrap_or(0);
        (inner + base, 0)
    } else {
        (inner, i64::from(continued && inner == 0))
    }
}

/// an operator that, at the end of a line, means the expression goes on in the next line. `<` and `>` are not
/// here: they also close a type's brackets (`map<string, int>`), so a line ending in one is not a continuation
fn continues_line(atom: &Atom) -> bool {
    match atom.class {
        Class::Punct => matches!(
            atom.text.as_str(),
            "+" | "-" | "*" | "/" | "%" | "==" | "!=" | "<=" | ">=" | "&&" | "||" | "&" | "|" | "^" | "<<" | ">>"
                | "|>" | "??" | "=" | "+=" | "-=" | "*=" | "/=" | "%="
        ),
        Class::Keyword => matches!(atom.text.as_str(), "and" | "or"),
        _ => false,
    }
}

/// starts a line: the blank line first (if the source had one), then the indent.
/// a line that opens with `}`, `)` or `]` is printed one level out
fn emit_indent(out: &mut String, brace: i64, paren: i64, first: Option<&str>, blank: bool, started: &mut bool) {
    if *started && !out.is_empty() && blank {
        out.push('\n');
    }
    let mut level = brace + paren;
    if let Some(text) = first {
        if text == "}" || text == ")" || text == "]" {
            level -= 1;
        }
    }
    let level = level.max(0) as usize;
    for _ in 0..level {
        out.push_str("    ");
    }
    *started = true;
}

fn comments(src: &str) -> Vec<String> {
    scan(src)
        .into_iter()
        .filter_map(|p| match p {
            Piece::Comment(t) | Piece::Block(t) => Some(t),
            _ => None,
        })
        .collect()
}

fn token_kinds(src: &str) -> Result<Vec<TokenKind>, String> {
    spg_lexer::Lexer::new(src)
        .tokenize()
        .map(|tokens| tokens.into_iter().map(|t| t.kind).collect())
        .map_err(|e| e.to_string())
}

/// why a file can't be formatted safely. the scary list.
#[derive(Debug, Clone, PartialEq)]
pub enum FmtError {
    /// the file doesn't lex, so its tokens can't be compared
    Lex(String),
    /// the formatted text would lex to different tokens
    TokensChanged,
    /// the formatted text would have different comments
    CommentsChanged,
    /// the formatted text has different directives (`#>`)
    DirectivesChanged,
    /// formatting the formatted text again changes it (not a fixed point. bad.)
    NotStable,
    /// the compact text would parse to a different program
    AstChanged,
    /// the encoded text would not run the same program with the names swapped back
    EncodeChanged,
    /// the file does not parse, so the program cannot be compared
    NotParsed,
    /// the new names would clash or land on a reserved word (the message says which)
    CaseConflict(String),
    /// the renamed program would parse to a different tree
    CaseChanged,
}

impl std::fmt::Display for FmtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FmtError::Lex(e) => write!(f, "the file does not lex, so it cannot be formatted: {}", e),
            FmtError::TokensChanged => write!(f, "the formatter would change the tokens of the program (not written)"),
            FmtError::CommentsChanged => write!(f, "the formatter would change a comment (not written)"),
            FmtError::DirectivesChanged => write!(f, "the formatter would change a #> directive (not written)"),
            FmtError::NotStable => write!(f, "formatting the result again changes it (not written)"),
            FmtError::AstChanged => write!(f, "the compact text would parse to a different program (not written)"),
            FmtError::EncodeChanged => write!(f, "the encoded text would not run the same program (not written)"),
            FmtError::NotParsed => write!(f, "the file does not parse, so it cannot be checked (not written)"),
            FmtError::CaseConflict(why) => write!(f, "could not rename: {} (not written)", why),
            FmtError::CaseChanged => write!(f, "renaming would change the program (not written)"),
        }
    }
}

/// formats `src` and proves the result is safe: same tokens, same
/// comments, same directives, and a fixed point. returns the formatted text
pub fn check(src: &str) -> Result<String, FmtError> {
    remember_generic_structs(src);
    // the union `or` the formatter writes as `|` is the one token change it makes on purpose: the input is
    // compared after that rewrite, so every other token is still checked
    let before = token_kinds(&union_or_as_pipe(src)).map_err(FmtError::Lex)?;
    let out = format_source(src);
    if token_kinds(&out).map_err(FmtError::Lex)? != before {
        return Err(FmtError::TokensChanged);
    }
    if comments(&out) != comments(src) {
        return Err(FmtError::CommentsChanged);
    }
    let (a, b) = (spg_lexer::read_file_spec(src), spg_lexer::read_file_spec(&out));
    match (a, b) {
        (Ok(a), Ok(b)) => {
            if a.strict != b.strict || a.timeout_ms != b.timeout_ms {
                return Err(FmtError::DirectivesChanged);
            }
        }
        _ => return Err(FmtError::DirectivesChanged),
    }
    if format_source(&out) != out {
        return Err(FmtError::NotStable);
    }
    Ok(out)
}

// ---- compact layouts: `--min` (keeps comments) and `--min-nc` (drops them) ----

mod encode;
pub use encode::encode_sources;

// the opt-in transforms of `spg fmt --case`, `spg fmt --expand` and the `;` of `spg fmt --full`
mod case;
mod expand;
mod semi;
pub use case::rename_case;
pub use expand::expand_blocks;
pub use semi::add_semicolons;

/// the layout `spg fmt` writes. canonical is the default; compact drops the
/// indentation, the blank lines and every space that isn't needed
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Layout {
    Canonical,
    /// `keep_comments` is `--min`; without it (`--min-nc`) the comments go too
    Compact { keep_comments: bool },
}

/// `spg fmt` in the given layout, proved safe the same way `check` proves the canonical one
pub fn check_layout(src: &str, layout: Layout) -> Result<String, FmtError> {
    remember_generic_structs(src);
    match layout {
        Layout::Canonical => check(src),
        Layout::Compact { keep_comments } => check_compact(src, keep_comments),
    }
}

fn is_word_start(s: &str) -> bool {
    s.chars().next().is_some_and(|c| is_word_char(c) || matches!(c, '@' | '#' | '"' | '\''))
}

fn is_word_end(s: &str) -> bool {
    s.chars().last().is_some_and(|c| is_word_char(c) || matches!(c, '"' | '\''))
}

/// a space goes between two atoms of the compact layout only when, without it,
/// they would lex as one token: two words, or two operators that fuse (`- -x`)
fn compact_space(prev: &Atom, next: &Atom) -> bool {
    if is_word_end(&prev.text) && is_word_start(&next.text) {
        return true;
    }
    if prev.class == Class::Punct && next.class == Class::Punct {
        if let (Some(a), Some(b)) = (prev.text.chars().last(), next.text.chars().next()) {
            let pair: String = [a, b].iter().collect();
            return TWO_CHAR.contains(&pair.as_str());
        }
    }
    false
}

/// what a `(`, `[` or `{` opens. a `Decl` body (a struct, an enum, the arms of a
/// `when`, a struct literal) takes no `;`: its parser reads the lines by their
/// position, not by a separator
#[derive(Debug, Clone, Copy, PartialEq)]
enum Open {
    Paren { when: bool },
    Bracket,
    Block,
    Decl,
    /// the body of a `struct`, `enum` or `namespace` declaration: a Decl that closes like a block
    Body,
    /// the body of a `do`: read like a Decl by the compact layout, but it closes like a block
    Do,
}

/// the line break after an atom becomes `;` when the parser reads it as the end of
/// a statement. it does not, after an operator or `,`, inside `(`, `[` or a `Decl`
/// body, before a `)`, `]` or `}`, before a `{`, or before `else`, `elif` and `catch`
fn compact_semi(last_cont: bool, next: Option<&Atom>, stack: &[Open]) -> bool {
    if last_cont || matches!(stack.last(), Some(Open::Paren { .. }) | Some(Open::Bracket) | Some(Open::Decl) | Some(Open::Body) | Some(Open::Do)) {
        return false;
    }
    match next {
        None => false,
        Some(a) => match a.class {
            // `-` and `(` and `[` start a statement after a newline (the parser stops there);
            // any other punctuation is a continuation or a closing bracket
            Class::Punct => matches!(a.text.as_str(), "(" | "[" | "-" | "!" | "~" | "++" | "--"),
            Class::Keyword => !matches!(a.text.as_str(), "else" | "elif" | "catch"),
            _ => true,
        },
    }
}

/// the first atom after `from`, skipping gaps and comments
fn next_atom(pieces: &[Piece], from: usize) -> Option<&Atom> {
    pieces[from + 1..].iter().find_map(|p| match p {
        Piece::Atom(a) => Some(a),
        _ => None,
    })
}

/// the compact text of `src`: no indentation, no blank lines, no space where it
/// isn't needed. statement ends become `;`. with `keep_comments` false, comments go
pub fn format_compact(src: &str, keep_comments: bool) -> String {
    remember_generic_structs(src);
    let src = &spelled_as_symbols(src);
    format_compact_pieces(scan(src), keep_comments)
}

/// the compact layout of already scanned pieces (`--enc` renames names in them first)
fn format_compact_pieces(pieces: Vec<Piece>, keep_comments: bool) -> String {
    compact_walk(&pieces, keep_comments, &mut Vec::new(), false)
}

/// the piece indices after which the compact layout writes a `;`, for `spg fmt --full`.
/// the same walk as the compact layout, so the `;` go exactly where they are proven safe
pub(crate) fn semicolon_sites(pieces: &[Piece]) -> Vec<usize> {
    let mut sites = Vec::new();
    compact_walk(pieces, false, &mut sites, true);
    sites
}

/// the walk behind the compact layout. every `;` it writes is also recorded in `sites` as the
/// index of the atom before it. `extra` (only `--full`, whose output is thrown away) also
/// records the statement ends the compact layout leaves bare: the last statement of a block
/// (before its `}`) and the last statement of the file
fn compact_walk(pieces: &[Piece], keep_comments: bool, sites: &mut Vec<usize>, extra: bool) -> String {
    let mut out = String::new();
    // the piece index of `last`
    let mut last_idx: usize = 0;
    // the atom before `last` (`namespace` in `namespace som {`), and whether `last` is a `}` that closed a block
    let mut last2 = String::new();
    let mut last_block_end = false;
    // the last atom written, and whether it expects more (an operator, a `,`, `fn`...)
    let mut last: Option<Atom> = None;
    let mut last_cont = false;
    let mut stack: Vec<Open> = Vec::new();
    let mut generic: usize = 0;
    let mut fn_name_prev = false;
    // `struct` or `enum` (or `when`) was just read: its `{` is a Decl body
    let mut pending_decl = false;
    let mut pending_when = false;
    // the atom just written closed a `when (...)`: the `{` after it is its arms
    let mut closed_when = false;
    // a line break was seen since the last atom
    let mut newline = false;
    // a line comment or `#>` directive ends its line: the next thing starts a new one
    let mut need_eol = false;

    for (idx, piece) in pieces.iter().enumerate() {
        match piece {
            Piece::Gap(_) => newline = true,
            Piece::Comment(text) => {
                if !keep_comments {
                    continue;
                }
                if need_eol {
                    out.push('\n');
                    last = None;
                } else if last.is_some() {
                    if newline {
                        if compact_semi(last_cont, next_atom(pieces, idx), &stack) {
                            out.push(';');
                            sites.push(last_idx);
                        }
                    } else if !out.ends_with(';') {
                        out.push(' ');
                    }
                }
                out.push_str(text);
                need_eol = true;
                newline = false;
            }
            Piece::Block(text) => {
                if !keep_comments {
                    continue;
                }
                // it sits between two things on the line: a space keeps it apart from both
                if last.is_some() && !out.ends_with('\n') && !out.ends_with(';') {
                    out.push(' ');
                }
                out.push_str(text);
                out.push(' ');
            }
            Piece::Atom(a) if a.class == Class::Directive => {
                // a directive is a whole line of its own
                if need_eol || last.is_some() {
                    out.push('\n');
                }
                out.push_str(&a.text);
                need_eol = true;
                last = None;
                newline = false;
            }
            Piece::Atom(a) => {
                if need_eol {
                    out.push('\n');
                    need_eol = false;
                    last = None;
                    newline = false;
                }
                if extra && newline && a.text == "}" && matches!(stack.last(), Some(Open::Block) | Some(Open::Do)) && !last_cont {
                    if let Some(prev) = &last {
                        if prev.text != "{" && prev.text != ";" && !last_block_end {
                            sites.push(last_idx);
                        }
                    }
                }
                if let Some(prev) = &last {
                    if newline && prev.text != ";" && compact_semi(last_cont, Some(a), &stack) {
                        out.push(';');
                        // --full: no `;` after the `}` of a block or a declaration body
                        if !(extra && prev.text == "}" && last_block_end) {
                            sites.push(last_idx);
                        }
                    } else if compact_space(prev, a) {
                        out.push(' ');
                    }
                }
                let was_closed_when = closed_when;
                closed_when = false;
                let closing = closes_generic(&a.text) > 0 && generic > 0;
                let opening = a.text == "<"
                    && (fn_name_prev || last.as_ref().is_some_and(|p| opens_generic(&p.text)));
                if opening {
                    generic += 1;
                } else if closing {
                    generic = generic.saturating_sub(closes_generic(&a.text));
                }
                let mut this_block_end = false;
                if a.class == Class::Punct {
                    match a.text.as_str() {
                        "(" => {
                            stack.push(Open::Paren { when: pending_when });
                            pending_when = false;
                        }
                        "[" => stack.push(Open::Bracket),
                        "{" => {
                            // `let { x, y } = p`: a pattern is not a block (no `;` inside it)
                            let decl = pending_decl
                                || (was_closed_when && last.as_ref().is_some_and(|p| p.text == ")"))
                                || last.as_ref().is_some_and(|p| p.class == Class::Ident || p.text == "let");
                            // `struct`, `enum` and `namespace` bodies are declarations, not values
                            let body = pending_decl
                                || (last.as_ref().is_some_and(|p| p.class == Class::Ident)
                                    && matches!(last2.as_str(), "namespace"));
                            let do_body = last.as_ref().is_some_and(|p| p.text == "do");
                            stack.push(if body {
                                Open::Body
                            } else if do_body {
                                Open::Do
                            } else if decl {
                                Open::Decl
                            } else {
                                Open::Block
                            });
                            pending_decl = false;
                        }
                        ")" => {
                            if let Some(Open::Paren { when }) = stack.pop() {
                                closed_when = when;
                            }
                        }
                        "]" => {
                            stack.pop();
                        }
                        "}" => {
                            this_block_end = matches!(stack.pop(), Some(Open::Block) | Some(Open::Body) | Some(Open::Do));
                        }
                        _ => {}
                    }
                }
                if a.class == Class::Keyword && matches!(a.text.as_str(), "struct" | "enum") {
                    pending_decl = true;
                }
                if a.class == Class::Keyword && a.text == "when" {
                    pending_when = true;
                }
                let cont = match a.class {
                    Class::Punct => !matches!(a.text.as_str(), ")" | "]" | "}" | "++" | "--" | "?") && !closing,
                    Class::Keyword => !matches!(
                        a.text.as_str(),
                        "return" | "break" | "continue" | "true" | "false" | "int" | "float" | "bool" | "string" | "void" | "array"
                    ),
                    Class::Ident => a.text == "install",
                    _ => false,
                };
                fn_name_prev = a.class == Class::Ident && last.as_ref().is_some_and(|p| p.text == "fn");
                out.push_str(&a.text);
                last2 = last.as_ref().map(|p| p.text.clone()).unwrap_or_default();
                last = Some(a.clone());
                last_idx = idx;
                last_block_end = this_block_end;
                last_cont = cont;
                newline = false;
            }
        }
    }
    // the file ends on a statement: its `;` goes last, unless it ends on a block's `}`
    if extra && stack.is_empty() && !last_cont {
        if let Some(prev) = &last {
            if prev.text != "}" && prev.text != ";" {
                sites.push(last_idx);
            }
        }
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn check_compact(src: &str, keep_comments: bool) -> Result<String, FmtError> {
    // same rule as `check`: the union `or` rewrite is the one token change on purpose
    let before = token_kinds(&union_or_as_pipe(src)).map_err(FmtError::Lex)?;
    let out = format_compact(src, keep_comments);
    let after = token_kinds(&out).map_err(FmtError::Lex)?;
    // the only token the compact layout adds is the `;` that replaces a line break
    let without_semis = |kinds: Vec<TokenKind>| -> Vec<TokenKind> {
        kinds.into_iter().filter(|k| *k != TokenKind::Semicolon).collect()
    };
    if without_semis(after) != without_semis(before) {
        return Err(FmtError::TokensChanged);
    }
    let want = if keep_comments { comments(src) } else { Vec::new() };
    if comments(&out) != want {
        return Err(FmtError::CommentsChanged);
    }
    match (spg_lexer::read_file_spec(src), spg_lexer::read_file_spec(&out)) {
        (Ok(a), Ok(b)) if a.strict == b.strict && a.timeout_ms == b.timeout_ms => {}
        _ => return Err(FmtError::DirectivesChanged),
    }
    // the same program, read again: the tree must match once the positions are blanked
    if let Some(shape) = program_shape(src) {
        if program_shape(&out) != Some(shape) {
            return Err(FmtError::AstChanged);
        }
    }
    if format_compact(&out, keep_comments) != out {
        return Err(FmtError::NotStable);
    }
    Ok(out)
}

/// the parsed program with its positions blanked: two texts that parse to the same
/// tree have the same shape, however their lines and columns differ
fn program_shape(src: &str) -> Option<String> {
    let tokens = spg_lexer::Lexer::new(src).tokenize().ok()?;
    let program = spg_parser::Parser::new(tokens).parse_program().ok()?;
    Some(strip_positions(&format!("{:?}", program)))
}

/// blanks the positions. the parser also names its temporaries after where they
/// are (`$let_7_1`), so those digits go too: the names only need to be unique
fn strip_positions(debug: &str) -> String {
    let mut out = String::with_capacity(debug.len());
    let mut rest = debug;
    while let Some(at) = rest.find("Pos {") {
        out.push_str(&rest[..at]);
        out.push_str("Pos");
        match rest[at..].find('}') {
            Some(end) => rest = &rest[at + end + 1..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    blank_temp_positions(&out)
}

/// `$name_12_34` becomes `$name`: a generated name with its line and column cut off
fn blank_temp_positions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c != '$' {
            continue;
        }
        while let Some(&n) = chars.peek() {
            if n.is_ascii_alphabetic() {
                out.push(n);
                chars.next();
            } else {
                break;
            }
        }
        // the `_line_col` tail: `_` then digits, repeated
        loop {
            let mut ahead = chars.clone();
            if ahead.next() != Some('_') {
                break;
            }
            let digits = ahead.clone().take_while(|d| d.is_ascii_digit()).count();
            if digits == 0 {
                break;
            }
            for _ in 0..=digits {
                chars.next();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(src: &str) -> String {
        format_source(src)
    }

    #[test]
    fn spaces_around_operators_and_after_commas() {
        assert_eq!(fmt("let x=1+2*3\n"), "let x = 1 + 2 * 3\n");
        assert_eq!(fmt("print(a,b ,c)\n"), "print(a, b, c)\n");
        assert_eq!(fmt("let y = f( 1 )\n"), "let y = f(1)\n");
    }

    #[test]
    fn indentation_follows_braces() {
        let src = "function f(x:int)->int{\nif (x>0){\nreturn 1\n}\nreturn 0\n}\n";
        let want = "function f(x: int) -> int {\n    if (x > 0) {\n        return 1\n    }\n    return 0\n}\n";
        assert_eq!(fmt(src), want);
    }

    #[test]
    fn blank_lines_collapse_to_one_and_edges_go() {
        assert_eq!(fmt("\n\nlet a = 1\n\n\n\nlet b = 2\n\n\n"), "let a = 1\n\nlet b = 2\n");
    }

    #[test]
    fn comments_stay_put_with_their_line() {
        let src = "// topo\nlet a = 1 // lado\n\n// bloco\nfunction f() -> void {\n// dentro\n}\n";
        let want = "// topo\nlet a = 1  // lado\n\n// bloco\nfunction f() -> void {\n    // dentro\n}\n";
        assert_eq!(fmt(src), want);
    }

    #[test]
    fn strings_are_kept_byte_for_byte_including_interpolation() {
        let src = "print(\"a \\\"q\\\"  ${ x+1 }\")\nprint('cru  ${y}')\n";
        let out = fmt(src);
        assert!(out.contains("\"a \\\"q\\\"  ${ x+1 }\""), "{}", out);
        assert!(out.contains("'cru  ${y}'"), "{}", out);
    }

    #[test]
    fn unary_minus_and_generics_are_tight() {
        assert_eq!(fmt("let n = -3\n"), "let n = -3\n");
        assert_eq!(fmt("let a = x - 3\n"), "let a = x - 3\n");
        assert_eq!(fmt("let m: map<string,int> = [:]\n"), "let m: map<string, int> = [:]\n");
        assert_eq!(fmt("let xs: array<int> = []\n"), "let xs: array<int> = []\n");
    }

    #[test]
    fn bitwise_operators_and_shifts_are_kept_and_spaced() {
        assert_eq!(fmt("let x = a&b|c^d\n"), "let x = a & b | c ^ d\n");
        assert_eq!(fmt("let x = 1<<n>>2\n"), "let x = 1 << n >> 2\n");
        assert_eq!(fmt("x<<=2\n"), "x <<= 2\n");
        assert_eq!(fmt("x>>=2\n"), "x >>= 2\n");
        assert_eq!(fmt("x&=y\nx|=y\nx^=y\n"), "x &= y\nx |= y\nx ^= y\n");
        assert_eq!(fmt("let y = ~a\n"), "let y = ~a\n");
        assert_eq!(fmt("let g: array<array<int>> = [[1]]\n"), "let g: array<array<int>> = [[1]]\n");
        assert_eq!(fmt("print(a + (b))\n"), "print(a + (b))\n");
    }

    #[test]
    fn function_type_parameters_hug_the_name() {
        assert_eq!(fmt("fn add<T: Numeric>(n: T) -> T {\n    return n\n}\n"), "fn add<T: Numeric>(n: T) -> T {\n    return n\n}\n");
        assert_eq!(fmt("fn f<A: int or float, B>(a: A, b: B) -> A {\n    return a\n}\n"), "fn f<A: int | float, B>(a: A, b: B) -> A {\n    return a\n}\n");
    }

    #[test]
    fn explicit_type_arguments_stay_together() {
        // a call with type arguments hugs them, and a comparison keeps its spaces
        assert_eq!(fmt("fn add<T>(a: T) -> T {\n    return a\n}\nprintln(add<int>(3))\n"), "fn add<T>(a: T) -> T {\n    return a\n}\nprintln(add<int>(3))\n");
        assert_eq!(fmt("let x = 1\nif (x < 2) {\n    x = 3\n}\n"), "let x = 1\nif (x < 2) {\n    x = 3\n}\n");
    }

    #[test]
    fn or_is_the_operator_in_expressions_and_a_union_in_types() {
        // a union in a type is written `|`, whether it was written `or`, `||` or `|`
        assert_eq!(fmt("fn show(v: int or float) {\n    print(v)\n}\n"), "fn show(v: int | float) {\n    print(v)\n}\n");
        assert_eq!(fmt("let a: string || int = 6\n"), "let a: string | int = 6\n");
        assert_eq!(fmt("fn show(v: int | float) {\n    print(v)\n}\n"), "fn show(v: int | float) {\n    print(v)\n}\n");
        // an `or` operator is written `||`, however deep it is (`and` is `&&` the same way)
        assert_eq!(fmt("let a = x or y\n"), "let a = x || y\n");
        assert_eq!(fmt("if (y and (v or b)) {\n    x()\n}\n"), "if (y && (v || b)) {\n    x()\n}\n");
        // the word inside a string is text, not an operator
        assert_eq!(fmt("let s = \"or\"\n"), "let s = \"or\"\n");
    }

    #[test]
    fn install_std_hash_stays_tight() {
        assert_eq!(fmt("attach #ps\n"), "attach #ps\n");
        assert_eq!(fmt("attach   #ps\n"), "attach #ps\n");
        assert_eq!(fmt("attach \"./a.spg\"\n"), "attach \"./a.spg\"\n");
    }

    #[test]
    fn lambda_and_function_type_have_no_space_before_paren() {
        assert_eq!(fmt("let f = function (x:int)->int { return x }\n"), "let f = function(x: int) -> int { return x }\n");
        assert_eq!(fmt("function ap(f: function (int)->int) -> int { return f(1) }\n"), "function ap(f: function(int) -> int) -> int { return f(1) }\n");
    }

    #[test]
    fn directive_line_is_normalized() {
        assert_eq!(fmt("#>   strict\n\nlet a = 1\n"), "#> strict\n\nlet a = 1\n");
    }

    #[test]
    fn multi_line_string_is_not_reindented() {
        let src = "function f() -> void {\nprint(\"line 1\nlinha 2\")\n}\n";
        assert_eq!(fmt(src), "function f() -> void {\n    print(\"line 1\nlinha 2\")\n}\n");
    }

    #[test]
    fn check_accepts_and_is_idempotent() {
        let src = "function f(x:int)->int{\nreturn x*2 // dobro\n}\nprint(f(2))\n";
        let out = check(src).expect("a well-formed file formats");
        assert_eq!(check(&out).unwrap(), out);
    }

    #[test]
    fn check_refuses_a_file_that_does_not_lex() {
        assert!(matches!(check("let a = \"no end\n"), Err(FmtError::Lex(_))));
    }

    #[test]
    fn check_keeps_directives() {
        let out = check("#> strict\nlet a = 1\n").unwrap();
        assert!(out.starts_with("#> strict\n"));
    }
}

#[cfg(test)]
mod operator_tests {
    use super::*;

    #[test]
    fn logical_operators_stay_whole() {
        assert_eq!(format_source("if (a&&b||c) { }\n"), "if (a && b || c) {}\n");
        assert!(check("let k = x&&y\n").is_ok());
    }
}

#[cfg(test)]
mod optional_tests {
    use super::*;

    #[test]
    fn optional_types_hug_their_question_mark() {
        assert_eq!(format_source("let x:int?=none\n"), "let x: int? = none\n");
        assert_eq!(format_source("let m: map<string,int?> = [:]\n"), "let m: map<string, int?> = [:]\n");
        assert_eq!(format_source("function f(a:array<int>?)->int? { return none }\n"), "function f(a: array<int>?) -> int? { return none }\n");
    }

    #[test]
    fn coalesce_is_a_spaced_binary_operator() {
        assert_eq!(format_source("let y = a??b??-1\n"), "let y = a ?? b ?? -1\n");
        assert!(check("let y = a??b\n").is_ok());
    }

    #[test]
    fn semicolons_are_kept_and_hug_the_statement_before_them() {
        assert_eq!(format_source("let a = 1; let b = 2 ;\n"), "let a = 1; let b = 2;\n");
        assert_eq!(format_source("print(a);;print(b)\n"), "print(a);; print(b)\n");
    }
}

#[cfg(test)]
mod compact_tests {
    use super::*;

    fn min(src: &str) -> String {
        format_compact(src, true)
    }

    fn min_nc(src: &str) -> String {
        format_compact(src, false)
    }

    #[test]
    fn spaces_go_where_they_are_not_needed() {
        assert_eq!(min("let arr = [1, 2, 3]\n"), "let arr=[1,2,3]\n");
        assert_eq!(min("print (\"something\" )\n"), "print(\"something\")\n");
        assert_eq!(min("let n = -3\n"), "let n=-3\n");
        assert_eq!(min("let a = x - -3\n"), "let a=x- -3\n");
    }

    #[test]
    fn spaces_stay_between_words_and_fusing_operators() {
        assert_eq!(min("let x = 2 if (x) {}\n"), "let x=2 if(x){}\n");
        assert_eq!(min("let a = b = =c\n"), "let a=b= =c\n");
        assert_eq!(min("return x\n"), "return x\n");
    }

    #[test]
    fn the_example_of_the_block_collapses_to_one_line() {
        let src = "let ex = 2\nif (ex == 2) {\n   print(true)\n} else {\n   print(false)\n}\n";
        assert_eq!(min(src), "let ex=2;if(ex==2){print(true)}else{print(false)}\n");
    }

    #[test]
    fn comments_stay_on_their_own_line_with_min() {
        let src = "// this prints something\n\nprint (\"something\" )\n";
        assert_eq!(min(src), "// this prints something\nprint(\"something\")\n");
        assert_eq!(min_nc(src), "print(\"something\")\n");
    }

    #[test]
    fn a_trailing_comment_keeps_its_line() {
        assert_eq!(min("let a = 1 // lado\nlet b = 2\n"), "let a=1 // lado\nlet b=2\n");
    }

    #[test]
    fn a_line_break_before_a_paren_or_minus_stays_a_statement_break() {
        assert_eq!(min("f\n(0)\n"), "f;(0)\n");
        assert_eq!(min("let a = b\n-3\n"), "let a=b;-3\n");
    }

    #[test]
    fn a_bracket_opened_on_a_continued_line_indents_its_own_lines_from_it() {
        assert_eq!(format_source("let n = 1 +\n2 * (3 +\n4)\n"), "let n = 1 +\n    2 * (3 +\n        4)\n");
        assert_eq!(format_source("let n = [1 +\n2]\n"), "let n = [1 +\n    2]\n");
    }

    #[test]
    fn an_operator_at_the_start_of_a_line_still_continues_the_expression() {
        assert_eq!(min("let x = a\n+ b\n"), "let x=a+b\n");
        assert_eq!(min("let x =\n 5\n"), "let x=5\n");
    }

    #[test]
    fn else_and_catch_stay_attached_to_their_block() {
        assert_eq!(min("try {\nthrow \"x\"\n}\ncatch (e) {\n}\n"), "try{throw \"x\"}catch(e){}\n");
    }

    #[test]
    fn return_ends_at_the_line_break() {
        assert_eq!(min("fn f() -> int {\n    return\n}\n"), "fn f()->int{return}\n");
        assert_eq!(min("fn f() -> int {\n    return\n    1\n}\n"), "fn f()->int{return;1}\n");
    }

    #[test]
    fn breaks_inside_parens_and_brackets_disappear() {
        assert_eq!(min("let xs = [\n 1,\n 2\n]\n"), "let xs=[1,2]\n");
        assert_eq!(min("print(\n 1,\n 2\n)\n"), "print(1,2)\n");
    }

    #[test]
    fn strings_come_out_byte_for_byte() {
        let src = "print(\"a  ${ x + 1 }\")\n";
        assert_eq!(min(src), "print(\"a  ${ x + 1 }\")\n");
    }

    #[test]
    fn directives_keep_their_own_line() {
        let src = "#> safe-party\nlet a = 1\n";
        assert_eq!(min(src), "#> safe-party\nlet a=1\n");
    }

    #[test]
    fn check_compact_accepts_the_examples_and_rejects_nothing_it_should_not() {
        let src = "let ex = 2\nif (ex == 2) {\n   print(true)\n} else {\n   print(false)\n}\n";
        assert!(check_layout(src, Layout::Compact { keep_comments: true }).is_ok());
        assert!(check_layout(src, Layout::Compact { keep_comments: false }).is_ok());
    }
}

#[cfg(test)]
mod block_comment_tests {
    use super::*;

    #[test]
    fn block_comments_follow_the_same_rule_as_line_comments() {
        let src = "/* secret\n  two lines */\nlet a = 1\n";
        assert_eq!(format_compact(src, false), "let a=1\n");
        assert_eq!(format_compact(src, true), "/* secret\n  two lines */ let a=1\n");
        assert!(check_layout(src, Layout::Compact { keep_comments: false }).is_ok());
        assert!(check_layout(src, Layout::Compact { keep_comments: true }).is_ok());
    }

    #[test]
    fn canonical_keeps_block_comments() {
        assert!(format_source("/* note */\nlet a = 1\n").contains("/* note */"));
    }
}

#[cfg(test)]
mod curly_spacing_tests {
    use super::*;

    #[test]
    fn a_curly_hugs_its_braces_and_a_block_keeps_its_spaces() {
        assert_eq!(format_source("f({ 1 , 2 })\n"), "f({1, 2})\n");
        assert_eq!(format_source("attach {#cmp,\"x.spg\"}\n"), "attach {#cmp, \"x.spg\"}\n");
        assert_eq!(format_source("let a = {}\n"), "let a = {}\n");
        // a block after a type (`-> int? {`) is a block, not a curly
        assert_eq!(format_source("fn g() -> int?{return none}\n"), "fn g() -> int? { return none }\n");
    }
}

