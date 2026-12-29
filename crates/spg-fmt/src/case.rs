//! `spg fmt --case`: the names a file declares follow the Spaghetti convention. variables,
//! parameters, fields, methods and functions are camelCase, constants UPPER_SNAKE_CASE, types
//! (struct, enum, `type`) and enum variants PascalCase, namespaces lowercase with no separators.
//!
//! only names the file declares are renamed, and every use of them in the file follows: after a
//! `.`, inside a `${...}` of a string, in a struct literal key. a `public` name keeps its name,
//! because other files import it (the note says what it would be). names after `::`, `@` and `#`,
//! and names the file takes from a library, are never touched.
//!
//! the result is checked: the program must parse to the same tree once the new names are swapped
//! back for the old ones, and two different names may not end up the same (or on a reserved word).

use super::{format_pieces, format_source, program_shape, remember_generic_structs, scan, Atom, Class, FmtError, Piece, KEYWORDS};
use std::collections::{BTreeMap, HashMap, HashSet};

/// words that can not be a name the rename gives: they read as operators or as values
const RESERVED: &[&str] = &["me", "none", "or", "and", "not", "then", "as"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Style {
    Camel,
    Upper,
    Pascal,
    Namespace,
}

/// the words of a name: split at `_`, and at a capital that starts a word (`getValue`, `HTTPServer`)
fn words(core: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in core.split('_') {
        let chars: Vec<char> = part.chars().collect();
        let mut cur = String::new();
        for (i, &c) in chars.iter().enumerate() {
            let boundary = c.is_uppercase()
                && !cur.is_empty()
                && (chars[i - 1].is_lowercase()
                    || chars[i - 1].is_ascii_digit()
                    || (chars[i - 1].is_uppercase() && chars.get(i + 1).is_some_and(|n| n.is_lowercase())));
            if boundary {
                out.push(std::mem::take(&mut cur));
            }
            cur.push(c);
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out.into_iter().map(|w| w.to_lowercase()).filter(|w| !w.is_empty()).collect()
}

fn capitalize(w: &str) -> String {
    let mut chars = w.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// `name` spelled in `style`. leading underscores stay; a name with no words is returned as it is
fn respell(style: Style, name: &str) -> String {
    let core = name.trim_start_matches('_');
    let lead = &name[..name.len() - core.len()];
    let ws = words(core);
    if ws.is_empty() {
        return name.to_string();
    }
    let body = match style {
        Style::Camel => {
            let mut s = ws[0].clone();
            for w in &ws[1..] {
                s.push_str(&capitalize(w));
            }
            s
        }
        Style::Pascal => ws.iter().map(|w| capitalize(w)).collect(),
        Style::Upper => ws.iter().map(|w| w.to_uppercase()).collect::<Vec<_>>().join("_"),
        Style::Namespace => ws.concat(),
    };
    format!("{}{}", lead, body)
}

#[derive(Default)]
struct Found {
    /// the names the file declares that may be renamed, with the style their kind follows
    decls: Vec<(String, Style)>,
    /// the names that keep their spelling: `public` ones, and everything inside a public body
    public: Vec<(String, Style)>,
    /// the names the language prints or reads back: struct and enum names, their variants and fields.
    /// `print`, `type()` and serialization show them, so renaming one changes the output
    shown: Vec<String>,
}

fn declare(found: &mut Found, name: &str, style: Style, public: bool) {
    let entry = (name.to_string(), style);
    if public {
        found.public.push(entry);
    } else {
        found.decls.push(entry);
    }
}

/// what a bracket opened, for the names inside it: a parameter list, the body of a struct or a
/// namespace (a `true` body is public, its members are read from outside), or anything else
#[derive(Clone, Copy, PartialEq, Debug)]
enum Opens {
    Params,
    Body(bool),
    Other,
}

/// the names the file declares, in the order they appear
fn collect(atoms: &[&Atom]) -> Found {
    let mut found = Found::default();
    let mut opens: Vec<Opens> = Vec::new();
    let at = |i: usize| atoms.get(i).map(|a| a.text.as_str()).unwrap_or("");
    let ident = |i: usize| atoms.get(i).is_some_and(|a| a.class == Class::Ident);

    for i in 0..atoms.len() {
        let inherited = matches!(opens.last(), Some(Opens::Body(true)));
        let public = (i >= 1 && at(i - 1) == "public") || inherited;
        match at(i) {
            "const" if ident(i + 1) => declare(&mut found, at(i + 1), Style::Upper, public),
            "let" if ident(i + 1) => declare(&mut found, at(i + 1), Style::Camel, public),
            "let" if matches!(at(i + 1), "(" | "{") => {
                // a destructuring `let (a, b)` or `let { x, y }`: the names it declares
                let mut depth = 0i32;
                for j in i + 1..atoms.len() {
                    match at(j) {
                        "(" | "{" | "[" => depth += 1,
                        ")" | "}" | "]" => depth -= 1,
                        _ => {}
                    }
                    if depth <= 0 {
                        break;
                    }
                    if ident(j) && matches!(at(j - 1), "(" | "," | "{") {
                        declare(&mut found, at(j), Style::Camel, false);
                    }
                }
            }
            "fn" if ident(i + 1) => {
                if at(i + 2) == "." && ident(i + 3) {
                    // a method `fn Point.len()`: the type is declared elsewhere, the method is a member
                    declare(&mut found, at(i + 3), Style::Camel, public);
                } else {
                    declare(&mut found, at(i + 1), Style::Camel, public);
                }
            }
            "struct" if ident(i + 1) => {
                declare(&mut found, at(i + 1), Style::Pascal, public);
                found.shown.push(at(i + 1).to_string());
            }
            "enum" if ident(i + 1) => {
                declare(&mut found, at(i + 1), Style::Pascal, public);
                found.shown.push(at(i + 1).to_string());
                // the variants: names right after `{` or `,` at the top of the body
                if at(i + 2) == "{" {
                    let mut depth = 0i32;
                    for j in i + 2..atoms.len() {
                        match at(j) {
                            "{" => depth += 1,
                            "}" => depth -= 1,
                            _ => {}
                        }
                        if depth <= 0 {
                            break;
                        }
                        if depth == 1 && ident(j) && matches!(at(j - 1), "{" | ",") {
                            declare(&mut found, at(j), Style::Pascal, public);
                            found.shown.push(at(j).to_string());
                        }
                    }
                }
            }
            "namespace" if ident(i + 1) => declare(&mut found, at(i + 1), Style::Namespace, public),
            "type" if ident(i + 1) && at(i + 2) == "=" => declare(&mut found, at(i + 1), Style::Pascal, public),
            "for" if at(i + 1) == "(" => {
                for j in i + 2..atoms.len() {
                    if matches!(at(j), "in" | ")") {
                        break;
                    }
                    if ident(j) && matches!(at(j - 1), "(" | ",") {
                        declare(&mut found, at(j), Style::Camel, false);
                    }
                }
            }
            "catch" if at(i + 1) == "(" && ident(i + 2) => declare(&mut found, at(i + 2), Style::Camel, false),
            _ => {}
        }

        // a name followed by `:` is a parameter or a field: only inside a parameter list or a body
        if ident(i) && at(i + 1) == ":" && matches!(opens.last(), Some(Opens::Params) | Some(Opens::Body(_))) {
            declare(&mut found, at(i), Style::Camel, public);
            if matches!(opens.last(), Some(Opens::Body(_))) {
                found.shown.push(at(i).to_string());
            }
        }

        if atoms[i].class != Class::Punct {
            continue;
        }
        match at(i) {
            "(" => {
                // `fn name(`, `fn(`, `fn Type.name(`
                let after_fn = i >= 1
                    && (at(i - 1) == "fn"
                        || (ident(i - 1) && i >= 2 && at(i - 2) == "fn")
                        || (ident(i - 1) && i >= 4 && at(i - 2) == "." && ident(i - 3) && at(i - 4) == "fn"));
                opens.push(if after_fn { Opens::Params } else { Opens::Other });
            }
            "{" => {
                // `struct Name {`, `namespace name {`; anything else is a block or a literal
                let body = i >= 2 && ident(i - 1) && matches!(at(i - 2), "struct" | "namespace");
                let owner_public = i >= 3 && at(i - 3) == "public";
                opens.push(if body { Opens::Body(owner_public || inherited) } else { Opens::Other });
            }
            "[" => opens.push(Opens::Other),
            ")" | "]" | "}" => {
                opens.pop();
            }
            _ => {}
        }
    }
    found
}

/// the old name -> the new name, for every declared name that changes. refuses a name that would get
/// two spellings, and a set of names that would end up the same (or on a reserved word)
fn build_map(found: &Found, atoms: &[&Atom]) -> Result<BTreeMap<String, String>, FmtError> {
    let public: HashSet<&str> = found.public.iter().map(|(n, _)| n.as_str()).collect();
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for (name, style) in &found.decls {
        if public.contains(name.as_str()) {
            continue;
        }
        let new = respell(*style, name);
        match map.get(name) {
            Some(prev) if *prev != new => {
                return Err(FmtError::CaseConflict(format!("`{}` would become both `{}` and `{}`", name, prev, new)));
            }
            Some(_) => {}
            None => {
                map.insert(name.clone(), new);
            }
        }
    }
    // after the rename, every name the file uses must still be a different name
    let mut finals: HashMap<String, String> = HashMap::new();
    for a in atoms.iter().filter(|a| a.class == Class::Ident) {
        let spelled = a.text.as_str();
        let fin = map.get(spelled).map(|s| s.as_str()).unwrap_or(spelled);
        // a name that keeps its spelling was already in the file, so only a new spelling is checked here
        if fin != spelled && (KEYWORDS.contains(&fin) || RESERVED.contains(&fin)) {
            return Err(FmtError::CaseConflict(format!("`{}` would become the reserved word `{}`", spelled, fin)));
        }
        match finals.get(fin) {
            Some(other) if other != spelled => {
                return Err(FmtError::CaseConflict(format!("`{}` and `{}` would both become `{}`", other, spelled, fin)));
            }
            Some(_) => {}
            None => {
                finals.insert(fin.to_string(), spelled.to_string());
            }
        }
    }
    Ok(map)
}

/// the identifiers inside the `${...}` of a double-quoted string, renamed
fn rename_words(body: &str, map: &BTreeMap<String, String>) -> String {
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            // a name after `.` is a member, renamed like every other use of it
            match map.get(&word) {
                Some(new) => out.push_str(new),
                None => out.push_str(&word),
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

fn rename_interpolation(text: &str, map: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at + 2]);
        rest = &rest[at + 2..];
        let mut depth = 0i32;
        let mut end = rest.len();
        for (i, c) in rest.char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    if depth == 0 {
                        end = i;
                        break;
                    }
                    depth -= 1;
                }
                _ => {}
            }
        }
        out.push_str(&rename_words(&rest[..end], map));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// renames the atoms in place: identifiers (not after `::`) and the names inside string interpolations
fn rename_pieces(pieces: &mut [Piece], map: &BTreeMap<String, String>) {
    let mut last = String::new();
    for piece in pieces.iter_mut() {
        if let Piece::Atom(a) = piece {
            match a.class {
                Class::Ident if last != "::" => {
                    if let Some(new) = map.get(&a.text) {
                        a.text = new.clone();
                    }
                }
                Class::Str if a.text.starts_with('"') => a.text = rename_interpolation(&a.text, map),
                _ => {}
            }
            last = a.text.clone();
        }
    }
}

/// the old tree's shape with the names swapped for the new ones. the shape writes each name as a
/// quoted string, and a namespace member as `"ns.member"`, so every quoted string is taken one
/// dot-separated segment at a time
fn mapped_shape(shape: &str, map: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = shape;
    while let Some(start) = rest.find('"') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('"') {
            Some(end) => {
                let segments: Vec<String> = after[..end]
                    .split('.')
                    .map(|seg| map.get(seg).cloned().unwrap_or_else(|| seg.to_string()))
                    .collect();
                out.push('"');
                out.push_str(&segments.join("."));
                out.push('"');
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

/// `src` with the declared names renamed to the convention, in the canonical layout. returns the
/// text and the notes (public names that keep their spelling). checked: same program, new names
pub fn rename_case(src: &str) -> Result<(String, Vec<String>), FmtError> {
    remember_generic_structs(src);
    let src = &crate::spelled_as_symbols(src);
    let before = program_shape(src).ok_or(FmtError::NotParsed)?;
    let mut pieces = scan(src);
    let (map, notes) = {
        let atoms: Vec<&Atom> = pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Atom(a) => Some(a),
                _ => None,
            })
            .collect();
        let found = collect(&atoms);
        let map = build_map(&found, &atoms)?;
        let mut notes: Vec<String> = Vec::new();
        for name in &found.shown {
            if let Some(new) = map.get(name).filter(|n| *n != name) {
                let note = format!("`{}` is printed by the language, so its output changes to `{}`", name, new);
                if !notes.contains(&note) {
                    notes.push(note);
                }
            }
        }
        for (name, style) in &found.public {
            let new = respell(*style, name);
            let note = format!("public `{}` keeps its name (the convention says `{}`): rename it in the files that import it", name, new);
            if new != *name && !notes.contains(&note) {
                notes.push(note);
            }
        }
        (map, notes)
    };
    rename_pieces(&mut pieces, &map);
    let out = format_pieces(pieces, src);
    let after = program_shape(&out).ok_or(FmtError::CaseChanged)?;
    if mapped_shape(&before, &map) != after {
        return Err(FmtError::CaseChanged);
    }
    if format_source(&out) != out {
        return Err(FmtError::NotStable);
    }
    Ok((out, notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(src: &str) -> String {
        rename_case(src).expect("a file with no clash renames").0
    }

    #[test]
    fn each_kind_follows_its_style() {
        assert_eq!(respell(Style::Camel, "Counter_total"), "counterTotal");
        assert_eq!(respell(Style::Camel, "GetValue"), "getValue");
        assert_eq!(respell(Style::Camel, "camelCase"), "camelCase");
        assert_eq!(respell(Style::Upper, "max_size"), "MAX_SIZE");
        assert_eq!(respell(Style::Pascal, "point_data"), "PointData");
        assert_eq!(respell(Style::Pascal, "HTTPServer"), "HttpServer");
        assert_eq!(respell(Style::Namespace, "Math_Utils"), "mathutils");
        assert_eq!(respell(Style::Camel, "_tmp_value"), "_tmpValue");
    }

    #[test]
    fn declared_names_are_renamed_and_their_uses_follow() {
        let src = "const max_size = 10\nlet Counter_total = 0\nnamespace Math_Utils {\nlet calls = 0\nfn Add_Two(a: int, b: int) -> int { return a + b }\n}\nlet r = Math_Utils.Add_Two(1, 2)\nprint(r)\n";
        let out = case(src);
        assert!(out.contains("const MAX_SIZE = 10"), "{}", out);
        assert!(out.contains("let counterTotal = 0"), "{}", out);
        assert!(out.contains("namespace mathutils {"), "{}", out);
        assert!(out.contains("fn addTwo(a: int, b: int) -> int"), "{}", out);
        assert!(out.contains("mathutils.addTwo(1, 2)"), "{}", out);
    }

    #[test]
    fn types_and_variants_are_pascal_and_fields_are_camel() {
        let out = case("struct point_data { x_pos: int }\nenum color_kind { red_one, green_two }\nlet p = point_data { x_pos: 1 }\nprint(p.x_pos)\n");
        assert!(out.contains("struct PointData {"), "{}", out);
        assert!(out.contains("xPos: int"), "{}", out);
        assert!(out.contains("enum ColorKind {"), "{}", out);
        assert!(out.contains("RedOne"), "{}", out);
        assert!(out.contains("p.xPos"), "{}", out);
    }

    #[test]
    fn a_public_name_keeps_its_spelling_and_is_noted() {
        let (out, notes) = rename_case("public let my_value = 1\nlet other_value = 2\nprint(other_value)\n").unwrap();
        assert!(out.contains("public let my_value = 1"), "{}", out);
        assert!(out.contains("let otherValue = 2"), "{}", out);
        assert_eq!(notes.len(), 1, "{:?}", notes);
        assert!(notes[0].contains("my_value") && notes[0].contains("myValue"), "{:?}", notes);
    }

    #[test]
    fn a_name_inside_an_interpolation_follows_the_rename() {
        let out = case("let total_sum = 1\nprint(\"sum ${total_sum}\")\n");
        assert!(out.contains("let totalSum = 1"), "{}", out);
        assert!(out.contains("\"sum ${totalSum}\""), "{}", out);
    }

    #[test]
    fn a_printed_name_is_renamed_and_noted() {
        let (out, notes) = rename_case("enum color_kind { red_one }\nprint(color_kind.red_one)\n").unwrap();
        assert!(out.contains("enum ColorKind {") && out.contains("RedOne"), "{}", out);
        assert!(notes.iter().any(|n| n.contains("red_one") && n.contains("RedOne")), "{:?}", notes);
    }

    #[test]
    fn a_library_name_and_a_member_of_one_are_not_touched() {
        let out = case("let win_size = 1\nprint(@math.max(win_size, 2))\nprint(int::max)\n");
        assert!(out.contains("let winSize = 1"), "{}", out);
        assert!(out.contains("int::max"), "{}", out);
        assert!(out.contains("@math.max"), "{}", out);
    }

    #[test]
    fn two_names_that_would_become_one_are_refused() {
        assert!(matches!(rename_case("let my_list = 1\nlet myList = 2\n"), Err(FmtError::CaseConflict(_))));
    }

    #[test]
    fn a_name_that_would_shadow_a_used_name_is_refused() {
        assert!(matches!(rename_case("let print_x = 1\nlet printX = 2\n"), Err(FmtError::CaseConflict(_))));
    }

    #[test]
    fn a_file_that_does_not_parse_is_refused() {
        assert!(matches!(rename_case("let x = (\n"), Err(FmtError::NotParsed)));
    }

    #[test]
    fn renaming_twice_changes_nothing() {
        let once = case("const max_size = 10\nfn Get_Value() -> int { return max_size }\nprint(Get_Value())\n");
        assert_eq!(case(&once), once);
    }
}

