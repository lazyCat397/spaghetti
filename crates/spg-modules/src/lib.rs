//! spg-modules: turns an entry `.spg` file and everything it imports
//! into ONE merged `spg_parser::Program`. one big file, eventually.
//!
//! runs between the parser and the typechecker. that's the whole point
//! of the design. after this crate, typecheck/compiler/VM see a single
//! flat program and never need to know several files existed. blissful ignorance.
//!
//! how it stays collision-free: every top-level symbol of every module
//! except the entry file gets a mangled name (`<module path>::<name>`),
//! and every use of it (in its own module or in an importer) gets
//! rewritten to match (see `rename`). the entry file keeps its names
//! as-is, so single-file programs behave exactly as before, and error
//! messages about the user's own code stay readable. for the user, not us.
//!
//! fixed language decisions this implements (no arguing):
//! - only named imports: `use (a, b) from "./x.spg"`
//! - an import cycle is always a fatal error, never "resolved"
//! - the path must carry an explicit `.spg` extension
//! - a module is loaded ONCE even if several files import it (diamond)

pub mod annotate;
pub mod error;
pub mod native;
pub mod rename;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use spg_lexer::Lexer;
use spg_parser::ast::{Program, Stmt, TypeExpr};
use spg_parser::Parser;

pub use error::{CollisionKind, ModuleError};
use rename::{NameMap, Renamer};

/// what a module exposes to importers
struct ModuleInfo {
    /// the `public type` aliases this module exports, with the struct and enum names already mangled
    /// the way the importer's program needs them (see `map_type_names`)
    aliases: HashMap<String, TypeExpr>,
    /// every top-level symbol DECLARED in the module (exported or not.
    /// a non-exported one is still looked up, to say "not exported"
    /// instead of "no such name"). precise sadness.
    symbols: HashMap<String, Symbol>,
    /// names re-exported with `public (x) from "./y.spg"`. kept apart
    /// from `symbols` on purpose: a re-export is importable FROM this
    /// module, but it's not a name INSIDE it, so it must never leak into
    /// this module's own scope. the mangled name is the ORIGINAL
    /// module's, so `a.dois` and `b.dois` (re-exported) are one symbol.
    reexports: HashMap<String, Symbol>,
    /// names this module IMPORTED (not declared, not re-exported). only
    /// used to tell someone who asks for one of them that importing
    /// doesn't re-export it. a much better hint than "no such name"
    imported: HashMap<String, (spg_parser::ast::Pos, String)>,
}

#[derive(Clone)]
struct Symbol {
    mangled: String,
    exported: bool,
    /// where this symbol was declared. the `note:` line of a collision
    pos: spg_parser::ast::Pos,
}

/// the declarations a native library needs in the program (the structs its calls return),
/// straight from the library's own descriptor in `spg-libs`
fn native_prelude(natives: &[String]) -> Vec<Stmt> {
    let mut stmts = Vec::new();
    for name in natives {
        let Some(module) = spg_libs::module(name) else { continue };
        for source in module.structs {
            let tokens = Lexer::new(source).tokenize().expect("a library prelude lexes");
            let parsed = Parser::new(tokens).parse_program().expect("a library prelude parses");
            stmts.extend(parsed.stmts);
        }
    }
    stmts
}

struct Resolver {
    /// native libraries installed anywhere in the program
    natives: Vec<String>,
    /// canonical path -> already-resolved module
    loaded: HashMap<PathBuf, ModuleInfo>,
    /// modules currently being resolved, outermost first. finding a
    /// path already in here means the import graph has a cycle
    in_progress: Vec<PathBuf>,
    /// merged output, in dependency order (a module's statements land
    /// before anything that imports it)
    merged: Vec<Stmt>,
    /// the entry file's canonical path (its symbols never get mangled)
    entry: PathBuf,
    /// source text that beats the disk, keyed by canonical
    /// path. how an editor's unsaved buffers get analysed
    overlay: HashMap<PathBuf, String>,
    /// every file read for this program, in load order, with its text. what
    /// `spg build` embeds in the executable
    sources: Vec<(PathBuf, String)>,
}

/// resolves `entry` and everything it transitively imports.
/// where a built program finds its standard modules: a folder that exists only in its
/// embedded sources (see `set_bundled_std`)
static BUNDLED_STD: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// the folder a built program takes its standard modules from. set once, before resolving
pub fn set_bundled_std(dir: PathBuf) {
    let _ = BUNDLED_STD.set(dir);
}

/// folder with the standard library. order: the `SPG_STD` environment
/// variable, then `stdlib/` next to the `spg` executable, then the same
/// folder two levels up (running from the workspace's target/release).
pub fn std_dir() -> Option<PathBuf> {
    // a built program has its standard modules inside it, under the folder it was built with
    if let Some(dir) = BUNDLED_STD.get() {
        return Some(dir.clone());
    }
    if let Some(dir) = std::env::var_os("SPG_STD") {
        return Some(PathBuf::from(dir));
    }
    let exe = std::env::current_exe().ok()?;
    let bin = exe.parent()?;
    [bin.join("stdlib"), bin.join("../../stdlib"), bin.join("../stdlib")]
        .into_iter()
        .find(|p| p.is_dir())
        .and_then(|p| p.canonicalize().ok())
}

/// path of a standard module (`#name` -> `<std dir>/name.spg`),
/// or a message saying where it was looked for. the search party report.
pub fn standard_module(name: &str) -> Result<PathBuf, String> {
    let dir = std_dir().ok_or_else(|| {
        "standard library folder not found (set SPG_STD, or put a 'stdlib' folder next to spg)".to_string()
    })?;
    // the name is written without the extension (`#terminal`). `"terminal.spg"` works too
    let stem = name.strip_suffix(".spg").unwrap_or(name);
    let file = dir.join(format!("{stem}.spg"));
    // a built program's files are in its overlay, not on the disk
    if BUNDLED_STD.get().is_some() || file.is_file() {
        Ok(file)
    } else {
        Err(format!("no standard module named '{name}' (looked for {})", file.display()))
    }
}

pub fn resolve(entry: &Path) -> Result<Program, ModuleError> {
    resolve_with(entry, &HashMap::new())
}

/// same as `resolve`, but any file in `overlay` (keyed by its
/// canonical path, see `canon`) gets read from there instead of the disk.
pub fn resolve_with(entry: &Path, overlay: &HashMap<PathBuf, String>) -> Result<Program, ModuleError> {
    resolve_collect(entry, overlay).map(|(program, _)| program)
}

/// same as `resolve_with`, and also returns every source file the program
/// was built from (path and text, entry first). an overlay file doesn't need
/// to exist on disk. the path is taken as-is, which is how a bundled program
/// (`spg build`) runs from its embedded sources alone. self-contained, like a hermit.
pub fn resolve_collect(
    entry: &Path,
    overlay: &HashMap<PathBuf, String>,
) -> Result<(Program, Vec<(PathBuf, String)>), ModuleError> {
    let canonical = canonicalize_in(entry, overlay)?;
    let mut r = Resolver {
        loaded: HashMap::new(),
        in_progress: Vec::new(),
        merged: Vec::new(),
        natives: Vec::new(),
        entry: canonical.clone(),
        overlay: overlay.clone(),
        sources: Vec::new(),
    };
    r.load_module(&canonical)?;
    let prelude = native_prelude(&r.natives);
    // the library's own types (`Window`, `Shape`, `Key`) share the program's namespace of types:
    // a struct or enum of the program with one of their names would replace it. refused, not guessed.
    // (the modules a program imports have mangled names, so they never get here)
    for stmt in &r.merged {
        let (name, pos) = match stmt {
            Stmt::StructDecl { name, pos, .. } | Stmt::EnumDecl { name, pos, .. } => (name, pos),
            _ => continue,
        };
        let taken = prelude.iter().find_map(|p| match p {
            Stmt::StructDecl { name: n, .. } | Stmt::EnumDecl { name: n, .. } if n == name => Some(()),
            _ => None,
        });
        if taken.is_some() {
            let library = r.natives.iter().find(|lib| {
                spg_libs::module(lib).is_some_and(|m| m.structs.iter().any(|src| src.contains(&format!("struct {} ", name)) || src.contains(&format!("enum {} ", name))))
            });
            return Err(ModuleError::NativeNameTaken {
                file: canonical.clone(),
                name: name.clone(),
                library: library.cloned().unwrap_or_default(),
                pos: pos.clone(),
            });
        }
    }
    let mut stmts = prelude;
    stmts.extend(r.merged);
    Ok((Program { stmts, natives: r.natives, entry: Some(canonical.to_string_lossy().into_owned()) }, r.sources))
}

/// `canonicalize`, except that a path in the overlay gets taken lexically
/// (no disk access needed)
fn canonicalize_in(path: &Path, overlay: &HashMap<PathBuf, String>) -> Result<PathBuf, ModuleError> {
    let lexical = lexical_normalize(path);
    if overlay.contains_key(&lexical) {
        return Ok(lexical);
    }
    canonicalize(path)
}

/// removes `.` and resolves `..` without touching the disk
fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(c.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `std::fs::canonicalize`, minus the `\\?\` verbatim prefix Windows adds
/// (`\\?\C:\dir\a.spg` -> `C:\dir\a.spg`). without this every path in a
/// diagnostic would carry the prefix and never match the current dir. windows, sigh.
pub fn canon(path: &Path) -> std::io::Result<PathBuf> {
    let p = std::fs::canonicalize(path)?;
    Ok(strip_verbatim(p))
}

fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix("\\\\?\\") {
        // \\?\UNC\server\share stays as-is: it has no drive-letter form
        if !rest.starts_with("UNC\\") {
            return PathBuf::from(rest.to_string());
        }
    }
    p
}

fn canonicalize(path: &Path) -> Result<PathBuf, ModuleError> {
    canon(path).map_err(|e| ModuleError::Io { path: path.to_path_buf(), message: e.to_string() })
}

fn read_and_parse(
    path: &Path,
    overlay: &HashMap<PathBuf, String>,
    is_entry: bool,
    imported_aliases: &HashMap<String, TypeExpr>,
) -> Result<(Program, String, Vec<(String, TypeExpr)>), ModuleError> {
    let source = match overlay.get(path) {
        Some(text) => text.clone(),
        None => std::fs::read_to_string(path)
            .map_err(|e| ModuleError::Io { path: path.to_path_buf(), message: e.to_string() })?,
    };
    let (tokens, spec) = Lexer::new(&source).tokenize_with_spec().map_err(|error| ModuleError::Lex {
        path: path.to_path_buf(),
        message: error.to_string(),
        error,
    })?;
    if !is_entry {
        if let Some((name, line, col)) = spec.directives.first() {
            return Err(ModuleError::DirectiveInImport { path: path.to_path_buf(), name: name.clone(), line: *line, col: *col });
        }
    }
    let (program, public_aliases) = Parser::new(tokens)
        .with_imported_aliases(imported_aliases.clone())
        .parse_module()
        .map_err(|e| ModuleError::Parse { path: path.to_path_buf(), message: e.to_string(), error: e })?;
    Ok((program, source, public_aliases))
}

/// `name` or `alias.name`: how the importer writes an imported name
fn prefixed(alias: &Option<String>, name: &str) -> String {
    match alias {
        Some(g) => format!("{g}.{name}"),
        None => name.to_string(),
    }
}

/// rewrites every struct or enum name inside a type with `f` (aliases carry them across files)
fn map_type_names(ty: &TypeExpr, f: &dyn Fn(&str) -> String) -> TypeExpr {
    let go = |t: &TypeExpr| map_type_names(t, f);
    match ty {
        TypeExpr::Named(n) => TypeExpr::Named(f(n)),
        TypeExpr::Generic(n, args) => TypeExpr::Generic(f(n), args.iter().map(go).collect()),
        TypeExpr::Array(t) => TypeExpr::Array(Box::new(go(t))),
        TypeExpr::Map(k, v) => TypeExpr::Map(Box::new(go(k)), Box::new(go(v))),
        TypeExpr::Function { params, ret, sig } => TypeExpr::Function {
            params: params.iter().map(go).collect(),
            ret: Box::new(go(ret)),
            sig: sig.clone(),
        },
        TypeExpr::Optional(t) => TypeExpr::Optional(Box::new(go(t))),
        TypeExpr::Task(t) => TypeExpr::Task(Box::new(go(t))),
        TypeExpr::Union(ms) => TypeExpr::Union(ms.iter().map(go).collect()),
        other => other.clone(),
    }
}

impl Resolver {
    /// loads `path` (already canonical), resolving its imports first.
    /// idempotent: a second call for the same module is a no-op, which
    /// is what makes diamond imports load a shared module exactly once.
    fn load_module(&mut self, path: &Path) -> Result<(), ModuleError> {
        if self.loaded.contains_key(path) {
            return Ok(());
        }

        if let Some(start) = self.in_progress.iter().position(|p| p == path) {
            let mut chain: Vec<PathBuf> = self.in_progress[start..].to_vec();
            chain.push(path.to_path_buf());
            return Err(ModuleError::Cycle { chain });
        }
        self.in_progress.push(path.to_path_buf());

        let is_entry = path == self.entry;
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        // parsed once to find the imports, which load first; a file that uses an imported alias is then
        // parsed again with those aliases in scope (a parse is cheap, and the imports are loaded once)
        let (first, _, _) = read_and_parse(path, &self.overlay, is_entry, &HashMap::new())?;
        let seed = self.imported_alias_seed(path, &dir, &first)?;
        let (mut program, source, public_aliases) = read_and_parse(path, &self.overlay, is_entry, &seed)?;
        self.sources.push((path.to_path_buf(), source));

        // every Pos in this module gets stamped with the file it came
        // from BEFORE renaming/merging. so any error from here on
        // (collision, later a type error) can say which file it's in,
        // even for the entry file (single-file programs benefit too:
        // an error there now names the file too, not just line/col
        annotate::annotate_file(&mut program.stmts, &error::friendly(path));

        // 1) this module's own top-level symbols and their mangled names
        let mut symbols: HashMap<String, Symbol> = HashMap::new();
        for stmt in &program.stmts {
            if let Some((name, exported, pos)) = declared_symbol(stmt) {
                let mangled = if is_entry { name.clone() } else { mangle(path, &name) };
                if let Some(prev) = symbols.get(&name) {
                    return Err(ModuleError::Collision {
                        file: path.to_path_buf(),
                        name,
                        kind: CollisionKind::LocalVsLocal,
                        second: pos.clone(),
                        first: prev.pos.clone(),
                    });
                }
                symbols.insert(name, Symbol { mangled, exported, pos: pos.clone() });
            }
        }

        // 2) resolve every import / re-export: load the dependency, then
        // either bring its exported names into THIS module's scope
        // (import) or list them as importable from this module
        // (re-export). same validation for both. only the destination
        // differs, which is the whole difference between the two. tidy.
        let mut name_map: NameMap = symbols.iter().map(|(k, v)| (k.clone(), v.mangled.clone())).collect();
        let mut imported_here: HashMap<String, spg_parser::ast::Pos> = HashMap::new();
        // same names as `imported_here`, plus the path each came from
        let mut imported_from: HashMap<String, (spg_parser::ast::Pos, String)> = HashMap::new();
        let mut reexports: HashMap<String, Symbol> = HashMap::new();
        // every `as file` alias of this module, in source order, with where it was first used
        let mut aliases: Vec<(String, spg_parser::ast::Pos)> = Vec::new();
        // the dotted names an alias brings in (`file.x`), each with where it was used
        let mut aliased: HashMap<String, spg_parser::ast::Pos> = HashMap::new();
        // the aliases that name a native binary, with what each lists and what the binary exports
        let mut native_aliases: HashMap<String, rename::NativeAlias> = HashMap::new();

        for stmt in &program.stmts {
            let (names, from, pos, is_reexport, alias) = match stmt {
                Stmt::Use { names, from, pos, alias } => (names, from, pos, false, alias.as_ref()),
                Stmt::ReExport { names, from, pos, alias } => (names, from, pos, true, alias.as_ref()),
                _ => continue, // `attach` is handled after this loop
            };
            if let Some(alias) = alias.filter(|_| !is_reexport) {
                note_alias(&mut aliases, alias, pos, path)?;
                if native::is_native_path(from) {
                    let exports = native::open_cached(&dir.join(from))
                        .map(|(_, lib)| lib.manifest.functions.iter().map(|f| f.name.clone()).collect())
                        .unwrap_or_default();
                    native_aliases.insert(
                        alias.clone(),
                        rename::NativeAlias { from: from.clone(), imported: names.clone(), exports },
                    );
                }
            }

            let resolved = self.resolve_names(path, &dir, names, from, pos)?;

            for (name, sym) in resolved {
                if let (Some(alias), true) = (alias, is_reexport) {
                    // `public (x) from "y" as m`: exported as `m.x`, for the files that attach this one.
                    // it is not a name of this file, so it does not enter its scope
                    let key = format!("{alias}.{name}");
                    if let Some(prev) = reexports.get(&key) {
                        return Err(ModuleError::Collision {
                            file: path.to_path_buf(),
                            name: key,
                            kind: CollisionKind::ReExportVsReExport,
                            second: pos.clone(),
                            first: prev.pos.clone(),
                        });
                    }
                    reexports.insert(key, Symbol { mangled: sym.mangled, exported: true, pos: pos.clone() });
                    continue;
                }
                if let Some(alias) = alias {
                    // `file.x`: in scope only under that dotted name, never as a plain `x`
                    add_aliased(&mut name_map, &mut aliased, alias, &name, sym.mangled, pos, path)?;
                    continue;
                }
                if is_reexport {
                    // importable from here, but not a name inside this
                    // module. it may not clash with what this module
                    // itself exports, nor with another re-export.
                    if let Some(local) = symbols.get(&name).filter(|l| l.exported) {
                        return Err(ModuleError::Collision {
                            file: path.to_path_buf(),
                            name,
                            kind: CollisionKind::ReExportVsLocal,
                            second: pos.clone(),
                            first: local.pos.clone(),
                        });
                    }
                    if let Some(prev) = reexports.get(&name) {
                        return Err(ModuleError::Collision {
                            file: path.to_path_buf(),
                            name,
                            kind: CollisionKind::ReExportVsReExport,
                            second: pos.clone(),
                            first: prev.pos.clone(),
                        });
                    }
                    reexports.insert(name, Symbol { mangled: sym.mangled, exported: true, pos: pos.clone() });
                } else {
                    // an import may not collide with the module's own
                    // declarations, or with another import of the same name
                    if let Some(local) = symbols.get(&name) {
                        return Err(ModuleError::Collision {
                            file: path.to_path_buf(),
                            name,
                            kind: CollisionKind::ImportVsLocal,
                            second: pos.clone(),
                            first: local.pos.clone(),
                        });
                    }
                    if let Some(prev) = imported_here.get(&name) {
                        return Err(ModuleError::Collision {
                            file: path.to_path_buf(),
                            name,
                            kind: CollisionKind::ImportVsImport,
                            second: pos.clone(),
                            first: prev.clone(),
                        });
                    }
                    imported_here.insert(name.clone(), pos.clone());
                    imported_from.insert(name.clone(), (pos.clone(), from.clone()));
                    name_map.insert(name, sym.mangled);
                }
            }
        }

        // 2b) `attach`: every export of the file, at the LOWEST priority.
        // a name this file declares, or imports by name, is never replaced
        // (so a new export in the library can't break its installers). two
        // installs giving one name different meanings is only an error if
        // the name is USED (found while renaming, below). unused = fine.
        let mut installed: HashMap<String, (String, spg_parser::ast::Pos, String)> = HashMap::new();
        let mut ambiguous: HashMap<String, ((spg_parser::ast::Pos, String), (spg_parser::ast::Pos, String))> = HashMap::new();
        for stmt in &program.stmts {
            let Stmt::Attach { from, pos, std, alias } = stmt else { continue };
            // a binary has no names to attach: its functions come in by name, with `use`
            if !*std && native::is_native_path(from) {
                return Err(ModuleError::NativeAttach { importer: path.to_path_buf(), path: from.clone(), pos: pos.clone() });
            }
            // native libraries live in the engine, not in stdlib/. `attach #ps` turns
            // them on (and brings the struct their calls return into the program)
            if *std && spg_lexer::is_install_namespace(from) {
                if !self.natives.iter().any(|n| n == from) {
                    self.natives.push(from.clone());
                }
                continue;
            }
            // `attach #name` points at the standard library folder.
            // `attach "path"` is a path relative to this file, as before
            let target = if *std {
                let file = standard_module(from).map_err(|message| ModuleError::Io {
                    path: path.to_path_buf(),
                    message,
                })?;
                file.to_string_lossy().into_owned()
            } else {
                from.clone()
            };
            // `attach "x" as file`: every export under `file.`, so nothing here competes
            // with the names of the file (that is checked once all names are known, below)
            if let Some(alias) = alias {
                note_alias(&mut aliases, alias, pos, path)?;
                for (name, sym) in self.resolve_all(path, &dir, &target, pos)? {
                    add_aliased(&mut name_map, &mut aliased, alias, &name, sym.mangled, pos, path)?;
                }
                continue;
            }
            for (name, sym) in self.resolve_all(path, &dir, &target, pos)? {
                if symbols.contains_key(&name) || imported_here.contains_key(&name) {
                    continue;
                }
                match installed.get(&name) {
                    // the same declaration reached twice (e.g. through a re-export). déjà vu.
                    Some((mangled, ..)) if *mangled == sym.mangled => {}
                    Some((_, first_pos, first_from)) => {
                        ambiguous
                            .entry(name)
                            .or_insert(((first_pos.clone(), first_from.clone()), (pos.clone(), from.clone())));
                    }
                    None => {
                        installed.insert(name, (sym.mangled, pos.clone(), from.clone()));
                    }
                }
            }
        }
        for (name, (mangled, ..)) in &installed {
            if !ambiguous.contains_key(name) {
                name_map.insert(name.clone(), mangled.clone());
            }
        }
        // an alias is a plain name in this file too (`file` in `file.x`), so it may not be a
        // name the file already has. checked here, once every name in scope is known
        for (alias, alias_pos) in &aliases {
            let taken = symbols
                .get(alias)
                .map(|s| s.pos.clone())
                .or_else(|| imported_here.get(alias).cloned())
                .or_else(|| installed.get(alias).map(|(_, p, _)| p.clone()))
                .or_else(|| ambiguous.get(alias).map(|((p, _), _)| p.clone()));
            if let Some(first) = taken {
                return Err(ModuleError::Collision {
                    file: path.to_path_buf(),
                    name: alias.clone(),
                    kind: CollisionKind::AliasVsName,
                    second: alias_pos.clone(),
                    first,
                });
            }
        }

        // 3) rewrite every declaration and use to the mangled names, drop
        // the (now eaten) import statements, and append to the output
        // the exported aliases, with their struct and enum names mangled the way this module's are
        let exported_aliases: HashMap<String, TypeExpr> = public_aliases
            .into_iter()
            .map(|(name, target)| {
                let mangled = map_type_names(&target, &|x: &str| name_map.get(x).cloned().unwrap_or_else(|| x.to_string()));
                (name, mangled)
            })
            .collect();
        let alias_names: std::collections::HashSet<String> = aliases.iter().map(|(a, _)| a.clone()).collect();
        let mut renamer = Renamer::new(&name_map)
            .with_ambiguous(ambiguous.keys().cloned().collect())
            .with_aliases(alias_names)
            .with_native_aliases(native_aliases);
        renamer.rename_program(&mut program.stmts);
        if let Some(name) = renamer.used_ambiguous().into_iter().next() {
            let (first, second) = ambiguous.remove(&name).expect("only ambiguous names are recorded");
            return Err(ModuleError::AmbiguousAttach { file: path.to_path_buf(), name, first, second });
        }
        if let Some((pos, message)) = renamer.first_alias_fault() {
            return Err(ModuleError::AliasMisuse { file: path.to_path_buf(), pos, message });
        }
        program.stmts.retain(|s| !matches!(s, Stmt::Use { .. } | Stmt::ReExport { .. } | Stmt::Attach { .. }));
        self.merged.extend(program.stmts);

        self.in_progress.pop();
        self.loaded.insert(path.to_path_buf(), ModuleInfo { aliases: exported_aliases, symbols, reexports, imported: imported_from });
        Ok(())
    }
}

impl Resolver {
    /// loads `from` (relative to the file that mentions it) and looks up
    /// every requested name in what that module exposes to importers.
    /// its exported declarations plus whatever it re-exports. returns the
    /// `(name, symbol)` pairs, or the first thing wrong with the request.
    /// shared by `use` and `export ... from`. both ask the same
    /// question of the dependency. nosy little resolver.
    /// the `public type` aliases that the `attach` and `use` statements of `program` bring into scope,
    /// under the names the importer writes (`Value`, or `g.Value` after `as g`)
    fn imported_alias_seed(
        &mut self,
        importer: &Path,
        dir: &Path,
        program: &Program,
    ) -> Result<HashMap<String, TypeExpr>, ModuleError> {
        let mut seed = HashMap::new();
        for stmt in &program.stmts {
            match stmt {
                Stmt::Use { names, from, pos, alias } if from.ends_with(".spg") && !native::is_native_path(from) => {
                    let dep = self.load_dep(importer, dir, from, pos)?;
                    let exported = self.loaded.get(&dep).expect("load_dep just loaded it").aliases.clone();
                    for name in names {
                        if let Some(target) = exported.get(name) {
                            seed.insert(prefixed(alias, name), target.clone());
                        }
                    }
                }
                Stmt::Attach { from, pos, std: false, alias } if from.ends_with(".spg") && !native::is_native_path(from) => {
                    let dep = self.load_dep(importer, dir, from, pos)?;
                    let exported = self.loaded.get(&dep).expect("load_dep just loaded it").aliases.clone();
                    for (name, target) in exported {
                        seed.insert(prefixed(alias, &name), target);
                    }
                }
                _ => {}
            }
        }
        Ok(seed)
    }

    fn resolve_names(
        &mut self,
        importer: &Path,
        dir: &Path,
        names: &[String],
        from: &str,
        pos: &spg_parser::ast::Pos,
    ) -> Result<Vec<(String, Symbol)>, ModuleError> {
        if native::is_native_path(from) {
            return self.resolve_native(importer, dir, names, from, pos);
        }
        let dep_path = self.load_dep(importer, dir, from, pos)?;
        let dep = self.loaded.get(&dep_path).expect("load_module just inserted it");
        self.pick_names(dep, importer, names, from, pos)
    }

    /// `use (x) from "m.so"`: opens the binary, checks the names asked for against its manifest
    /// and registers each function with the runtime. the functions take the names `@native<id>.x`,
    /// which the checker types from the manifest and the VM calls through the registry
    fn resolve_native(
        &mut self,
        importer: &Path,
        dir: &Path,
        names: &[String],
        from: &str,
        pos: &spg_parser::ast::Pos,
    ) -> Result<Vec<(String, Symbol)>, ModuleError> {
        let native_error = |reason: String| ModuleError::NativeLoad {
            importer: importer.to_path_buf(),
            path: from.to_string(),
            pos: pos.clone(),
            reason,
        };
        let full = dir.join(from);
        // the cache loads a binary once per content: a recompiled one is a new key, so its functions are new
        let (fingerprint, library) = native::open_cached(&full).map_err(native_error)?;
        check_native_names(&library.manifest, importer, names, from, pos)?;

        let key = format!("native{:x}", fingerprint);
        let mut out = Vec::with_capacity(names.len());
        for name in names {
            let function = library
                .manifest
                .functions
                .iter()
                .find(|f| &f.name == name)
                .expect("checked against the manifest above");
            let address = library.symbol(name).map_err(native_error)?;
            let index = spg_libs::dynamic::register(
                &key,
                name,
                &native::signature(function),
                function.params.len(),
                address as usize,
                Box::new(library.clone()),
            )
            .map_err(native_error)?;
            // a binary built with spaghetti-export can report its panics; an older one just cannot
            if let Ok(take_panic) = library.symbol("spg_take_panic") {
                spg_libs::dynamic::set_panic_check(index, take_panic as usize);
            }
            out.push((name.clone(), Symbol { mangled: format!("@{}.{}", key, name), exported: true, pos: pos.clone() }));
        }
        Ok(out)
    }

    /// everything `from` exposes to importers (its exports plus what it
    /// re-exports), sorted by name so results never depend on hash order
    fn resolve_all(
        &mut self,
        importer: &Path,
        dir: &Path,
        from: &str,
        pos: &spg_parser::ast::Pos,
    ) -> Result<Vec<(String, Symbol)>, ModuleError> {
        let dep_path = self.load_dep(importer, dir, from, pos)?;
        let dep = self.loaded.get(&dep_path).expect("load_module just inserted it");
        let mut out: Vec<(String, Symbol)> = dep.reexports.iter().map(|(n, s)| (n.clone(), s.clone())).collect();
        out.extend(dep.symbols.iter().filter(|(_, s)| s.exported).map(|(n, s)| (n.clone(), s.clone())));
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    /// checks the path, finds the file relative to the IMPORTING file, and loads it
    fn load_dep(
        &mut self,
        importer: &Path,
        dir: &Path,
        from: &str,
        pos: &spg_parser::ast::Pos,
    ) -> Result<PathBuf, ModuleError> {
        if !from.ends_with(".spg") {
            return Err(ModuleError::MissingExtension {
                importer: importer.to_path_buf(),
                path: from.to_string(),
                pos: pos.clone(),
            });
        }

        // the path is relative to the IMPORTING file, not the cwd.
        // a missing file is reported with the path as the user wrote it
        // (not the half-joined `/dir/./x.spg` the join produces). honest paths.
        let dep_path = canonicalize_in(&dir.join(from), &self.overlay).map_err(|e| ModuleError::Io {
            path: PathBuf::from(from),
            message: format!(
                "{} (imported from '{}' at line {}, column {})",
                e,
                error::friendly(importer),
                pos.line,
                pos.col
            ),
        })?;
        self.load_module(&dep_path)?;
        Ok(dep_path)
    }

    fn pick_names(
        &self,
        dep: &ModuleInfo,
        importer: &Path,
        names: &[String],
        from: &str,
        pos: &spg_parser::ast::Pos,
    ) -> Result<Vec<(String, Symbol)>, ModuleError> {
        let mut out = Vec::with_capacity(names.len());
        for name in names {
            // a `public type` alias is not a symbol: it was already brought in while parsing the importer
            if dep.aliases.contains_key(name) {
                continue;
            }
            // a re-exported name is exactly as importable as a declared
            // one. declared-but-not-exported gets its own error below
            if let Some(sym) = dep.reexports.get(name) {
                out.push((name.clone(), sym.clone()));
                continue;
            }
            let Some(sym) = dep.symbols.get(name) else {
                // `use (m) from "y"`, where `m` is a file alias of `y` (`public (...) from ... as m`): its
                // members come in one by one as `m.x`, the same names `attach "y"` would bring
                let prefix = format!("{name}.");
                let members: Vec<(String, Symbol)> =
                    dep.reexports.iter().filter(|(key, _)| key.starts_with(&prefix)).map(|(key, sym)| (key.clone(), sym.clone())).collect();
                if !members.is_empty() {
                    out.extend(members);
                    continue;
                }
                // it's in that module's scope only because it imported it
                // say so, since "no declaration" would send the user
                // looking at a file where the name plainly appears. ugh, yes.
                if let Some((at, origin)) = dep.imported.get(name) {
                    return Err(ModuleError::ImportedNotReExported {
                        importer: importer.to_path_buf(),
                        module: from.to_string(),
                        name: name.clone(),
                        pos: pos.clone(),
                        imported_at: at.clone(),
                        origin: origin.clone(),
                    });
                }
                return Err(ModuleError::UnknownExport {
                    importer: importer.to_path_buf(),
                    module: from.to_string(),
                    name: name.clone(),
                    pos: pos.clone(),
                });
            };
            if !sym.exported {
                return Err(ModuleError::NotExported {
                    importer: importer.to_path_buf(),
                    module: from.to_string(),
                    name: name.clone(),
                    pos: pos.clone(),
                });
            }
            out.push((name.clone(), sym.clone()));
        }
        Ok(out)
    }
}

/// every name asked for in `use` must be a function of the binary's manifest
fn check_native_names(
    manifest: &native::Manifest,
    importer: &Path,
    names: &[String],
    from: &str,
    pos: &spg_parser::ast::Pos,
) -> Result<(), ModuleError> {
    for name in names {
        if !manifest.functions.iter().any(|f| &f.name == name) {
            return Err(ModuleError::UnknownExport {
                importer: importer.to_path_buf(),
                module: from.to_string(),
                name: name.clone(),
                pos: pos.clone(),
            });
        }
    }
    Ok(())
}

/// records an `as alias` on a statement. one alias is one file: the second statement
/// that uses the same alias is an error
fn note_alias(
    aliases: &mut Vec<(String, spg_parser::ast::Pos)>,
    alias: &str,
    pos: &spg_parser::ast::Pos,
    file: &Path,
) -> Result<(), ModuleError> {
    if let Some((_, first)) = aliases.iter().find(|(a, _)| a == alias) {
        return Err(ModuleError::Collision {
            file: file.to_path_buf(),
            name: alias.to_string(),
            kind: CollisionKind::AliasVsAlias,
            second: pos.clone(),
            first: first.clone(),
        });
    }
    aliases.push((alias.to_string(), pos.clone()));
    Ok(())
}

/// puts `file.name` in scope, pointing at `mangled`. the same dotted name twice is an error
fn add_aliased(
    name_map: &mut NameMap,
    aliased: &mut HashMap<String, spg_parser::ast::Pos>,
    alias: &str,
    name: &str,
    mangled: String,
    pos: &spg_parser::ast::Pos,
    file: &Path,
) -> Result<(), ModuleError> {
    let key = format!("{alias}.{name}");
    if let Some(first) = aliased.get(&key) {
        return Err(ModuleError::Collision {
            file: file.to_path_buf(),
            name: key,
            kind: CollisionKind::ImportVsImport,
            second: pos.clone(),
            first: first.clone(),
        });
    }
    aliased.insert(key.clone(), pos.clone());
    name_map.insert(key, mangled);
    Ok(())
}

/// `(name, exported, pos)` for a statement that declares a module-level
/// symbol. `None` for everything else
fn declared_symbol(stmt: &Stmt) -> Option<(String, bool, &spg_parser::ast::Pos)> {
    match stmt {
        Stmt::FunctionDecl { name, exported: true, .. } if spg_parser::ast::value_method_type(name).is_some() => None,
        Stmt::FunctionDecl { name, exported, pos, .. } => Some((name.clone(), *exported, pos)),
        Stmt::StructDecl { name, exported, pos, .. } => Some((name.clone(), *exported, pos)),
        Stmt::EnumDecl { name, exported, pos, .. } => Some((name.clone(), *exported, pos)),
        Stmt::Let { name, exported, pos, .. } => Some((name.clone(), *exported, pos)),
        Stmt::Const { name, exported, pos, .. } => Some((name.clone(), *exported, pos)),
        _ => None,
    }
}

/// `<file stem>::<name>`. readable in error messages. the stem alone
/// isn't unique (`a/util.spg` vs `b/util.spg`), so the path's own hash
/// is appended as a tiebreaker. a hash for the drama.
fn mangle(path: &Path, name: &str) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("module");
    format!("{}#{:x}{}{}", stem, short_hash(path), spg_parser::ast::MANGLE_SEP, name)
}

fn short_hash(path: &Path) -> u32 {
    // FNV-1a over the path bytes. stable across runs (unlike the
    // std HashMap hasher), so mangled names don't change run to run
    let mut h: u32 = 0x811c9dc5;
    for b in path.to_string_lossy().as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    h & 0xffff
}

#[cfg(test)]
mod verbatim_tests {
    use super::strip_verbatim;
    use std::path::PathBuf;

    #[test]
    fn strips_drive_prefix() {
        let p = strip_verbatim(PathBuf::from(r"\\?\C:\spaghetti-prot\a.spg"));
        assert_eq!(p, PathBuf::from(r"C:\spaghetti-prot\a.spg"));
    }

    #[test]
    fn keeps_unc_and_plain() {
        let unc = PathBuf::from(r"\\?\UNC\srv\share\a.spg");
        assert_eq!(strip_verbatim(unc.clone()), unc);
        let plain = PathBuf::from("/home/x/a.spg");
        assert_eq!(strip_verbatim(plain.clone()), plain);
    }
}

#[cfg(test)]
mod native_import_tests {
    use super::*;

    /// writes `main.spg` into a fresh folder and resolves it
    fn resolve_main(name: &str, source: &str) -> Result<Program, ModuleError> {
        let dir = std::env::temp_dir().join(format!("spg_native_import_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("main.spg");
        std::fs::write(&entry, source).unwrap();
        resolve(&entry)
    }

    const SUM_MANIFEST: &str = "abi 1\nfn sum(a: i64, b: i64) -> i64";

    #[test]
    fn check_accepts_a_name_the_manifest_declares() {
        let importer = Path::new("main.spg");
        let pos = spg_parser::ast::Pos { line: 1, col: 1, len: 1, focus: 0, file: None };
        let manifest = native::parse_manifest(SUM_MANIFEST).unwrap();
        assert!(check_native_names(&manifest, importer, &["sum".to_string()], "./m.so", &pos).is_ok());
    }

    #[test]
    fn check_refuses_a_name_the_manifest_does_not_declare() {
        let importer = Path::new("main.spg");
        let pos = spg_parser::ast::Pos { line: 1, col: 1, len: 1, focus: 0, file: None };
        let manifest = native::parse_manifest(SUM_MANIFEST).unwrap();
        let err = check_native_names(&manifest, importer, &["sub".to_string()], "./m.so", &pos).unwrap_err();
        assert!(matches!(err, ModuleError::UnknownExport { ref name, .. } if name == "sub"));
    }

    #[test]
    fn use_of_a_missing_binary_is_reported() {
        let err = resolve_main("use_missing", "use (sum) from \"./missing.so\" as mod\n").unwrap_err();
        assert!(matches!(err, ModuleError::NativeLoad { ref reason, .. } if reason.contains("cannot read the binary")));
    }

    #[test]
    fn attach_of_a_binary_is_refused() {
        let err = resolve_main("attach_refused", "attach \"./m.so\"\n").unwrap_err();
        assert!(matches!(err, ModuleError::NativeAttach { .. }));
    }

    #[test]
    fn attach_of_a_dll_is_refused_too() {
        let err = resolve_main("attach_dll", "attach \"./m.dll\"\n").unwrap_err();
        assert!(matches!(err, ModuleError::NativeAttach { .. }));
    }
}

#[cfg(test)]
mod edited_binary_tests {
    use super::*;

    /// the same process resolves a program twice, with the binary rebuilt in between (as the editor does)
    #[test]
    fn an_edited_binary_is_registered_again_in_the_same_process() {
        let Ok(original) = std::env::var("SPG_TEST_NATIVE_SUM") else { return };
        let dir = std::env::temp_dir().join(format!("spg_edited_binary_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let binary = dir.join("libsum.so");
        std::fs::copy(&original, &binary).unwrap();
        let entry = dir.join("main.spg");
        std::fs::write(&entry, "use (sum) from \"./libsum.so\" as mod\n").unwrap();

        resolve(&entry).expect("the first build resolves");
        let before: Vec<String> = spg_libs::dynamic::entries().into_iter().map(|e| e.1).collect();

        let mut bytes = std::fs::read(&binary).unwrap();
        bytes.extend_from_slice(b"rebuilt");
        std::fs::write(&binary, &bytes).unwrap();
        resolve(&entry).expect("the rebuilt binary resolves without a restart");

        let after: Vec<String> = spg_libs::dynamic::entries().into_iter().map(|e| e.1).collect();
        let new_modules: Vec<&String> = after.iter().filter(|m| !before.contains(m)).collect();
        assert_eq!(new_modules.len(), 1, "the rebuilt binary gets its own module key: {:?}", after);
        assert!(new_modules[0].starts_with("native"));
    }
}

#[cfg(test)]
mod alias_member_tests {
    use super::*;

    /// resolves a program that uses the sum binary under `mod`, with `source` as its body
    fn resolve_with_binary(name: &str, source: &str) -> Result<Program, ModuleError> {
        let dir = std::env::temp_dir().join(format!("spg_alias_member_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(std::env::var("SPG_TEST_NATIVE_SUM").unwrap(), dir.join("libnative_sum.so")).unwrap();
        let entry = dir.join("main.spg");
        std::fs::write(&entry, source).unwrap();
        resolve(&entry)
    }

    #[test]
    fn a_function_the_binary_has_but_the_use_did_not_list_says_so() {
        let Ok(_) = std::env::var("SPG_TEST_NATIVE_SUM") else { return };
        let err = resolve_with_binary(
            "not_listed",
            "use (sum) from \"./libnative_sum.so\" as mod\nprint(mod.sub(1, 2))\n",
        )
        .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("is in the binary"), "{}", text);
        assert!(text.contains("use (sum, sub) from \"./libnative_sum.so\" as mod"), "{}", text);
    }

    #[test]
    fn a_function_the_binary_does_not_have_says_so() {
        let Ok(_) = std::env::var("SPG_TEST_NATIVE_SUM") else { return };
        let err = resolve_with_binary(
            "no_such",
            "use (sum) from \"./libnative_sum.so\" as mod\nprint(mod.nope(1, 2))\n",
        )
        .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("the binary \"./libnative_sum.so\" has no function 'nope'"), "{}", text);
    }
}
