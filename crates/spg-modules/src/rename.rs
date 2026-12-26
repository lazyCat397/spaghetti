//! rewrites symbol names across a whole module's AST. the name shuffler.
//!
//! every top-level symbol of a module gets a globally unique "mangled"
//! name, and every USE of a symbol (inside that module or, via an
//! import, inside another one) gets rewritten to that mangled name. after
//! this pass runs on every module, the merged program has no name
//! collisions, so the typechecker/compiler never need to know files
//! existed. blissful, again.
//!
//! the one subtlety is shadowing: a function param or a `let` inside
//! a block can legitimately reuse a name that ALSO exists at module
//! level. renaming that use would silently retarget it at the wrong
//! variable, so the walk tracks which names are shadowed by a
//! local and leaves those alone. mirrors the typechecker's own
//! block-scoping rule exactly. the sneaky part, handled.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use spg_parser::ast::{Block, Expr, Param, Pos, Stmt, TypeExpr, MANGLE_SEP};

/// one counter for the whole process, so nested functions never clash across modules
static NESTED_FN_SEQ: AtomicUsize = AtomicUsize::new(0);

/// the unique name a function declared inside a block gets once it is lifted to the
/// top of the program. `display_name` strips the prefix, so messages still say `helper`
fn lifted_name(name: &str) -> String {
    let n = NESTED_FN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("nested{}{}{}", n, MANGLE_SEP, name)
}

/// `original name -> mangled name` for everything a module can see
/// (its own top-level symbols plus whatever it imported)
pub type NameMap = HashMap<String, String>;

/// an alias of a native binary (`use (sum) from "x.dll" as mod`): what it brings in and what the binary has
#[derive(Clone, Debug)]
pub struct NativeAlias {
    /// the path as written in the `use`
    pub from: String,
    /// the names the `use` lists
    pub imported: Vec<String>,
    /// every function the binary exports, listed or not
    pub exports: Vec<String>,
}

pub struct Renamer<'a> {
    map: &'a NameMap,
    /// names that two `attach`s provide with DIFFERENT meanings. harmless
    /// until something uses them, so a use gets recorded in `hits`
    ambiguous: HashSet<String>,
    hits: std::cell::RefCell<Vec<String>>,
    /// one set per open block. a name in ANY of them is a local that
    /// shadows the module-level symbol of the same name
    /// one frame per open block: a plain local maps to `None`, a function declared
    /// in that block maps to `Some(lifted name)`
    shadowed: Vec<HashMap<String, Option<String>>>,
    /// functions declared inside blocks, already renamed, waiting to join the top level
    lifted: Vec<Stmt>,
    /// the names `as file` introduces in this module. `file` alone is not a value
    aliases: HashSet<String>,
    native_aliases: std::collections::HashMap<String, NativeAlias>,
    /// every misuse of an alias in this module (write to a member, unknown member, alias as
    /// a value), as (where, message), in source order. the first one is reported
    alias_faults: std::cell::RefCell<Vec<(Pos, String)>>,
}

impl<'a> Renamer<'a> {
    pub fn new(map: &'a NameMap) -> Self {
        Renamer {
            map,
            ambiguous: HashSet::new(),
            hits: std::cell::RefCell::new(Vec::new()),
            shadowed: Vec::new(),
            lifted: Vec::new(),
            aliases: HashSet::new(),
            native_aliases: std::collections::HashMap::new(),
            alias_faults: std::cell::RefCell::new(Vec::new()),
        }
    }

    pub fn with_ambiguous(mut self, names: HashSet<String>) -> Self {
        self.ambiguous = names;
        self
    }

    /// the ambiguous names that were actually used, first use first
    pub fn used_ambiguous(&self) -> Vec<String> {
        self.hits.borrow().clone()
    }

    pub fn with_native_aliases(mut self, natives: std::collections::HashMap<String, NativeAlias>) -> Self {
        self.native_aliases = natives;
        self
    }

    pub fn with_aliases(mut self, names: HashSet<String>) -> Self {
        self.aliases = names;
        self
    }

    /// the first misuse of an alias in this module, if there is one: (where, message)
    pub fn first_alias_fault(&self) -> Option<(Pos, String)> {
        self.alias_faults.borrow().first().cloned()
    }

    fn fault(&self, pos: &Pos, message: String) {
        self.alias_faults.borrow_mut().push((pos.clone(), message));
    }

    /// true when a local (param, `let`, function in a block) of this name is in scope here,
    /// so `name.x` is a field access on that local and not on an alias
    fn is_local(&self, name: &str) -> bool {
        self.shadowed.iter().any(|frame| frame.contains_key(name))
    }

    /// `file.x` where `file` is an alias of this module: the dotted name the resolver put in
    /// the map, with the position of the access. `None` for anything else
    fn alias_member(&self, expr: &Expr) -> Option<(String, Pos)> {
        let Expr::Field { pos, .. } = expr else { return None };
        // the whole chain `root.a.b`: an alias member can itself be dotted (`p.m.wrap`, when `p` attaches a
        // file that re-exports `wrap` as `m`). the chain is one name, looked up as it reads
        let mut parts: Vec<&str> = Vec::new();
        let mut cur = expr;
        loop {
            match cur {
                Expr::Field { object, field, .. } => {
                    parts.push(field.as_str());
                    cur = object.as_ref();
                }
                Expr::Ident(root, _) => {
                    parts.push(root.as_str());
                    break;
                }
                _ => return None,
            }
        }
        parts.reverse();
        if self.is_local(parts[0]) {
            return None;
        }
        self.map.get(&parts.join(".")).map(|mangled| (mangled.clone(), pos.clone()))
    }

    /// `file.x = ...` where `file` is an alias and `x` one of its members: read-only
    fn refuse_alias_write(&mut self, object: &Expr, field: &str, pos: &Pos) {
        let Expr::Ident(root, _) = object else { return };
        if !self.is_local(root) && self.map.contains_key(&format!("{root}.{field}")) {
            self.fault(pos, format!("'{root}.{field}' is read-only: a member of an alias cannot be assigned"));
        }
    }

    /// `file` on its own, where `file` is an alias: it names a file, not a value
    fn check_bare_alias(&self, name: &str, pos: &Pos) {
        if !self.is_local(name) && self.aliases.contains(name) {
            self.fault(pos, format!("'{name}' is a file alias, not a value: use one of its names, like '{name}.<name>'"));
        }
    }

    fn note_use(&self, name: &str) {
        if self.ambiguous.contains(name) {
            let mut hits = self.hits.borrow_mut();
            if !hits.iter().any(|h| h == name) {
                hits.push(name.to_string());
            }
        }
    }

    fn shadow(&mut self, name: &str) {
        if let Some(top) = self.shadowed.last_mut() {
            top.insert(name.to_string(), None);
        }
    }

    /// resolves a VALUE-position name (variable/function). shadowed
    /// locals keep their own name, module-level symbols get mangled
    fn value_name(&self, name: &str) -> String {
        // the innermost frame that knows the name wins: a local keeps its name, a function
        // declared in a block gets its lifted name
        for frame in self.shadowed.iter().rev() {
            if let Some(entry) = frame.get(name) {
                return match entry {
                    Some(lifted) => lifted.clone(),
                    None => name.to_string(),
                };
            }
        }
        self.note_use(name);
        self.map.get(name).cloned().unwrap_or_else(|| name.to_string())
    }

    /// resolves a TYPE-position name. types live in their own namespace
    /// (a local variable can never shadow a struct name), so no shadow
    /// check here. nothing to check. relax.
    fn type_name(&self, name: &str) -> String {
        self.note_use(name);
        self.map.get(name).cloned().unwrap_or_else(|| name.to_string())
    }

    // ---- types (the name game, round two) ----

    pub fn rename_type(&self, ty: &mut TypeExpr) {
        match ty {
            TypeExpr::Named(n) => *n = self.type_name(n),
            TypeExpr::Array(inner) => self.rename_type(inner),
            TypeExpr::Map(key, value) => {
                self.rename_type(key);
                self.rename_type(value);
            }
            TypeExpr::Optional(inner) => self.rename_type(inner),
            // `Box<Point>`: the base is an imported name too, and so are the arguments
            TypeExpr::Generic(base, args) => {
                *base = self.type_name(base);
                for a in args {
                    self.rename_type(a);
                }
            }
            TypeExpr::Union(members) => {
                for m in members {
                    self.rename_type(m);
                }
            }
            TypeExpr::Function { params, ret, .. } => {
                for p in params {
                    self.rename_type(p);
                }
                self.rename_type(ret);
            }
            _ => {}
        }
    }

    fn rename_params(&self, params: &mut [Param]) {
        for p in params {
            self.rename_type(&mut p.type_ann);
        }
    }

    // ---- statements (the bulk) ----

    /// renames a whole module body. top-level declarations' OWN names are
    /// renamed too (they're in `map` by construction), so a declaration
    /// and every use of it stay in sync. like a good choir.
    pub fn rename_program(&mut self, stmts: &mut Vec<Stmt>) {
        // top-level is the module's outermost block. locals declared
        // here are module-level symbols (already in `map`), NOT shadows,
        // so no shadow frame gets pushed for it
        for stmt in stmts.iter_mut() {
            self.rename_stmt(stmt, true);
        }
        // the functions lifted out of blocks join the top level
        stmts.append(&mut self.lifted);
    }

    fn rename_block(&mut self, block: &mut Block) {
        // every function declared directly in this block is visible in the whole block,
        // before its declaration too, and inside its own body (that is what makes recursion work)
        let mut frame = HashMap::new();
        for stmt in &block.stmts {
            if let Stmt::FunctionDecl { name, .. } = stmt {
                frame.insert(name.clone(), Some(lifted_name(name)));
            }
        }
        self.shadowed.push(frame);
        for stmt in &mut block.stmts {
            self.rename_stmt(stmt, false);
        }
        self.shadowed.pop();
    }

    fn rename_stmt(&mut self, stmt: &mut Stmt, top_level: bool) {
        match stmt {
            Stmt::Let { name, type_ann, value, .. } | Stmt::Const { name, type_ann, value, .. } => {
                // the initializer is evaluated BEFORE the new name comes
                // into scope, so `let x = x + 1` reads the outer `x`. sneaky!
                self.rename_expr(value);
                if let Some(t) = type_ann {
                    self.rename_type(t);
                }
                if top_level {
                    *name = self.value_name(name);
                } else {
                    self.shadow(name);
                }
            }

            Stmt::Assign { name, value, .. } => {
                self.rename_expr(value);
                *name = self.value_name(name);
            }

            Stmt::IndexAssign { array, index, value, .. } => {
                self.rename_expr(array);
                self.rename_expr(index);
                self.rename_expr(value);
            }
            Stmt::IndexCompoundAssign { array, index, value, .. } => {
                self.rename_expr(array);
                self.rename_expr(index);
                self.rename_expr(value);
            }
            Stmt::FieldAssign { object, field, value, pos } => {
                self.refuse_alias_write(object, field, pos);
                self.rename_expr(object);
                self.rename_expr(value);
            }
            Stmt::FieldCompoundAssign { object, field, value, pos, .. } => {
                self.refuse_alias_write(object, field, pos);
                self.rename_expr(object);
                self.rename_expr(value);
            }

            Stmt::Match { subject, arms, else_branch, .. } => {
                self.rename_expr(subject);
                for arm in arms.iter_mut() {
                    for v in arm.values.iter_mut() {
                        self.rename_expr(v);
                    }
                    self.rename_block(&mut arm.body);
                }
                if let Some(b) = else_branch {
                    self.rename_block(b);
                }
            }

            Stmt::IfStmt { cond, then_branch, else_branch, .. } => {
                self.rename_expr(cond);
                self.rename_block(then_branch);
                if let Some(b) = else_branch {
                    self.rename_block(b);
                }
            }

            Stmt::DoWhile { body, cond, .. } => {
                self.rename_block(body);
                self.rename_expr(cond);
            }

            Stmt::While { cond, body, .. } => {
                self.rename_expr(cond);
                self.rename_block(body);
            }

            Stmt::ForIn { var_name, index_var, iterable, body, .. } => {
                self.rename_expr(iterable);
                // the loop variables are visible only inside the body
                self.shadowed.push(HashMap::new());
                self.shadow(var_name);
                if let Some(index) = index_var {
                    self.shadow(index);
                }
                self.rename_block(body);
                self.shadowed.pop();
            }

            Stmt::ForRange { var_name, start, end, step, body, .. } => {
                // start/end/step are evaluated OUTSIDE the loop variable's scope
                self.rename_expr(start);
                self.rename_expr(end);
                if let Some(s) = step {
                    self.rename_expr(s);
                }
                self.shadowed.push(HashMap::new());
                self.shadow(var_name);
                self.rename_block(body);
                self.shadowed.pop();
            }

            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    self.rename_expr(v);
                }
            }

            Stmt::Try { try_block, catch_var, catch_type, catch_block, .. } => {
                self.rename_block(try_block);
                if let Some(t) = catch_type {
                    self.rename_type(t);
                }
                self.shadowed.push(HashMap::new());
                self.shadow(catch_var);
                self.rename_block(catch_block);
                self.shadowed.pop();
            }

            Stmt::FunctionDecl { name, params, return_type, body, .. } => {
                *name = self.value_name(name);
                self.rename_params(params);
                if let Some(rt) = return_type {
                    self.rename_type(rt);
                }
                // params shadow module-level names inside the body
                self.shadowed.push(HashMap::new());
                for p in params.iter() {
                    self.shadow(&p.name);
                }
                self.rename_block(body);
                self.shadowed.pop();
            }

            Stmt::StructDecl { name, fields, .. } => {
                *name = self.type_name(name);
                self.rename_params(fields);
            }

            // the enum's own name is mangled like a struct's. its variants are
            // only ever reached as `Enum.Variant`, so they never need renaming
            Stmt::EnumDecl { name, .. } => *name = self.type_name(name),

            // imports get eaten by the resolver before renaming. by
            // the time a module body gets here, they're gone
            Stmt::Use { .. } | Stmt::ReExport { .. } | Stmt::Attach { .. } => {}

            Stmt::Break { .. } | Stmt::Continue { .. } | Stmt::Empty { .. } => {}
            Stmt::Throw { value, .. } => self.rename_expr(value),

            Stmt::ExprStmt(e) => self.rename_expr(e),
        }
    }

    // ---- expressions (where the names go to die) ----

    fn rename_expr(&mut self, expr: &mut Expr) {
        // `file.x` on an alias is one name: rewritten whole, before the match would rename
        // `file` alone and leave `.x` behind
        if let Some((mangled, pos)) = self.alias_member(expr) {
            *expr = Expr::Ident(mangled, pos);
            return;
        }
        // `file.x` where `file` is an alias but `x` is not one of its names (not public, or not in
        // that file): said plainly, instead of the "undefined variable 'file'" it would become
        if let Expr::Field { object, field, pos } = expr {
            if let Expr::Ident(root, _) = object.as_ref() {
                if !self.is_local(root) && self.aliases.contains(root) {
                    let message = match self.native_aliases.get(root) {
                        // the binary has it, but the `use` did not list it
                        Some(native) if native.exports.iter().any(|e| e == field) => {
                            let mut names = native.imported.clone();
                            names.push(field.clone());
                            format!(
                                "'{root}.{field}' is in the binary \"{}\" but was not imported: list it in the use, e.g. use ({}) from \"{}\" as {root}",
                                native.from,
                                names.join(", "),
                                native.from
                            )
                        }
                        Some(native) => format!(
                            "'{root}.{field}' does not exist: the binary \"{}\" has no function '{field}'",
                            native.from
                        ),
                        None => format!(
                            "'{root}.{field}' does not exist: '{root}' has no public name '{field}' (check the file, or that it is marked public)"
                        ),
                    };
                    self.fault(pos, message);
                    return;
                }
            }
        }
        match expr {
            // `int::max` names no user identifier: nothing to rename
            Expr::IntLit(..) | Expr::UIntLit(..) | Expr::FloatLit(..) | Expr::StringLit(..) | Expr::BoolLit(..) | Expr::NoneLit(..) | Expr::TypeProp { .. } => {}

            Expr::Tuple(items, _) => {
                for i in items {
                    self.rename_expr(i);
                }
            }
            Expr::Element { object, .. } | Expr::Slice { object, .. } => {
                self.rename_expr(object);
            }
            Expr::ArrayLit(items, _) | Expr::Curly(items, _) => {
                for i in items {
                    self.rename_expr(i);
                }
            }

            Expr::MapLit(entries, _) => {
                for (k, v) in entries {
                    self.rename_expr(k);
                    self.rename_expr(v);
                }
            }

            Expr::Ident(name, pos) => {
                self.check_bare_alias(name, pos);
                *name = self.value_name(name);
            }

            // a lambda's params shadow module-level names inside its body,
            // exactly like a function declaration's do. consistent.
            Expr::Lambda { params, return_type, body, .. } => {
                self.rename_params(params);
                if let Some(rt) = return_type {
                    self.rename_type(rt);
                }
                self.shadowed.push(HashMap::new());
                for p in params.iter() {
                    self.shadow(&p.name);
                }
                self.rename_block(body);
                self.shadowed.pop();
            }

            Expr::Binary { left, right, .. } => {
                self.rename_expr(left);
                self.rename_expr(right);
            }

            Expr::Unary { expr, .. } => self.rename_expr(expr),

            Expr::IncDec { target, .. } => self.rename_expr(target),

            // `add<int>`: the function is renamed like any callee, and the type arguments like any written type
            Expr::TypeApp { callee, type_args, .. } => {
                self.rename_expr(callee);
                for t in type_args {
                    self.rename_type(t);
                }
            }
            Expr::Call { callee, args, .. } => {
                self.rename_expr(callee);
                for a in args {
                    self.rename_expr(a);
                }
            }

            // `cor:` names a parameter, which is never renamed; the value is an ordinary expression
            Expr::NamedArg { value, .. } => self.rename_expr(value),

            Expr::Index { array, index, .. } => {
                self.rename_expr(array);
                self.rename_expr(index);
            }

            Expr::StructLit { name, fields, .. } => {
                *name = self.type_name(name);
                for (_, v) in fields {
                    self.rename_expr(v);
                }
            }

            Expr::Field { object, .. } => self.rename_expr(object),

            Expr::IfExpr { cond, then_branch, else_branch, .. } => {
                self.rename_expr(cond);
                self.rename_block(then_branch);
                self.rename_block(else_branch);
            }
        }
    }
}
