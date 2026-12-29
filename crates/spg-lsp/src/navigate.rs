//! hover and go-to-definition, read from the document's tokens (like the
//! completion and signature help. no full resolve, so it works while the
//! buffer is half-typed).
//!
//! `declarations` lists everything a name can refer to in one file: functions,
//! methods, structs and their fields, enums, `let`/`const`, and params.
//! `target` picks the one a name at the cursor means: the nearest declaration
//! before it, else a file-level one, else the file it's imported from.

use crate::signature::{self, read_type, Signature};
use spg_lexer::{Token, TokenKind as T};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Function,
    Method,
    Struct,
    Enum,
    /// a variant of an enum (`Circle` in `enum Shape { Circle(float) }`); `owner` is the enum's name
    Variant,
    Let,
    Param,
    Field,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Decl {
    pub name: String,
    pub kind: Kind,
    /// index of the name's token: the declaration's position
    pub index: usize,
    /// 1-based line and column of the name, as the lexer reports them
    pub line: usize,
    pub col: usize,
    /// type text (`int`, `Point`, `fn(int) -> int`), or the signature label
    /// for a callable. empty when nothing is known
    pub ty: String,
    /// the struct a method or field belongs to
    pub owner: Option<String>,
    /// for callables: the params and return type, for signature help
    pub sig: Option<Signature>,
}

fn kind_at(tokens: &[Token], i: usize) -> Option<&T> {
    tokens.get(i).map(|t| &t.kind)
}

fn decl(name: &str, kind: Kind, tokens: &[Token], index: usize, ty: String, owner: Option<String>, sig: Option<Signature>) -> Decl {
    Decl {
        name: name.to_string(),
        kind,
        index,
        line: tokens[index].line,
        col: tokens[index].col,
        ty,
        owner,
        sig,
    }
}

/// the type a `let` gets from its value when there's no annotation: literals,
/// struct literals (`Point { .. }`) and lambdas / function values
fn inferred(tokens: &[Token], i: usize, mdecls: &crate::members::Decls) -> String {
    match kind_at(tokens, i) {
        Some(T::Int(_)) => "int".into(),
        Some(T::Float(_)) => "float".into(),
        Some(T::Str(_)) => "string".into(),
        Some(T::Bool(_)) => "bool".into(),
        // a lambda: its param TYPES, which read_type doesn't take from `x: T` pairs
        Some(T::Function) if kind_at(tokens, i + 1) == Some(&T::LParen) => {
            let Some((params, close)) = signature::read_params(tokens, i + 1) else {
                return String::new();
            };
            let types: Vec<String> = params.into_iter().map(|(_, t)| t).collect();
            format!("fn({}) -> {}", types.join(", "), signature::return_after(tokens, close))
        }
        Some(T::Function) => read_type(tokens, i).0,
        // `let r = add(1, 2)`: the return type of a plain function declared in this file
        Some(T::Ident(name)) if kind_at(tokens, i + 1) == Some(&T::LParen) => call_return_type(tokens, name),
        // `Box { value: 3 }`: the struct, with its type arguments when it is generic
        Some(T::Ident(name)) if kind_at(tokens, i + 1) == Some(&T::LBrace) => {
            match matching_close_brace(tokens, i + 1) {
                Some(end) => crate::members::literal_struct_type(tokens, i + 1, end, name, mdecls),
                None => name.clone(),
            }
        }
        _ => String::new(),
    }
}

/// the return type of the function `name` declared in this file, for `let r = name(..)`. a generic
/// function's return type depends on each call, so it is left out, as is a name not declared here
pub fn call_return_type(tokens: &[Token], name: &str) -> String {
    let Some(at) = (0..tokens.len().saturating_sub(1))
        .find(|&j| tokens[j].kind == T::Function && matches!(&tokens[j + 1].kind, T::Ident(n) if n == name))
    else {
        return String::new();
    };
    if kind_at(tokens, at + 2) != Some(&T::LParen) {
        return String::new();
    }
    signature::declared(tokens).into_iter().find(|s| s.name == name).map(|s| s.ret).unwrap_or_default()
}

/// every declaration in the file, in source order
pub fn declarations(tokens: &[Token]) -> Vec<Decl> {
    let mut out = Vec::new();
    // the structs of the file, read once: a literal's type needs its fields and type parameters
    let mdecls = crate::members::Decls::from_tokens(tokens);
    // brace depth, and the struct bodies we're inside (name, depth of their `{`)
    let mut depth = 0usize;
    let mut structs: Vec<(String, usize)> = Vec::new();

    for i in 0..tokens.len() {
        match &tokens[i].kind {
            T::LBrace => {
                depth += 1;
                if let Some(name) = struct_name_before_brace(tokens, i) {
                    structs.push((name, depth));
                }
                continue;
            }
            T::RBrace => {
                if structs.last().map(|(_, d)| *d) == Some(depth) {
                    structs.pop();
                }
                depth = depth.saturating_sub(1);
                continue;
            }
            _ => {}
        }
        let owner = structs.last().filter(|(_, d)| *d == depth).map(|(n, _)| n.clone());

        match &tokens[i].kind {
            T::Struct => {
                if let Some(T::Ident(name)) = kind_at(tokens, i + 1) {
                    // the struct's type parameters are kept as its type: `T,U` for `struct Box<T, U>`
                    let params = struct_type_params(tokens, i + 2).join(",");
                    out.push(decl(name, Kind::Struct, tokens, i + 1, params, None, None));
                }
            }
            T::Enum => {
                if let Some(T::Ident(name)) = kind_at(tokens, i + 1) {
                    // the enum's type parameters are kept as its type, like a struct's: `T,U` for `enum Opt<T, U>`
                    let params = struct_type_params(tokens, i + 2).join(",");
                    out.push(decl(name, Kind::Enum, tokens, i + 1, params, None, None));
                    // the variants: the names at the top level of the braces, skipping their field types
                    let mut j = i + 3;
                    let mut nested = 0usize;
                    while j < tokens.len() && !(nested == 0 && tokens[j].kind == T::RBrace) {
                        match &tokens[j].kind {
                            T::LParen => nested += 1,
                            T::RParen => nested = nested.saturating_sub(1),
                            T::Ident(v) if nested == 0 => {
                                out.push(decl(v, Kind::Variant, tokens, j, variant_payload(tokens, j), Some(name.clone()), None));
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                }
            }
            T::Function => {
                // `fn name(` or `fn name<T: ...>(`; a lambda is `fn(`
                let named_open = match kind_at(tokens, i + 1) {
                    Some(T::Ident(_)) => signature::params_open_after_name(tokens, i + 1),
                    _ => None,
                };
                let named = named_open.is_some();
                let lambda = kind_at(tokens, i + 1) == Some(&T::LParen);
                if named || lambda {
                    let name_index = if named { i + 1 } else { i };
                    let open = if named { named_open.unwrap_or(i + 2) } else { i + 1 };
                    let (params, close) = signature::read_params(tokens, open).unwrap_or_default();
                    let ret = signature::return_after(tokens, close);
                    if named {
                        let name = match &tokens[name_index].kind {
                            T::Ident(n) => n.clone(),
                            _ => unreachable!("checked above"),
                        };
                        let sig = Signature { name: name.clone(), params: params.clone(), ret: ret.clone() };
                        let kind = if owner.is_some() { Kind::Method } else { Kind::Function };
                        out.push(decl(&name, kind, tokens, name_index, sig.label(), owner.clone(), Some(sig)));
                    }
                    // the params, each with its own token position
                    let mut j = open + 1;
                    while j < close {
                        if let (Some(T::Ident(p)), Some(T::Colon)) = (kind_at(tokens, j), kind_at(tokens, j + 1)) {
                            let (ty, next) = read_type(tokens, j + 2);
                            out.push(decl(p, Kind::Param, tokens, j, ty, None, None));
                            j = next.max(j + 1);
                        } else {
                            j += 1;
                        }
                    }
                }
            }
            T::Let | T::Const => {
                if let Some(T::Ident(name)) = kind_at(tokens, i + 1) {
                    let ty = match kind_at(tokens, i + 2) {
                        Some(T::Colon) => read_type(tokens, i + 3).0,
                        Some(T::Eq) => inferred(tokens, i + 3, &mdecls),
                        _ => String::new(),
                    };
                    out.push(decl(name, Kind::Let, tokens, i + 1, ty, None, None));
                }
            }
            // a field of a struct: `x: int` directly inside the struct's braces
            T::Ident(name) if owner.is_some() && kind_at(tokens, i + 1) == Some(&T::Colon) => {
                let (ty, _) = read_type(tokens, i + 2);
                out.push(decl(name, Kind::Field, tokens, i, ty, owner.clone(), None));
            }
            _ => {}
        }
    }
    out.extend(pattern_bindings(tokens));
    out
}

/// the names a `when` arm binds to the fields of a variant: `Shape.Rect(w, _)` followed by the arm's `{`
/// (or `,` between two values). `w` is a local from there on. a call such as `Shape.Circle(x)` in a value
/// is not an arm: it is not followed by `{` or `,`
fn pattern_bindings(tokens: &[Token]) -> Vec<Decl> {
    let mut out = Vec::new();
    for i in 0..tokens.len() {
        let (T::Ident(_), Some(T::Dot), Some(T::Ident(_)), Some(T::LParen)) =
            (&tokens[i].kind, kind_at(tokens, i + 1), kind_at(tokens, i + 2), kind_at(tokens, i + 3))
        else {
            continue;
        };
        let mut j = i + 4;
        let mut names = Vec::new();
        while j < tokens.len() && tokens[j].kind != T::RParen {
            if let T::Ident(name) = &tokens[j].kind {
                if name != "_" {
                    names.push(j);
                }
            }
            j += 1;
        }
        let after = kind_at(tokens, j + 1);
        if j < tokens.len() && matches!(after, Some(T::LBrace) | Some(T::Comma)) {
            for k in names {
                if let T::Ident(name) = &tokens[k].kind {
                    out.push(decl(name, Kind::Let, tokens, k, String::new(), None, None));
                }
            }
        }
    }
    out
}

/// the identifier under the cursor (0-based line and character): its token index
pub fn word_at(tokens: &[Token], line: usize, character: usize) -> Option<usize> {
    let col = character + 1;
    tokens.iter().position(|t| match &t.kind {
        T::Ident(name) => t.line == line + 1 && t.col <= col && col <= t.col + name.chars().count(),
        _ => false,
    })
}

/// what a name at the cursor refers to
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// declared in this file
    Local(Decl),
    /// imported by name from another file (`use (name) from "file"`)
    Imported { name: String, file: String },
}

/// the struct a receiver names: `me` is the struct of the method we're in, a
/// variable or param is its declared type
/// the type parameter names of `<T: Numeric, U>` starting at `start`, if there is a `<`
/// the payload types of a variant declared as `Name(float, string)`, read from the tokens after its name:
/// `float, string`. empty for a variant without payload
fn variant_payload(tokens: &[Token], name: usize) -> String {
    if kind_at(tokens, name + 1) != Some(&T::LParen) {
        return String::new();
    }
    let mut types = Vec::new();
    let mut k = name + 2;
    while k < tokens.len() && tokens[k].kind != T::RParen {
        let (ty, next) = signature::read_type(tokens, k);
        if next <= k {
            break;
        }
        types.push(ty);
        k = next;
        if kind_at(tokens, k) == Some(&T::Comma) {
            k += 1;
        }
    }
    types.join(", ")
}

fn struct_type_params(tokens: &[Token], start: usize) -> Vec<String> {
    let mut out = Vec::new();
    if kind_at(tokens, start) != Some(&T::Lt) {
        return out;
    }
    let mut level = 0;
    let mut expect_name = true;
    let mut j = start;
    while let Some(k) = kind_at(tokens, j) {
        match k {
            T::Lt => level += 1,
            T::Gt => {
                level -= 1;
                if level == 0 {
                    break;
                }
            }
            T::Comma if level == 1 => expect_name = true,
            T::Ident(n) if level == 1 && expect_name => {
                out.push(n.clone());
                expect_name = false;
            }
            _ => {}
        }
        j += 1;
    }
    out
}

/// the index of the `}` that closes the `{` at `open`
fn matching_close_brace(tokens: &[Token], open: usize) -> Option<usize> {
    let mut level = 0;
    for j in open..tokens.len() {
        match kind_at(tokens, j)? {
            T::LBrace => level += 1,
            T::RBrace => {
                level -= 1;
                if level == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
    }
    None
}

/// the name of the struct whose body opens at `i`: `struct Name {` or `struct Name<T> {`
fn struct_name_before_brace(tokens: &[Token], i: usize) -> Option<String> {
    let j = i.checked_sub(1)?;
    match kind_at(tokens, j)? {
        T::Ident(n) if i.checked_sub(2).and_then(|k| kind_at(tokens, k)) == Some(&T::Struct) => Some(n.clone()),
        T::Gt => {
            let mut k = j;
            let mut level = 0;
            loop {
                match kind_at(tokens, k)? {
                    T::Gt => level += 1,
                    T::Lt => {
                        level -= 1;
                        if level == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                k = k.checked_sub(1)?;
            }
            match (kind_at(tokens, k.checked_sub(1)?)?, kind_at(tokens, k.checked_sub(2)?)?) {
                (T::Ident(n), T::Struct) => Some(n.clone()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// the type a receiver variable has, with its type arguments (`Box<float>`), if it is a struct
fn receiver_struct(tokens: &[Token], decls: &[Decl], receiver: &str, before: usize) -> Option<String> {
    if receiver == "me" {
        return decls
            .iter()
            .filter(|d| d.kind == Kind::Method && d.index <= before)
            .last()
            .and_then(|d| d.owner.clone());
    }
    let _ = tokens;
    let d = decls
        .iter()
        .filter(|d| d.name == receiver && d.index <= before && matches!(d.kind, Kind::Let | Kind::Param))
        .last()?;
    let base = d.ty.split('<').next().unwrap_or("");
    if decls.iter().any(|s| s.kind == Kind::Struct && s.name == base) {
        Some(d.ty.clone())
    } else {
        None
    }
}

/// a field or method of a receiver's struct, with the struct's type parameters replaced by the
/// receiver's arguments (`b.value` of a `Box<float>` is `float`)
fn member_of(decls: &[Decl], receiver_ty: &str, name: &str, kind: Kind) -> Option<Decl> {
    let base = receiver_ty.split('<').next().unwrap_or("");
    let found = decls.iter().find(|d| d.name == name && d.kind == kind && d.owner.as_deref() == Some(base))?;
    let (_, args) = match receiver_ty.find('<') {
        Some(_) => crate::members::type_args(receiver_ty)?,
        None => return Some(found.clone()),
    };
    let params: Vec<String> = decls
        .iter()
        .find(|d| d.kind == Kind::Struct && d.name == base)
        .map(|d| d.ty.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    if params.len() != args.len() {
        return Some(found.clone());
    }
    let map: Vec<(String, String)> = params.into_iter().zip(args).collect();
    let mut out = found.clone();
    out.ty = crate::members::subst_words(&found.ty, &map);
    if let Some(sig) = out.sig.as_mut() {
        for (_, ty) in sig.params.iter_mut() {
            *ty = crate::members::subst_words(ty, &map);
        }
        sig.ret = crate::members::subst_words(&sig.ret, &map);
    }
    Some(out)
}

/// what the identifier at `at` refers to. after a dot it's a field or method
/// of the receiver's struct. otherwise the nearest variable or param before
/// it, then a file-level function, struct or enum, then an import
pub fn target(tokens: &[Token], decls: &[Decl], at: usize) -> Option<Target> {
    let name = match kind_at(tokens, at)? {
        T::Ident(n) => n.clone(),
        _ => return None,
    };
    if at >= 2 && kind_at(tokens, at - 1) == Some(&T::Dot) {
        // `g.x` with `g` an alias of a file: `x` is declared in that file
        if let Some(T::Ident(alias)) = kind_at(tokens, at - 2) {
            if let Some(clause) = alias_clauses(tokens).into_iter().find(|c| {
                c.alias == *alias && c.names.as_ref().map_or(true, |ns| ns.contains(&name))
            }) {
                return Some(Target::Imported { name, file: clause.file });
            }
        }
        // `@string.greet(s)`: a user method of that namespace, declared as `string::methods.add(fn greet`.
        // it is a plain function without an owner here, the same declaration its `me` calls reach
        if let Some(T::Namespace(_)) = kind_at(tokens, at - 2) {
            return decls
                .iter()
                .find(|d| d.kind == Kind::Function && d.name == name && d.owner.is_none())
                .cloned()
                .map(Target::Local);
        }
        // `Shape.Circle`: a variant of the enum `Shape`, declared in this file
        if let Some(T::Ident(receiver)) = kind_at(tokens, at - 2) {
            if let Some(variant) = decls.iter().find(|d| d.kind == Kind::Variant && d.name == name && d.owner.as_deref() == Some(receiver.as_str())) {
                return Some(Target::Local(variant.clone()));
            }
        }
        if let Some(T::Ident(receiver)) = kind_at(tokens, at - 2) {
            let receiver_ty = receiver_struct(tokens, decls, receiver, at)?;
            // a field first, then a method: both take the receiver's type arguments
            let found = member_of(decls, &receiver_ty, &name, Kind::Field).or_else(|| member_of(decls, &receiver_ty, &name, Kind::Method)).or_else(|| {
                let base = receiver_ty.split('<').next().unwrap_or("");
                decls.iter().find(|d| d.name == name && d.owner.as_deref() == Some(base)).cloned()
            })?;
            return Some(Target::Local(found));
        }
        return None;
    }

    // a variant named where it is declared (inside its enum's braces)
    if let Some(own) = decls.iter().find(|d| d.kind == Kind::Variant && d.index == at) {
        return Some(Target::Local(own.clone()));
    }
    if let Some(local) = decls
        .iter()
        .filter(|d| d.name == name && d.index <= at && matches!(d.kind, Kind::Let | Kind::Param))
        .last()
    {
        return Some(Target::Local(local.clone()));
    }
    if let Some(global) = decls
        .iter()
        .find(|d| d.name == name && d.owner.is_none() && matches!(d.kind, Kind::Function | Kind::Struct | Kind::Enum))
    {
        return Some(Target::Local(global.clone()));
    }
    // a name declared later in the file (a `let` or param after the cursor)
    if let Some(later) = decls.iter().find(|d| d.name == name && matches!(d.kind, Kind::Let | Kind::Param)) {
        return Some(Target::Local(later.clone()));
    }
    import_of(tokens, &name).map(|file| Target::Imported { name, file })
}

/// the file a name is imported from, if the document imports it
pub fn import_of(tokens: &[Token], name: &str) -> Option<String> {
    use_clauses(tokens).into_iter().find(|(names, _)| names.iter().any(|n| n == name)).map(|(_, file)| file)
}

/// every `use` line of the file: the names it takes and the path they come from.
/// the forms, all the same: `use (a, b) from "x"`, `use a, b from "x"`, `from "x" use (a, b)`,
/// `from "x" use a, b`
pub fn use_clauses(tokens: &[Token]) -> Vec<(Vec<String>, String)> {
    let mut out = Vec::new();
    for i in 0..tokens.len() {
        // `use names from "path"`
        if tokens[i].kind == T::Use {
            if let Some((names, end)) = name_list(tokens, i + 1) {
                if let (Some(T::From), Some(T::Str(path))) = (kind_at(tokens, end), kind_at(tokens, end + 1)) {
                    if alias_at(tokens, end + 2).is_none() {
                        out.push((names, path.clone()));
                    }
                }
            }
        }
        // `from "path" use names`
        if tokens[i].kind == T::From {
            if let (Some(T::Str(path)), Some(T::Use)) = (kind_at(tokens, i + 1), kind_at(tokens, i + 2)) {
                if let Some((names, end)) = name_list(tokens, i + 3) {
                    if alias_at(tokens, end).is_none() {
                        out.push((names, path.clone()));
                    }
                }
            }
        }
    }
    out
}

/// a file brought in with `as alias`: `attach "x" as g` (`names` is None: every public name)
/// or `use (a, b) from "x" as g` (`names` is what the list takes)
#[derive(Debug, Clone, PartialEq)]
pub struct AliasClause {
    pub alias: String,
    pub file: String,
    pub names: Option<Vec<String>>,
}

/// `as <name>` starting at token `i`: the alias name, when the tokens there read so
pub fn alias_at(tokens: &[Token], i: usize) -> Option<String> {
    match (kind_at(tokens, i), kind_at(tokens, i + 1)) {
        (Some(T::Ident(a)), Some(T::Ident(name))) if a == "as" => Some(name.clone()),
        _ => None,
    }
}

/// every `as alias` clause of the file, in the same forms `use_clauses` reads
pub fn alias_clauses(tokens: &[Token]) -> Vec<AliasClause> {
    let mut out = Vec::new();
    for i in 0..tokens.len() {
        // `attach "x" as g`
        if tokens[i].kind == T::Attach {
            if let (Some(T::Str(file)), Some(alias)) = (kind_at(tokens, i + 1), alias_at(tokens, i + 2)) {
                out.push(AliasClause { alias, file: file.clone(), names: None });
            }
        }
        // `use names from "x" as g`
        if tokens[i].kind == T::Use {
            if let Some((names, end)) = name_list(tokens, i + 1) {
                if let (Some(T::From), Some(T::Str(file))) = (kind_at(tokens, end), kind_at(tokens, end + 1)) {
                    if let Some(alias) = alias_at(tokens, end + 2) {
                        out.push(AliasClause { alias, file: file.clone(), names: Some(names) });
                    }
                }
            }
        }
        // `from "x" use names as g`
        if tokens[i].kind == T::From {
            if let (Some(T::Str(file)), Some(T::Use)) = (kind_at(tokens, i + 1), kind_at(tokens, i + 2)) {
                if let Some((names, end)) = name_list(tokens, i + 3) {
                    if let Some(alias) = alias_at(tokens, end) {
                        out.push(AliasClause { alias, file: file.clone(), names: Some(names) });
                    }
                }
            }
        }
    }
    out
}

/// a name list at `start`: `(a, b)` or `a, b`. returns the names and the index of the
/// token right after the list
pub fn name_list(tokens: &[Token], start: usize) -> Option<(Vec<String>, usize)> {
    let parens = kind_at(tokens, start) == Some(&T::LParen);
    let mut j = if parens { start + 1 } else { start };
    let mut names = Vec::new();
    if parens && kind_at(tokens, j) == Some(&T::RParen) {
        return Some((names, j + 1));
    }
    loop {
        match kind_at(tokens, j) {
            Some(T::Ident(n)) => names.push(n.clone()),
            _ => return None,
        }
        j += 1;
        if kind_at(tokens, j) == Some(&T::Comma) {
            j += 1;
        } else {
            break;
        }
    }
    if parens {
        if kind_at(tokens, j) != Some(&T::RParen) {
            return None;
        }
        j += 1;
    }
    Some((names, j))
}

/// hover text for a declaration, in the same words the editor shows elsewhere
pub fn describe(d: &Decl) -> String {
    match d.kind {
        Kind::Function | Kind::Method => d.ty.clone(),
        Kind::Struct if d.ty.is_empty() => format!("struct {}", d.name),
        // `d.ty` keeps the type parameters as `T,U`: the hover shows `struct Box<T, U>`
        Kind::Struct => format!("struct {}<{}>", d.name, d.ty.replace(',', ", ")),
        Kind::Enum if d.ty.is_empty() => format!("enum {}", d.name),
        Kind::Enum => format!("enum {}<{}>", d.name, d.ty.replace(',', ", ")),
        // `d.ty` is the payload types of a variant (`float, float` for `Rect(float, float)`)
        Kind::Variant => {
            let payload = if d.ty.is_empty() { String::new() } else { format!("({})", d.ty) };
            match &d.owner {
                Some(owner) => format!("variant {}.{}{}", owner, d.name, payload),
                None => format!("variant {}{}", d.name, payload),
            }
        }
        Kind::Let if d.ty.is_empty() => format!("let {}", d.name),
        Kind::Let => format!("let {}: {}", d.name, d.ty),
        Kind::Param => format!("parameter {}: {}", d.name, d.ty),
        Kind::Field => match &d.owner {
            Some(owner) => format!("field {}.{}: {}", owner, d.name, d.ty),
            None => format!("field {}: {}", d.name, d.ty),
        },
    }
}

/// for a method call `recv.f(`: the method's signature and the active arg.
/// `at` is the number of tokens before the cursor, as in `signature::call_site`
pub fn method_signature(tokens: &[Token], decls: &[Decl], at: usize) -> Option<(Signature, usize)> {
    let (callee, active) = signature::call_site(tokens, at)?;
    if callee < 2 || kind_at(tokens, callee - 1) != Some(&T::Dot) {
        return None;
    }
    let receiver = match kind_at(tokens, callee - 2)? {
        T::Ident(r) => r.clone(),
        _ => return None,
    };
    let method = match kind_at(tokens, callee)? {
        T::Ident(m) => m.clone(),
        _ => return None,
    };
    let owner = receiver_struct(tokens, decls, &receiver, callee)?;
    let found = decls
        .iter()
        .find(|d| d.kind == Kind::Method && d.name == method && d.owner.as_deref() == Some(owner.as_str()))?;
    Some((found.sig.clone()?, active))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_struct_fields_and_methods_take_the_receivers_arguments() {
        let src = "struct Box<T: Numeric> {\n    value: T,\n    fn get() -> T { return me.value }\n}\nlet b: Box<float> = Box { value: 2.5 }\nlet a = Box { value: 3 }\nprint(b.value)\nprint(a.get())\n";
        let t = toks(src);
        let decls = declarations(&t);
        // the annotated receiver: `value` is float
        let at = t.iter().rposition(|x| matches!(&x.kind, T::Ident(n) if n == "value")).unwrap();
        match target(&t, &decls, at) {
            Some(Target::Local(d)) => assert_eq!(d.ty, "float"),
            other => panic!("expected the field, got {:?}", other.is_some()),
        }
        // the inferred receiver (`Box { value: 3 }`): `get` returns int
        let at = t.iter().rposition(|x| matches!(&x.kind, T::Ident(n) if n == "get")).unwrap();
        match target(&t, &decls, at) {
            Some(Target::Local(d)) => assert_eq!(d.ty, "get() -> int"),
            other => panic!("expected the method, got {:?}", other.is_some()),
        }
        // the declaration of `a` carries its argument
        let a = decls.iter().find(|d| d.name == "a").unwrap();
        assert_eq!(a.ty, "Box<int>");
    }

    fn toks(src: &str) -> Vec<Token> {
        spg_lexer::Lexer::new(src).tokenize().unwrap()
    }

    #[test]
    fn generic_function_is_a_declaration_with_its_params() {
        let t = toks("fn add<T: Numeric>(n: T) -> T { return n }");
        let decls = declarations(&t);
        let add = decls.iter().find(|d| d.name == "add").expect("add is declared");
        assert!(matches!(add.kind, Kind::Function));
        assert!(decls.iter().any(|d| d.name == "n"), "its param n is declared too");
    }

    #[test]
    fn a_let_takes_the_return_type_of_a_plain_call_but_not_of_a_generic_one() {
        let t = toks("fn add(a: int, b: int) -> int { return a + b }\nfn idt<T>(x: T) -> T { return x }\nlet r = add(1, 2)\nlet g = idt(1)\nlet u = nothere(1)\n");
        let ty = |name: &str| declarations(&t).into_iter().find(|d| d.name == name).map(|d| d.ty).unwrap_or_default();
        assert_eq!(ty("r"), "int");
        assert_eq!(ty("g"), "", "T depends on the call: no type");
        assert_eq!(ty("u"), "", "a name not declared here: no type");
    }

    #[test]
    fn struct_fields_and_methods_have_owners() {
        let t = toks("struct Point {\n  x: int,\n  y: int,\n  fn sum(k: int) -> int { return me.x + k }\n}");
        let d = declarations(&t);
        assert!(d.iter().any(|x| x.name == "x" && x.kind == Kind::Field && x.owner.as_deref() == Some("Point")));
        let m = d.iter().find(|x| x.name == "sum").unwrap();
        assert_eq!(m.kind, Kind::Method);
        assert_eq!(m.ty, "sum(k: int) -> int");
    }

    #[test]
    fn let_type_comes_from_annotation_or_value() {
        let t = toks("let a: int = 1\nlet f = fn(x: int) -> int { return x }\nlet s = \"hi\"");
        let d = declarations(&t);
        assert_eq!(d.iter().find(|x| x.name == "a").unwrap().ty, "int");
        assert_eq!(d.iter().find(|x| x.name == "f").unwrap().ty, "fn(int) -> int");
        assert_eq!(d.iter().find(|x| x.name == "s").unwrap().ty, "string");
    }

    #[test]
    fn nearest_local_wins_over_a_global_of_the_same_name() {
        let t = toks("let n = 1\nfn f(n: string) -> void { print(n) }");
        let d = declarations(&t);
        let at = t.iter().rposition(|x| x.kind == T::Ident("n".into())).unwrap();
        match target(&t, &d, at) {
            Some(Target::Local(found)) => assert_eq!(found.kind, Kind::Param),
            other => panic!("expected the parameter, got {:?}", other),
        }
    }

    #[test]
    fn imported_name_is_found_in_its_file() {
        let t = toks("use (dobro) from \"util.spg\"\nprint(dobro(2))");
        let d = declarations(&t);
        let at = t.iter().rposition(|x| x.kind == T::Ident("dobro".into())).unwrap();
        assert_eq!(target(&t, &d, at), Some(Target::Imported { name: "dobro".into(), file: "util.spg".into() }));
    }

    #[test]
    fn alias_member_is_the_name_in_its_file() {
        // `g.dobro` with `g` an alias of "util.spg": defined in that file
        let t = toks("attach \"util.spg\" as g\nprint(g.dobro(2))");
        let d = declarations(&t);
        let at = t.iter().rposition(|x| x.kind == T::Ident("dobro".into())).unwrap();
        assert_eq!(target(&t, &d, at), Some(Target::Imported { name: "dobro".into(), file: "util.spg".into() }));
    }

    #[test]
    fn alias_of_a_list_only_takes_the_listed_names() {
        // `use (dobro) ... as m`: `m.triplo` is not one of them, so there is no target
        let t = toks("use (dobro) from \"util.spg\" as m\nprint(m.triplo(2))");
        let d = declarations(&t);
        let at = t.iter().rposition(|x| x.kind == T::Ident("triplo".into())).unwrap();
        assert_eq!(target(&t, &d, at), None);
    }

    #[test]
    fn aliased_use_does_not_bring_its_names_into_scope() {
        // `dobro` is only `m.dobro` here: plain `dobro` has no import to go to
        let t = toks("use (dobro) from \"util.spg\" as m\nprint(dobro(2))");
        assert!(import_of(&t, "dobro").is_none());
        let clauses = alias_clauses(&t);
        assert_eq!(clauses, vec![AliasClause { alias: "m".into(), file: "util.spg".into(), names: Some(vec!["dobro".into()]) }]);
    }

    #[test]
    fn method_call_resolves_through_the_receiver_type() {
        let src = "struct Point {\n  x: int,\n  fn sum(k: int) -> int { return me.x + k }\n}\nlet p = Point { x: 1 }\nprint(p.sum(3))";
        let t = toks(src);
        let d = declarations(&t);
        let call_at = t.iter().position(|x| x.kind == T::Int(3)).unwrap();
        let (sig, active) = method_signature(&t, &d, call_at).unwrap();
        assert_eq!(sig.label(), "sum(k: int) -> int");
        assert_eq!(active, 0);
    }
}

#[cfg(test)]
mod use_forms_tests {
    use super::*;

    #[test]
    fn both_use_forms_are_read_the_same() {
        let src = "from \"./a.spg\" use (x, z)\nuse (y) from \"./b.spg\"\n";
        let tokens = spg_lexer::Lexer::new(src).tokenize().unwrap();
        assert_eq!(import_of(&tokens, "x"), Some("./a.spg".to_string()));
        assert_eq!(import_of(&tokens, "z"), Some("./a.spg".to_string()));
        assert_eq!(import_of(&tokens, "y"), Some("./b.spg".to_string()));
        assert_eq!(import_of(&tokens, "nope"), None);
        assert_eq!(use_clauses(&tokens).len(), 2);
    }
}

#[cfg(test)]
mod struct_hover_tests {
    use super::*;
    use spg_lexer::Lexer;

    #[test]
    fn struct_hover_shows_its_type_parameters() {
        let tokens = Lexer::new("struct Box<T, U> {\n    value: T\n}\n").tokenize().unwrap();
        let decls = declarations(&tokens);
        let boxed = decls.iter().find(|d| d.name == "Box").unwrap();
        assert_eq!(describe(boxed), "struct Box<T, U>");
        let plain = Lexer::new("struct Point {\n    x: int\n}\n").tokenize().unwrap();
        let point = declarations(&plain).into_iter().find(|d| d.name == "Point").unwrap();
        assert_eq!(describe(&point), "struct Point", "no parameters, no brackets");
    }
}

#[cfg(test)]
mod variant_navigation_tests {
    use super::*;
    use spg_lexer::{Lexer, TokenKind as T};

    #[test]
    fn a_when_arm_binds_its_names_and_a_call_in_a_value_binds_nothing() {
        let text = "enum Shape {\n    Circle(float),\n    Rect(float, float)\n}\nfn area(s: Shape) -> float {\n    when (s) {\n        Shape.Rect(w, _) {\n            return w\n        }\n        Shape.Circle(r) {\n            return r\n        }\n    }\n}\nlet c = Shape.Circle(x)\n";
        let tokens = Lexer::new(text).tokenize().unwrap();
        let decls = declarations(&tokens);
        let bound: Vec<&str> = decls.iter().filter(|d| d.kind == Kind::Let).map(|d| d.name.as_str()).collect();
        assert!(bound.contains(&"w") && bound.contains(&"r"), "arm names: {:?}", bound);
        assert!(!bound.contains(&"x"), "a call in a value binds nothing: {:?}", bound);
    }

    #[test]
    fn a_variant_is_found_through_its_enum_name_and_declared_at_its_variant() {
        let text = "enum Shape {\n    Dot,\n    Circle(float),\n    Rect(float, float)\n}\nlet s = Shape.Rect(1.0, 2.0)\n";
        let tokens = Lexer::new(text).tokenize().unwrap();
        let decls = declarations(&tokens);
        // the `Rect` after `Shape.` (line 6), not the one in the declaration
        let at = tokens.iter().position(|t| t.kind == T::Ident("Rect".to_string()) && t.line == 6).unwrap();
        match target(&tokens, &decls, at) {
            Some(Target::Local(d)) => {
                assert_eq!(d.kind, Kind::Variant);
                assert_eq!(d.owner.as_deref(), Some("Shape"));
                assert_eq!(d.line, 4, "the variant is declared on line 4");
            }
            other => panic!("expected the variant declaration, got {:?}", other.is_some()),
        }
        // the field types are not variants: `float` is not declared as one
        assert!(!decls.iter().any(|d| d.kind == Kind::Variant && d.name == "float"));
    }
}
