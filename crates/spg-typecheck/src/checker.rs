//! the typechecker itself. walks the parser's AST, resolves scope with a
//! stack of symbol tables, checks types, and either spits out a fully
//! typed AST or collects every TypeError it finds on the way. thorough.
//!
//! scope model: one HashMap<String, Ty> per active block, pushed and popped
//! as blocks get entered and left (function bodies, if/while/for/try bodies).
//! a variable is visible in its own block and any nested block. same as
//! C/Rust/JS. function and struct names live in
//! one separate global table (no nested function declarations in
//! v0.1, keeps the resolver sane).

use std::collections::HashMap;

use spg_parser::ast::{self as p, BinaryOp, Expr, Param, Stmt, TypeExpr, UnaryOp};

use crate::typed_ast::{ArrayFnKind, MapFnKind};
use crate::builtins::{
    builtin_signatures, method_namespace, native_array_method_names, native_method_names, BuiltinId,
};
use crate::error::TypeError;

thread_local! {
    /// canonical path of the file that was run, for `@script.isEntry()` (set by `type_check_with`)
    static ENTRY_FILE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// the type parameters of the generic instance being checked (`T` -> `int`). set only
    /// while that instance is checked, so a `let x: T` in its body resolves to the concrete type
    static TYPE_BINDINGS: std::cell::RefCell<Vec<(String, Ty)>> = std::cell::RefCell::new(Vec::new());
    /// the struct and enum names of the program: the only names a type annotation may use besides the builtins
    static KNOWN_TYPES: std::cell::RefCell<std::collections::HashSet<String>> = std::cell::RefCell::new(std::collections::HashSet::new());
    /// where the declaration being checked starts: a type name that is not known is reported there
    static CURRENT_POS: std::cell::RefCell<Option<p::Pos>> = std::cell::RefCell::new(None);
    /// the unknown type names seen while resolving, each with the position it was seen at
    static UNKNOWN_NAMES: std::cell::RefCell<Vec<(String, p::Pos)>> = std::cell::RefCell::new(Vec::new());
}

/// true when nothing declares the name: not a struct or enum of the program, not `Numeric`, not a generic instance
fn is_unknown_type_name(name: &str) -> bool {
    name != "Numeric" && !name.contains('<') && !KNOWN_TYPES.with(|k| k.borrow().contains(name))
}

/// remembers a type name that is neither a builtin nor a declared struct or enum (nor a bound
/// type parameter, which the caller has already resolved). `Numeric` is a bound, not a type
fn note_unknown_type(name: &str) {
    if name == "Numeric" {
        return;
    }
    // a name with `<` is a generic instance (`L<int>`) that came back as a type argument was
    // substituted: the parser never writes one, and the instance is requested where it was written
    if name.contains('<') {
        return;
    }
    if KNOWN_TYPES.with(|k| k.borrow().contains(name)) {
        return;
    }
    let pos = CURRENT_POS.with(|c| c.borrow().clone());
    if let Some(pos) = pos {
        UNKNOWN_NAMES.with(|u| u.borrow_mut().push((name.to_string(), pos)));
    }
}

// the position of the statement being checked: the spot a type name is reported at
thread_local! {
    /// each generic struct instance's base and type arguments (`Box<int>` -> (`Box`, [int])), so a type
    /// parameter can be inferred through an instance (`fn f<T>(b: Box<T>)` called with a `Box<int>`)
    static INSTANCE_ARGS: std::cell::RefCell<HashMap<String, (String, Vec<Ty>)>> = Default::default();
}

thread_local! {
    /// names of the generic structs, so a bare `Box` in a type can be reported
    static GENERIC_BASES: std::cell::RefCell<std::collections::HashSet<String>> = Default::default();
    /// `Box<args>` written in a type, waiting for the checker to instantiate it
    static GENERIC_REQUESTS: std::cell::RefCell<Vec<GenericRequest>> = Default::default();
    /// the instances that could not be made: reported once, and their names stand for `any`
    static GENERIC_FAILED: std::cell::RefCell<std::collections::HashSet<String>> = Default::default();
}

enum GenericRequest {
    Instance { base: String, args: Vec<Ty> },
    Bare { name: String },
}

/// the name of an instance: `Box<int>`, `Box<Box<float>>`
fn instance_name(base: &str, args: &[Ty]) -> String {
    format!("{}<{}>", base, args.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", "))
}

/// binds the type parameters of a generic struct from a value's type: `T` binds to the whole
/// type, and `array<T>`, `T?`, `map<K, V>` bind through their parts. Err: the two types that clash
fn unify_type_param(
    te: &TypeExpr,
    ty: &Ty,
    params: &[String],
    bindings: &mut Vec<(String, Ty)>,
) -> Result<(), (String, Ty, Ty)> {
    match (te, ty) {
        (TypeExpr::Named(n), t) if params.contains(n) => {
            if matches!(t, Ty::NoneLit | Ty::Any) {
                return Ok(());
            }
            match bindings.iter().find(|(p, _)| p == n) {
                Some((_, prev)) if prev.to_string() != t.to_string() => Err((n.clone(), prev.clone(), t.clone())),
                Some(_) => Ok(()),
                None => {
                    bindings.push((n.clone(), t.clone()));
                    Ok(())
                }
            }
        }
        (TypeExpr::Array(inner), Ty::Array(t)) => unify_type_param(inner, t, params, bindings),
        (TypeExpr::Optional(inner), Ty::Optional(t)) => unify_type_param(inner, t, params, bindings),
        (TypeExpr::Optional(inner), t) if !matches!(t, Ty::NoneLit | Ty::Any) => unify_type_param(inner, t, params, bindings),
        (TypeExpr::Map(k, v), Ty::Map(kt, vt)) => {
            unify_type_param(k, kt, params, bindings)?;
            unify_type_param(v, vt, params, bindings)
        }
        _ => Ok(()),
    }
}

/// puts the bindings of an instance in scope (undo with `unbind`, same count)
fn bind(bindings: &[(String, Ty)]) {
    TYPE_BINDINGS.with(|b| b.borrow_mut().extend(bindings.iter().cloned()));
}

fn unbind(count: usize) {
    TYPE_BINDINGS.with(|b| {
        let mut b = b.borrow_mut();
        let keep = b.len().saturating_sub(count);
        b.truncate(keep);
    });
}

fn set_pos_for(stmt: &p::Stmt) {
    let loc = stmt_loc(stmt, &SrcLoc::default());
    let pos = p::Pos { file: loc.file.clone(), line: loc.line, col: loc.col, len: 1, focus: 0 };
    CURRENT_POS.with(|c| *c.borrow_mut() = Some(pos));
}
use crate::typed_ast::{RangeStep, SrcLoc, Ty, TypedBlock, TypedExpr, TypedProgram, TypedStmt};

#[derive(Clone)]
struct FunctionSig {
    params: Vec<Param>,
    return_type: Ty,
}

/// a lambda being checked: where its own scopes start, and the outer locals it grabs
struct LambdaFrame {
    base: usize,
    captures: Vec<(String, Ty)>,
}

/// what the scope stack tracks per name: type, plus whether
/// reassignment is allowed, so `const` gets enforced at the point of
/// `x = ...`, not only at the declaration
#[derive(Clone)]
struct VarInfo {
    ty: Ty,
    mutable: bool,
    /// set once a successfully-checked `name = ...` resolves to THIS binding
    /// (shadowing-exact, because it's the binding's own flag). a `for i in
    /// a..b` reads it for its own variable, so the compiler can skip a copy
    /// when nobody touches `i`. lazy and smart.
    assigned: bool,
    /// set on a narrowed entry (`x != none` proved an `int?` is an `int`): the
    /// scope index of the real binding, so captures and assignments still find it
    origin: Option<usize>,
    /// the type the variable has outside the narrowing. an assignment ends it.
    narrowed_from: Option<Ty>,
    /// `let x = []` with no type written: the position of that declaration, until the first value that
    /// is pushed (or assigned by index) into it gives the element type. still set at the end of its scope is an error
    pending: Option<p::Pos>,
}

/// one declaration of a value-type method (`fn string.nice`). `internal` is the name the
/// function is compiled under: `string.nice` when exported, module-tagged otherwise
#[derive(Debug, Clone)]
struct ValueMethod {
    internal: String,
    exported: bool,
    file: Option<String>,
    /// registration order across all value types: `int::methods` lists user methods by it
    seq: usize,
}

/// where an argument's error points: the whole argument, with the caret on its first character
fn arg_pos(arg: &Expr, fallback: &p::Pos) -> p::Pos {
    let mut spot = arg.pos().cloned().unwrap_or_else(|| fallback.clone());
    spot.focus = 0;
    spot
}

pub struct Checker {
    /// where each argument of the call being checked starts, so an ArgTypeMismatch can
    /// underline the argument itself. set after the args are typed, taken by the next builtin check
    arg_spots: Vec<p::Pos>,
    /// the argument positions of the builtin being checked right now; the helpers that report
    /// argument mismatches read it (they only see the types), and it is restored after nested calls
    builtin_spots: Vec<p::Pos>,
    functions: HashMap<String, FunctionSig>,
    /// generic functions by name. their bodies are checked per instance, never as a template
    generic_fns: HashMap<String, Stmt>,
    /// instance names already made (`add<int>`), so each one is checked once
    generic_instances: std::collections::HashSet<String>,
    /// checked instances, with their location, emitted after the program's own statements
    pending_instances: Vec<(TypedStmt, SrcLoc)>,
    /// the instances being checked right now, outermost first (their nesting is capped)
    instantiating: Vec<String>,
    /// the instances that are in the program (checked-only ones are not, until they are needed)
    emitted: std::collections::HashSet<String>,
    /// `"string.nice"` -> every declaration of that method in the program
    value_methods: HashMap<String, Vec<ValueMethod>>,
    /// struct name -> its fields in declaration order (order matters for
    /// error messages, and maybe a future positional-literal
    /// syntax (even though today's `Name { field: value }` is
    /// checked by name, not position). future problems, future us.
    struct_defs: HashMap<String, Vec<Param>>,
    /// the file that declares each struct: a field or method of another file needs `public`
    struct_files: HashMap<String, Option<String>>,
    /// structs with `guard` blocks: every write to them is wrapped (see `wrap_guarded_write`)
    guarded_structs: std::collections::HashSet<String>,
    /// positions of struct literals already wrapped in `Name.__check(...)`, so the
    /// literal inside the call is checked as itself and not wrapped again
    guard_literals: std::collections::HashSet<(usize, usize)>,
    /// inside a `S.__guard` body: the name of S. writes to `me` there are plain writes
    guard_body_of: Option<String>,
    /// guarded struct -> the fields its guards can change (`None` = all of them)
    guard_snapshots: HashMap<String, Option<Vec<String>>>,
    /// enum name -> its variants in declaration order (a variant's position
    /// is its identity at runtime). an enum value's type is `Ty::Named(name)`;
    /// this table is how it's told apart from a struct.
    enum_defs: HashMap<String, Vec<String>>,
    /// enum name -> the type of its variants' values (`c.value`)
    enum_value_tys: HashMap<String, Ty>,
    /// the field types of each variant of each enum (`Circle(float)` -> [[float]]), same order as the variants.
    /// empty for a variant without fields. filled at collection, checked when the enum is declared
    enum_fields: HashMap<String, Vec<Vec<Ty>>>,
    /// where each struct and enum is declared, for the diagnostics that point at a declaration
    decl_positions: HashMap<String, p::Pos>,
    /// the types already reported as having no finite value, so each is reported once
    reported_uninhabited: std::collections::HashSet<String>,
    scopes: Vec<HashMap<String, VarInfo>>,
    /// true while checking the body of a function declared inside another block (lifted to the top)
    in_nested_fn: bool,
    /// every local that some lambda captures, anywhere in the program. the compiler gives
    /// each of them a shared cell
    /// (owner, name) of every local some lambda or nested function captures. the owner is the function whose
    /// body declares the variable (see `current_owner`), so the same name in another function is no capture
    captured_names: std::collections::HashSet<(String, String)>,
    /// the function whose body is being checked: `main` for the top level, a function's own name inside it. a
    /// function declared inside another one, and a lambda, keep the owner of the function around them
    current_owner: String,
    /// functions declared inside blocks (their unique names, see the renamer)
    nested_names: std::collections::HashSet<String>,
    /// nested functions whose declaration has been checked
    nested_declared: std::collections::HashSet<String>,
    /// the nested functions whose bodies are being checked, innermost last
    nested_stack: Vec<String>,
    /// outer locals each nested function captures, once known
    nested_captures: HashMap<String, Vec<String>>,
    /// generic functions declared inside a block: their instances see the block's locals
    nested_generics: std::collections::HashSet<String>,
    /// the locals visible where each nested function is declared
    nested_visible: HashMap<String, std::collections::HashSet<String>>,
    /// the nested functions that a nested body calls (their captures are settled per block)
    pending_calls: HashMap<String, std::collections::HashSet<String>>,
    /// nested functions, already checked, that join the top level of the program
    lifted: Vec<TypedStmt>,
    /// the declaration of every generic struct, by its name (instances are made from it)
    generic_struct_decls: HashMap<String, Stmt>,
    /// `enum Opt<T>`: the generic enums, made concrete per instance (`Opt<int>`), like the structs above
    generic_enum_decls: HashMap<String, Stmt>,
    /// the type arguments written before a call (`add<int>(3)`), by the call's position (line, col). the
    /// call's instantiation takes them as its first bindings, and removes them
    explicit_type_args: HashMap<(usize, usize), Vec<Ty>>,
    /// expressions already checked ahead of their place (`x.push(v)` checks `v` first), by position. the next
    /// check of such an expression takes the result instead of checking it again
    pre_checked: HashMap<(usize, usize), TypedExpr>,
    /// the generic struct each instance was made from, by the instance's name
    instance_base: HashMap<String, String>,
    /// the methods and guards of each generic struct (checked once per instance)
    generic_methods: HashMap<String, Vec<Stmt>>,
    /// a generic method of an instance (`Box<int>.map`): the struct's type arguments, fixed
    /// for every call. its own type parameters are inferred per call
    generic_fn_fixed: HashMap<String, Vec<(String, Ty)>>,
    /// instance methods waiting to be checked, with the type parameters they stand for
    pending_methods: Vec<(Stmt, Vec<(String, Ty)>)>,
    /// inside `fn som.x` bodies: the namespace name and the scope depth where its function starts
    namespace_ctx: Option<(String, usize)>,
    /// names of `namespace` declarations of this program
    namespace_names: std::collections::HashSet<String>,
    /// `ns.member` (function or static) -> (exported, file that declares it)
    member_visibility: HashMap<String, (bool, Option<String>)>,
    /// `#> strict` (set for the whole program. only the entry file has directives)
    strict: bool,
    errors: Vec<TypeError>,
    /// how many while/for-in loops we're nested inside right now.
    /// used to reject break/continue outside a loop. saved and restored
    /// around function bodies, so a loop outside can never
    /// "leak" into a function declared inside it (moot today, since
    /// v1.0 has no nested functions, but this keeps the check
    /// correct if that ever changes. future-proofing, baby.
    loop_depth: usize,
    /// names of functions whose return type inference (collect_function_
    /// signatures, pass B) failed because their own returns disagreed.
    /// check_all_paths_return skips its normal return-type comparison
    /// for these. the real problem was already reported as
    /// CannotInferReturnType, and comparing bodies to the Void
    /// placeholder infer_return_type falls back to would just make
    /// confusing, redundant ReturnTypeMismatch noise on top. nobody needs that.
    uninferrable_functions: std::collections::HashSet<String>,
    /// `Type.name` functions declared at top level with no `me`: associated functions
    associated: std::collections::HashSet<String>,
    /// enum matches with no `else` that name every variant, keyed by their
    /// position. they always end in one of their arms, so the return-path
    /// check can count them as returning. trust the enum.
    exhaustive_matches: std::collections::HashSet<(Option<String>, usize, usize)>,
    /// declared/inferred return type of the function whose body is being
    /// checked RIGHT NOW (`None` at the root, outside any function).
    /// `Stmt::Return` compares against this in the same pass that checks
    /// the returned expression. a second walk just to compare types
    /// would re-run `check_expr` and re-print every error inside. no thanks.
    current_return: Option<Ty>,
    /// lambdas whose bodies are being checked, outermost first
    lambdas: Vec<LambdaFrame>,
    /// the native objects of the libraries this program installs: struct name -> (module, object).
    /// their fields and methods are lowered to calls of the module's functions (see `lower`)
    native_objects: HashMap<String, (&'static str, &'static spg_libs::NativeObject)>,
}

/// the native objects of the installed libraries, by struct name
fn native_objects_of(natives: &[String]) -> HashMap<String, (&'static str, &'static spg_libs::NativeObject)> {
    let mut out = HashMap::new();
    for name in natives {
        let Some(module) = spg_libs::module(name) else { continue };
        for object in module.objects {
            out.insert(object.name.to_string(), (module.name, object));
        }
    }
    out
}

pub fn type_check(program: p::Program) -> Result<TypedProgram, Vec<TypeError>> {
    type_check_with(program, false)
}

/// `strict` is the file's `#> strict`. it only HARDENS the rules (hidden names and
/// dead code become errors). the language accepted is the same
pub fn type_check_with(program: p::Program, strict: bool) -> Result<TypedProgram, Vec<TypeError>> {
    ENTRY_FILE.with(|e| *e.borrow_mut() = program.entry.clone());
    GENERIC_BASES.with(|b| b.borrow_mut().clear());
    INSTANCE_ARGS.with(|m| m.borrow_mut().clear());
    GENERIC_REQUESTS.with(|r| r.borrow_mut().clear());
    GENERIC_FAILED.with(|f| f.borrow_mut().clear());
    let native_objects = native_objects_of(&program.natives);
    // generic functions leave the program here: they are instantiated at their calls
    let mut generic_fns = HashMap::new();
    let mut generic_methods: HashMap<String, Vec<Stmt>> = HashMap::new();
    let generic_struct_names: std::collections::HashSet<String> = program
        .stmts
        .iter()
        .filter_map(|s| match s {
            p::Stmt::StructDecl { name, type_params, .. } if !type_params.is_empty() => Some(name.clone()),
            _ => None,
        })
        .collect();
    let kept: Vec<Stmt> = program.stmts.into_iter().filter(|s| {
        if let p::Stmt::FunctionDecl { name, type_params, .. } = s {
            if let Some((base, _)) = name.split_once('.') {
                if generic_struct_names.contains(base) {
                    generic_methods.entry(base.to_string()).or_default().push(s.clone());
                    return false;
                }
            }
            if !type_params.is_empty() {
                generic_fns.insert(name.clone(), s.clone());
                return false;
            }
        }
        true
    }).collect();
    let program = p::Program { stmts: kept, ..program };
    KNOWN_TYPES.with(|k| {
        let mut k = k.borrow_mut();
        k.clear();
        for stmt in &program.stmts {
            match stmt {
                p::Stmt::StructDecl { name, .. } | p::Stmt::EnumDecl { name, .. } => {
                    k.insert(name.clone());
                }
                _ => {}
            }
        }
    });
    UNKNOWN_NAMES.with(|u| u.borrow_mut().clear());
    CURRENT_POS.with(|c| *c.borrow_mut() = None);
    let mut checker = Checker {
        native_objects,
        arg_spots: Vec::new(),
        builtin_spots: Vec::new(),
        generic_fns,
        generic_instances: std::collections::HashSet::new(),
        pending_instances: Vec::new(),
        instantiating: Vec::new(),
        emitted: std::collections::HashSet::new(),
        functions: HashMap::new(),
        value_methods: HashMap::new(),
        struct_defs: HashMap::new(),
        struct_files: HashMap::new(),
        guarded_structs: std::collections::HashSet::new(),
        guard_literals: std::collections::HashSet::new(),
        guard_body_of: None,
        guard_snapshots: HashMap::new(),
        enum_defs: HashMap::new(),
        enum_value_tys: HashMap::new(),
        enum_fields: HashMap::new(),
        decl_positions: HashMap::new(),
        reported_uninhabited: std::collections::HashSet::new(),
        scopes: vec![HashMap::new()],
        in_nested_fn: false,
        captured_names: std::collections::HashSet::new(),
        current_owner: "main".to_string(),
        nested_names: std::collections::HashSet::new(),
        nested_declared: std::collections::HashSet::new(),
        nested_stack: Vec::new(),
        nested_captures: HashMap::new(),
        nested_generics: std::collections::HashSet::new(),
        nested_visible: HashMap::new(),
        pending_calls: HashMap::new(),
        lifted: Vec::new(),
        generic_struct_decls: HashMap::new(),
        generic_enum_decls: HashMap::new(),
        explicit_type_args: HashMap::new(),
        pre_checked: HashMap::new(),
        instance_base: HashMap::new(),
        generic_methods,
        generic_fn_fixed: HashMap::new(),
        pending_methods: Vec::new(),
        namespace_ctx: None,
        namespace_names: std::collections::HashSet::new(),
        member_visibility: HashMap::new(),
        errors: Vec::new(),
        loop_depth: 0,
        uninferrable_functions: std::collections::HashSet::new(),
        associated: std::collections::HashSet::new(),
        exhaustive_matches: std::collections::HashSet::new(),
        current_return: None,
        lambdas: Vec::new(),
        strict,
    };

    checker.collect_struct_signatures(&program.stmts);
    checker.collect_function_signatures(&program.stmts);

    let mut typed_stmts = Vec::new();
    let mut locs = Vec::new();
    let mut last_loc = SrcLoc::default();
    for stmt in &program.stmts {
        let loc = stmt_loc(stmt, &last_loc);
        last_loc = loc.clone();
        if let Some(typed) = checker.check_stmt(stmt) {
            typed_stmts.push(typed);
            locs.push(loc);
        }
    }
    // every type name that was not known, once per place it was written
    let unknown = UNKNOWN_NAMES.with(|u| std::mem::take(&mut *u.borrow_mut()));
    // reported once per name, at its first spot (the declaration, which is collected first): a typo
    // is one mistake, however many times it is used
    let mut reported = std::collections::HashSet::new();
    for (name, pos) in unknown {
        if reported.insert(name.clone()) {
            let suggestion = closest_type_name(&name);
            checker.errors.push(TypeError::UnknownType { name, suggestion, pos });
        }
    }

    // generics are checked where they are called; those with a finite bound are also checked for
    // every type the bound allows, so a body error shows even without a call
    checker.check_bounded_generics();
    loop {
        checker.settle_generic_methods();
        let batch = std::mem::take(&mut checker.pending_instances);
        if batch.is_empty() && checker.pending_methods.is_empty() {
            break;
        }
        for (mut typed, loc) in batch {
            if let TypedStmt::FunctionDecl { name, captures, .. } = &mut typed {
                *captures = checker.nested_captures.get(name.as_str()).cloned().unwrap_or_default();
            }
            typed_stmts.push(typed);
            locs.push(loc);
        }
    }

    // an empty `let x = []` at the top level, never filled: its element type is unknown
    let root = checker.scopes.first().cloned().unwrap_or_default();
    checker.report_pending(&root);

    // a guard must not reach a write to its own struct (only when the rest is fine)
    if checker.errors.is_empty() {
        let mut positions = HashMap::new();
        for stmt in &program.stmts {
            if let p::Stmt::FunctionDecl { name, pos, .. } = stmt {
                if name.ends_with(".__guard") {
                    positions.insert(name.clone(), pos.clone());
                }
            }
        }
        let reentry = crate::guard_reentry::check(&typed_stmts, &positions);
        checker.errors.extend(reentry);
    }


    if checker.errors.is_empty() {
        let mut stmts = typed_stmts;
        let mut locs = locs;
        for mut stmt in std::mem::take(&mut checker.lifted) {
            if let TypedStmt::FunctionDecl { name, captures, .. } = &mut stmt {
                *captures = checker.nested_captures.get(name.as_str()).cloned().unwrap_or_default();
            }
            stmts.push(stmt);
            locs.push(SrcLoc::default());
        }
        Ok(TypedProgram { stmts, locs, captured: checker.captured_names.clone() })
    } else {
        Err(checker.errors)
    }
}

impl Checker {
    // setup: register every function's signature before checking
    // bodies, so forward calls (fn A calls fn B declared below it)
    // resolve correctly. the way it should be.

    fn collect_struct_signatures(&mut self, stmts: &[Stmt]) {
        // the generic names come first: a struct field may use one of them before its declaration
        for stmt in stmts {
            if let Stmt::StructDecl { name, type_params, .. } = stmt {
                if !type_params.is_empty() {
                    self.generic_struct_decls.insert(name.clone(), stmt.clone());
                    GENERIC_BASES.with(|b| b.borrow_mut().insert(name.clone()));
                }
            }
            if let Stmt::EnumDecl { name, type_params, .. } = stmt {
                if !type_params.is_empty() {
                    self.generic_enum_decls.insert(name.clone(), stmt.clone());
                    GENERIC_BASES.with(|b| b.borrow_mut().insert(name.clone()));
                }
            }
        }
        // structs have no inference to do (every field is always
        // explicitly typed, like a function param). one pass is
        // enough, unlike collect_function_signatures's two-pass dance
        // for return-type inference. order among structs doesn't matter
        // for the same reason `array<T>` doesn't care
        // about declaration order: field types are just *names* here
        // (Ty::Named) until something actually builds or reads a
        // field, and by then every struct is already registered.
        for stmt in stmts {
            set_pos_for(stmt);
            match stmt {
                // (a struct and an enum with the same name never get here. the
                // module resolver already yells about duplicate names)
                // a generic struct is registered per instance, when it is used
                Stmt::StructDecl { type_params, .. } if !type_params.is_empty() => {}
                Stmt::StructDecl { name, fields, guarded, namespace, snapshot, pos, .. } => {
                    self.decl_positions.insert(name.clone(), pos.clone());
                    if !*namespace {
                        // a namespace is not a struct: its members are checked as namespace members
                        self.struct_files.insert(name.clone(), pos.file.clone());
                    }
                    for field in fields.iter() {
                        let _ = resolve_type_expr(&field.type_ann);
                    }
                    self.struct_defs.insert(name.clone(), fields.clone());
                    if *guarded {
                        self.guard_snapshots.insert(name.clone(), snapshot.clone());
                    }
                    if *namespace {
                        self.namespace_names.insert(name.clone());
                    }
                    if *guarded {
                        self.guarded_structs.insert(name.clone());
                    }
                }
                // a generic enum is not an enum until it is used at some arguments (see `make_enum_instance`)
                Stmt::EnumDecl { type_params, .. } if !type_params.is_empty() => {}
                Stmt::EnumDecl { name, variants, values, fields, pos, .. } => {
                    self.decl_positions.insert(name.clone(), pos.clone());
                    self.enum_defs.insert(name.clone(), variants.clone());
                    self.enum_fields.insert(name.clone(), fields.iter().map(|fs| fs.iter().map(resolve_type_expr).collect()).collect());
                    let value_ty = match values.first() {
                        Some(spg_parser::ast::EnumValue::Float(_)) => Ty::Float,
                        Some(spg_parser::ast::EnumValue::Str(_)) => Ty::String,
                        Some(spg_parser::ast::EnumValue::Bool(_)) => Ty::Bool,
                        _ => Ty::Int,
                    };
                    self.enum_value_tys.insert(name.clone(), value_ty);
                }
                _ => {}
            }
        }
        self.report_uninhabited(None);
    }

    /// the checks on the types themselves: a type with no finite value is an error where it is declared
    /// (or, for a generic instance, where it is used). the rule is a least fixed point: a struct is buildable
    /// when all its fields are, an enum when one of its variants is. see `inhabited_types`
    fn report_uninhabited(&mut self, at: Option<p::Pos>) {
        let inhabited = self.inhabited_types();
        let mut names: Vec<String> = self
            .struct_defs
            .keys()
            .chain(self.enum_fields.keys())
            .filter(|n| !self.namespace_names.contains(*n) && !inhabited.contains(*n) && !self.reported_uninhabited.contains(*n))
            .cloned()
            .collect();
        names.sort();
        names.dedup();
        for name in names {
            let why = self.uninhabited_reason(&name, &inhabited);
            // a declared type is reported where it is declared; an instance where it is used
            let pos = if self.instance_base.contains_key(&name) {
                match &at {
                    Some(pos) => pos.clone(),
                    None => continue,
                }
            } else {
                match self.decl_positions.get(&name) {
                    Some(pos) => pos.clone(),
                    None => continue,
                }
            };
            self.reported_uninhabited.insert(name.clone());
            self.errors.push(TypeError::UninhabitedType { name: spg_parser::ast::display_name(&name).to_string(), why, pos });
        }
    }

    /// the set of struct and enum types that have a finite value (least fixed point, from the empty set)
    fn inhabited_types(&self) -> std::collections::HashSet<String> {
        let mut inhabited = std::collections::HashSet::new();
        loop {
            let mut grew = false;
            for (name, fields) in &self.struct_defs {
                if self.namespace_names.contains(name) || inhabited.contains(name) {
                    continue;
                }
                if fields.iter().all(|f| self.ty_inhabited(&resolve_type_expr(&f.type_ann), &inhabited)) {
                    inhabited.insert(name.clone());
                    grew = true;
                }
            }
            for (name, variants) in &self.enum_fields {
                if inhabited.contains(name) {
                    continue;
                }
                if variants.iter().any(|fields| fields.iter().all(|t| self.ty_inhabited(t, &inhabited))) {
                    inhabited.insert(name.clone());
                    grew = true;
                }
            }
            if !grew {
                return inhabited;
            }
        }
    }

    /// whether a value of `ty` can be built, given the struct and enum types already known to be buildable.
    /// primitives, arrays, maps, optionals, functions and tasks always can: an empty array, `none`, a function
    /// whose body only throws, a task that fails are all values. a union can when one member can
    fn ty_inhabited(&self, ty: &Ty, inhabited: &std::collections::HashSet<String>) -> bool {
        match ty {
            Ty::Named(n) if self.struct_defs.contains_key(n) && !self.namespace_names.contains(n) => inhabited.contains(n),
            Ty::Named(n) if self.enum_fields.contains_key(n) => inhabited.contains(n),
            Ty::Union(members) => members.iter().any(|m| self.ty_inhabited(m, inhabited)),
            Ty::Tuple(items) => items.iter().all(|t| self.ty_inhabited(t, inhabited)),
            // names the checker does not know are reported by the checker that meets them, not here
            _ => true,
        }
    }

    /// the reason a type has no finite value, for its diagnostic: the first field that cannot be built,
    /// or the statement that no variant can be built without the enum itself
    fn uninhabited_reason(&self, name: &str, inhabited: &std::collections::HashSet<String>) -> String {
        if let Some(fields) = self.struct_defs.get(name) {
            if let Some(field) = fields.iter().find(|f| !self.ty_inhabited(&resolve_type_expr(&f.type_ann), inhabited)) {
                let ty = resolve_type_expr(&field.type_ann);
                return format!("its field '{}' has type '{}', and no value of '{}' can be built", field.name, ty, ty);
            }
        }
        format!("every variant needs a value of '{}', and none can be built first", spg_parser::ast::display_name(name))
    }

    /// true when `ty` is the type of an enum's values
    fn is_enum_ty(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Named(n) if self.enum_defs.contains_key(n))
    }

    /// the types an enum field can have in this version: int, float, bool, string, a struct, or an array of those
    fn payload_ok(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Int | Ty::Float | Ty::Bool | Ty::String => true,
            // the sized numbers: a variant field keeps its value's range and its u64 / f32 text (see EnumDecl)
            Ty::I8 | Ty::I16 | Ty::I32 | Ty::U8 | Ty::U16 | Ty::U32 | Ty::U64 | Ty::F32 => true,
            Ty::Array(inner) => self.payload_ok(inner),
            // stage 2: an optional and a map (keyed by a unit value) are containers too, and an enum
            // can be a field (recursion). the inhabitation check (report_uninhabited) decides whether a
            // recursive field can ever be built
            Ty::Optional(inner) => self.payload_ok(inner),
            Ty::Map(key, value) => self.map_key_ok(key) && self.payload_ok(value),
            Ty::Named(n) => {
                (self.struct_defs.contains_key(n) && !self.namespace_names.contains(n)) || self.enum_fields.contains_key(n)
            }
            _ => false,
        }
    }

    /// why a field type is not allowed, if it is not: a map with a bad key is reported as its key (VariantMapKey),
    /// other bad types as the type itself (VariantFieldType). containers are looked into, so the error names
    /// the innermost part that is wrong
    fn field_error(&self, enum_name: &str, variant: &str, ty: &Ty, pos: &p::Pos) -> Option<TypeError> {
        match ty {
            Ty::Map(key, value) => {
                if !self.map_key_ok(key) {
                    return Some(TypeError::VariantMapKey {
                        enum_name: enum_name.to_string(),
                        variant: variant.to_string(),
                        found: (**key).clone(),
                        pos: pos.clone(),
                    });
                }
                self.field_error(enum_name, variant, value, pos)
            }
            Ty::Array(inner) | Ty::Optional(inner) => self.field_error(enum_name, variant, inner, pos),
            _ if self.payload_ok(ty) => None,
            _ => Some(TypeError::VariantFieldType {
                enum_name: enum_name.to_string(),
                variant: variant.to_string(),
                found: ty.clone(),
                pos: pos.clone(),
            }),
        }
    }

    /// whether a value of `ty` can hold a function: the type is one, or one is reachable through a container,
    /// an optional, a union, a struct's fields or an enum's variant fields. the search keeps the names it has
    /// visited, so a recursive type ends (the first visit decides; a function reached elsewhere is still found)
    fn contains_function(&self, ty: &Ty, visiting: &mut std::collections::HashSet<String>) -> bool {
        match ty {
            Ty::Function { .. } => true,
            Ty::Array(inner) | Ty::Optional(inner) | Ty::Task(inner) => self.contains_function(inner, visiting),
            Ty::Map(key, value) => self.contains_function(key, visiting) || self.contains_function(value, visiting),
            Ty::Union(members) => members.iter().any(|m| self.contains_function(m, visiting)),
            Ty::Tuple(items) => items.iter().any(|t| self.contains_function(t, visiting)),
            Ty::Named(n) => {
                if !visiting.insert(n.clone()) {
                    return false;
                }
                if let Some(fields) = self.struct_defs.get(n).filter(|_| !self.namespace_names.contains(n)) {
                    let tys: Vec<Ty> = fields.iter().map(|f| resolve_type_expr(&f.type_ann)).collect();
                    return tys.iter().any(|t| self.contains_function(t, visiting));
                }
                if let Some(variants) = self.enum_fields.get(n) {
                    let tys: Vec<Ty> = variants.iter().flatten().cloned().collect();
                    return tys.iter().any(|t| self.contains_function(t, visiting));
                }
                false
            }
            _ => false,
        }
    }

    /// the key types a map accepts (see `valid_map_key`), for a map inside an enum field: int, string, bool,
    /// or an enum without fields
    fn map_key_ok(&self, key: &Ty) -> bool {
        match key {
            Ty::Int | Ty::String | Ty::Bool => true,
            Ty::Named(n) => self.enum_fields.contains_key(n) && !self.enum_has_payload(n),
            _ => false,
        }
    }

    /// true when some variant of the enum has fields (its values are then not unit values)
    fn enum_has_payload(&self, name: &str) -> bool {
        self.enum_fields.get(name).is_some_and(|variants| variants.iter().any(|f| !f.is_empty()))
    }

    /// `Enum.Variant` as a callee or a pattern head: the enum and the variant's index
    fn variant_callee(&self, callee: &Expr) -> Option<(String, usize)> {
        if let Expr::Field { object, field, .. } = callee {
            if let Expr::Ident(n, _) = object.as_ref() {
                let variants = self.enum_named(n)?;
                let index = variants.iter().position(|v| v == field)?;
                return Some((n.clone(), index));
            }
        }
        None
    }

    /// `Shape.Circle(2.0)`: builds a variant with fields. one value per field, each of its type
    fn check_variant_lit(&mut self, enum_name: &str, index: usize, args: &[Expr], pos: &p::Pos) -> Option<TypedExpr> {
        let variant = self.enum_named(enum_name)?.get(index)?.clone();
        let field_tys = self.enum_fields.get(enum_name).and_then(|v| v.get(index)).cloned().unwrap_or_default();
        if args.len() != field_tys.len() {
            self.errors.push(TypeError::VariantArity {
                enum_name: enum_name.to_string(),
                variant,
                expected: field_tys.len(),
                found: args.len(),
                pos: pos.clone(),
            });
            return None;
        }
        let mut typed_args = Vec::new();
        for (i, (arg, ty)) in args.iter().zip(field_tys.iter()).enumerate() {
            let typed = self.check_expr_expecting(arg, Some(ty))?;
            // the same rule as a function argument: an optional field takes its inner type or none
            if !ty.accepts(typed.ty()) {
                self.errors.push(TypeError::ArgTypeMismatch {
                    function_name: format!("{}.{}", enum_name, variant),
                    param_index: i,
                    expected: ty.clone(),
                    found: typed.ty().clone(),
                    pos: pos.clone(),
                });
                return None;
            }
            typed_args.push(typed);
        }
        Some(TypedExpr::VariantLit { name: enum_name.to_string(), index, args: typed_args, ty: Ty::Named(enum_name.to_string()) })
    }

    /// `name` read as an enum. only when no variable/param of that name
    /// is in scope (a local with the enum's name shadows it, like any name)
    fn enum_named(&self, name: &str) -> Option<&Vec<String>> {
        if self.lookup(name).is_some() {
            return None;
        }
        self.enum_defs.get(name)
    }

    fn collect_function_signatures(&mut self, stmts: &[Stmt]) {
        // associated functions: `function Type.name(...)` with no `me`. the type must be a
        // struct of this program; the names are remembered so calls can be told apart
        for stmt in stmts {
            set_pos_for(stmt);
            // a namespace's member (function or static) remembers whether it is exported, and where
            match stmt {
                Stmt::FunctionDecl { name, exported, pos, .. } if name.contains('.') => {
                    self.member_visibility.insert(name.clone(), (*exported, pos.file.clone()));
                }
                Stmt::Let { name, exported, pos, .. } | Stmt::Const { name, exported, pos, .. } if name.contains('.') => {
                    self.member_visibility.insert(name.clone(), (*exported, pos.file.clone()));
                }
                _ => {}
            }
            if let Stmt::FunctionDecl { name, params, pos, exported, .. } = stmt {
                // a module-tagged name (`main#9e60::string.nice`) is the same method as `string.nice`
                let shown = spg_parser::ast::display_name(name);
                if let Some((type_name, member)) = shown.split_once('.') {
                    // the struct is registered under its MANGLED name (`arith#e5fe::arith`, after an
                    // install), so the owner is the full name minus `.member`. the bare `type_name`
                    // (`arith`) only exists in the entry file, where the two are the same
                    let full_type = &name[..name.len() - member.len() - 1];
                    // `string.name`, desugared from `string::methods.add(fn name(...))`: `me` is always its
                    // first parameter, so it is a plain function, not an associated one
                    if let Some(value_ty) = value_type_of(type_name) {
                        // a name that a builtin of its namespace already has (`@math.max`, `@string.join`)
                        // is a clash too: `@math.max(x)` must mean one thing for every type
                        let ns_builtin = value_method_namespace(type_name).map_or(false, |ns| {
                            builtin_signatures().contains_key(&format!("@{}.{}", ns, member))
                        });
                        if member == "string" || member == "int" || member == "float" || member == "copy"
                            || method_namespace(&value_ty, member).is_some() || ns_builtin
                        {
                            self.errors.push(TypeError::ValueMethodClash {
                                type_name: type_name.to_string(),
                                name: member.to_string(),
                                pos: pos.clone(),
                            });
                        } else {
                            // two declarations clash when one of them is exported (seen everywhere)
                            // or both live in the same file. a private method of another module is no clash
                            let key = format!("{}.{}", type_name, member);
                            let clash = self.value_methods.get(&key).map_or(false, |es| {
                                es.iter().any(|e| e.exported || *exported || e.file == pos.file)
                            });
                            if clash {
                                self.errors.push(TypeError::ValueMethodDuplicate {
                                    type_name: type_name.to_string(),
                                    name: member.to_string(),
                                    pos: pos.clone(),
                                });
                            }
                            let seq = self.value_methods.values().map(|v| v.len()).sum();
                            self.value_methods.entry(key).or_default().push(ValueMethod {
                                internal: name.clone(),
                                exported: *exported,
                                file: pos.file.clone(),
                                seq,
                            });
                        }
                        continue;
                    }
                    let is_method = params.first().map_or(false, |p| p.name == "me");
                    if !is_method {
                        if !self.is_type_name(full_type) {
                            self.errors.push(TypeError::AssociatedOnUnknownType {
                                type_name: type_name.to_string(),
                                name: name.clone(),
                                pos: pos.clone(),
                            });
                        } else if self.enum_defs.get(full_type).map_or(false, |vs| vs.iter().any(|v| v == member_of(name))) {
                            self.errors.push(TypeError::AssociatedNameIsVariant {
                                type_name: type_name.to_string(),
                                name: member_of(name).to_string(),
                                pos: pos.clone(),
                            });
                        }
                        self.associated.insert(name.clone());
                    }
                }
            }
        }

        // pass A: register every function that HAS an explicit `-> Type`
        // first, so inference for the un-annotated ones (pass B) can see
        // every explicitly typed function, not just the ones declared
        // earlier in the file. matches the "forward calls work" promise.
        // explicit signatures already had. consistency, friend.
        for stmt in stmts {
            // the return type's unknown names are reported at this declaration, not at whatever
            // statement was checked last
            set_pos_for(stmt);
            if let Stmt::FunctionDecl { name, params, return_type: Some(rt), .. } = stmt {
                self.functions.insert(
                    name.clone(),
                    FunctionSig { params: params.clone(), return_type: resolve_type_expr(rt) },
                );
            }
        }

        // pass B: infer the rest by scanning each one's own returns.
        // order among un-annotated functions doesn't matter
        // UNLESS two of them call each other, and neither has a type.
        // that mutual case isn't supported. (most languages say the same.)
        // the fix is on you: annotate one of the two. sorry.
        // have); the fix from the caller's side is just to annotate one
        for stmt in stmts {
            if let Stmt::FunctionDecl { name, params, return_type: None, body, pos, .. } = stmt {
                let inferred = self.infer_return_type(name, params, body, pos);
                self.functions.insert(name.clone(), FunctionSig { params: params.clone(), return_type: inferred });
            }
        }
    }

    /// figures out a function's return type by scanning its body for
    /// `return` statements, WITHOUT emitting its own errors.
    /// it snapshots and restores `self.errors` around the scan, so any
    /// errors check_expr throws while inferring get discarded. the real
    /// check_stmt pass over the body (which runs after) is
    /// the one that actually shows real errors to the user. params ARE
    /// declared for real in this temp scope (not left undefined),
    /// since something like `return x + 1` needs `x`'s real type to
    /// infer anything useful. a placeholder type here could easily
    /// give a wrong return type, not just a wrong error. nasty.
    ///
    /// no `return` anywhere -> Void (like a function that only
    /// falls off the end). all `return`s agree -> that type.
    /// they disagree -> CannotInferReturnType. Void is the placeholder,
    /// so the rest of typechecking has *something* to chew on instead of
    /// panicking. the real error is what the user sees. this placeholder
    /// never reaches a successful Ok result. never. promise.
    fn infer_return_type(&mut self, name: &str, params: &[p::Param], body: &p::Block, pos: &p::Pos) -> Ty {
        // errors of this probe pass get thrown away. the real pass reports them.
        let saved_errors = std::mem::take(&mut self.errors);
        self.push_scope();
        for param in params {
            self.declare(&param.name, resolve_type_expr(&param.type_ann), true, pos);
        }

        let mut found: Vec<Ty> = Vec::new();
        self.collect_return_types_in_stmts(&body.stmts, &mut found);
        self.errors = saved_errors;

        self.pop_scope();

        if found.is_empty() {
            return Ty::Void;
        }
        let first = found[0].clone();
        if found.iter().all(|t| *t == first) {
            first
        } else {
            self.errors.push(TypeError::CannotInferReturnType {
                function_name: name.to_string(),
                found_types: found,
                pos: pos.clone(),
            });
            self.uninferrable_functions.insert(name.to_string());
            Ty::Void
        }
    }

    /// walks the body COLLECTING the type of every `return` it finds.
    /// only used during return-type inference, before there's an
    /// expected type to compare to. (the real comparison happens in
    /// `check_stmt`'s `Stmt::Return` arm, in the same pass that checks
    /// the returned expression.) efficient, unlike my life choices.
    fn collect_return_types_in_stmts(&mut self, stmts: &[Stmt], found: &mut Vec<Ty>) {
        for stmt in stmts {
            match stmt {
                Stmt::Return { value, .. } => {
                    let ty = match value {
                        Some(expr) => self.infer_expr_ty(expr),
                        None => Ty::Void,
                    };
                    found.push(ty);
                }
                Stmt::IfStmt { then_branch, else_branch, .. } => {
                    self.collect_return_types_in_stmts(&then_branch.stmts, found);
                    if let Some(eb) = else_branch {
                        self.collect_return_types_in_stmts(&eb.stmts, found);
                    }
                }
                Stmt::While { body, .. } => self.collect_return_types_in_stmts(&body.stmts, found),
                Stmt::DoWhile { body, .. } => self.collect_return_types_in_stmts(&body.stmts, found),
                Stmt::Match { arms, else_branch, .. } => {
                    for arm in arms {
                        self.collect_return_types_in_stmts(&arm.body.stmts, found);
                    }
                    if let Some(eb) = else_branch {
                        self.collect_return_types_in_stmts(&eb.stmts, found);
                    }
                }
                Stmt::ForIn { body, .. } => self.collect_return_types_in_stmts(&body.stmts, found),
                Stmt::ForRange { body, .. } => self.collect_return_types_in_stmts(&body.stmts, found),
                Stmt::Try { try_block, catch_block, .. } => {
                    self.collect_return_types_in_stmts(&try_block.stmts, found);
                    self.collect_return_types_in_stmts(&catch_block.stmts, found);
                }
                _ => {}
            }
        }
    }

    // scope helpers (the boring glue)

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        if let Some(scope) = self.scopes.pop() {
            self.report_pending(&scope);
        }
    }

    /// an empty `let x = []` that no value was pushed into by the end of its scope: its element type is unknown
    fn report_pending(&mut self, scope: &HashMap<String, VarInfo>) {
        let mut found: Vec<(String, p::Pos)> = scope
            .iter()
            .filter_map(|(name, info)| info.pending.clone().map(|pos| (name.clone(), pos)))
            .collect();
        found.sort_by_key(|(_, pos)| (pos.line, pos.col));
        for (name, pos) in found {
            self.errors.push(TypeError::ArrayElemUnknown { name, pos });
        }
    }

    /// the empty array `name` (declared without a type) is pending: its element type is not known yet
    fn is_pending_array(&self, expr: &p::Expr) -> bool {
        matches!(expr, p::Expr::Ident(name, _) if self.lookup_var(name).is_some_and(|info| info.pending.is_some()))
    }

    /// gives the element type to the pending array `name`, the first time a value goes into it
    fn fix_pending_elem(&mut self, name: &str, elem: Ty) {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(info) = scope.get_mut(name) {
                if info.pending.is_some() {
                    info.ty = Ty::Array(Box::new(elem));
                    info.pending = None;
                }
                return;
            }
        }
    }

    fn declare(&mut self, name: &str, ty: Ty, mutable: bool, pos: &p::Pos) {
        // `#> strict`: a name can't hide one from an outer scope (names that
        // start with `_`, compiler-made names and a method's implicit `me` are exempt)
        if self.strict && name != "me" && name.chars().next().is_some_and(|c| c.is_alphabetic()) {
            let outer = &self.scopes[..self.scopes.len() - 1];
            if outer.iter().any(|scope| scope.contains_key(name)) {
                self.errors.push(TypeError::ShadowedDeclaration { name: name.to_string(), pos: pos.clone() });
            }
        }
        let current = self.scopes.last_mut().expect("at least one scope always active");
        if current.contains_key(name) {
            self.errors.push(TypeError::DuplicateDeclaration {
                name: name.to_string(),
                pos: pos.clone(),
            });
            return;
        }
        current.insert(name.to_string(), VarInfo { ty, mutable, assigned: false, origin: None, narrowed_from: None, pending: None });
    }

    /// the visible variable closest to a misspelled name (for "did you mean")
    fn closest_variable(&self, name: &str) -> Option<String> {
        let names = self.scopes.iter().flat_map(|scope| scope.keys());
        crate::error::closest_name(name, names)
    }

    /// the declared function closest to a misspelled name. a dotted name (`string.lenn`) is looked up among
    /// the members of its builtin namespace instead
    fn closest_function(&self, name: &str) -> Option<String> {
        if let Some((ns, member)) = name.split_once('.') {
            // the name may come with its `@` (`@string.lenn`): the namespace is written without it
            let ns = ns.trim_start_matches('@');
            return crate::error::closest_in(member, crate::builtins::builtin_member_names(ns).iter())
                .map(|m| format!("{}.{}", ns, m));
        }
        crate::error::closest_name(name, self.functions.keys())
    }

    fn lookup(&self, name: &str) -> Option<&Ty> {
        for scope in self.scopes.iter().rev() {
            if let Some(info) = scope.get(name) {
                return Some(&info.ty);
            }
        }
        None
    }

    /// a read of `name` as an expression. a local of an enclosing function, seen
    /// from inside a lambda, becomes a capture of every lambda it crosses (so the
    /// nested ones pass it along). globals (root scope) are never captured. they're global.
    fn resolve_name(&mut self, name: &str) -> Option<Ty> {
        let ty = self.register_capture(name)?;
        Some(ty)
    }

    /// makes a local of an enclosing function, used inside a lambda, a capture of every
    /// lambda it crosses. returns its type (None when `name` is not a local at all).
    /// reads and writes both go through here: a captured variable is shared, not copied
    fn register_capture(&mut self, name: &str) -> Option<Ty> {
        let (scope, ty) = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, scope)| scope.get(name).map(|info| (info.origin.unwrap_or(i), info.ty.clone())))?;
        if scope >= 1 {
            for frame in self.lambdas.iter_mut() {
                if scope < frame.base && !frame.captures.iter().any(|(n, _)| n == name) {
                    frame.captures.push((name.to_string(), ty.clone()));
                }
            }
            if self.lambdas.iter().any(|frame| scope < frame.base) {
                self.captured_names.insert((self.current_owner.clone(), name.to_string()));
            }
        }
        Some(ty)
    }

    /// same lookup, but returns the full VarInfo. used by Assign, which
    /// (unlike every other read site) also needs to know about mutability
    /// a struct or enum declared in this program: the types that take associated functions
    fn is_type_name(&self, name: &str) -> bool {
        self.struct_defs.contains_key(name) || self.enum_defs.contains_key(name)
    }

    /// `type(x) == "strnig"` (either side): the string literal when it names no type the
    /// language has. the names `type()` can return, plus the structs and enums of this file.
    fn unknown_type_test_name(&self, a: &Expr, b: &Expr) -> Option<String> {
        let lit = if type_test_subject(a).is_some() {
            b
        } else if type_test_subject(b).is_some() {
            a
        } else {
            return None;
        };
        let Expr::StringLit(name, _) = lit else { return None };
        if self.is_known_type_test_name(name) { None } else { Some(name.clone()) }
    }

    /// a name `type()` can return, or a struct or enum of this file: the names a `type()` test accepts
    fn is_known_type_test_name(&self, name: &str) -> bool {
        const TYPE_NAMES: [&str; 17] = [
            "int", "float", "bool", "string", "array", "map", "fn", "task", "none",
            "i8", "i16", "i32", "u8", "u16", "u32", "u64", "f32",
        ];
        TYPE_NAMES.contains(&name) || self.is_type_name(name)
    }

    /// inside a namespace function, a bare name that is not a local means the namespace's own
    /// static (`calls` -> `som.calls`). a local of the same name always wins.
    fn namespace_member(&self, name: &str) -> Option<String> {
        let (ns, depth) = self.namespace_ctx.as_ref()?;
        let local = self.scopes.iter().enumerate().rev().find(|(_, s)| s.contains_key(name)).map(|(i, _)| i);
        if local.map_or(false, |i| i >= *depth) {
            return None;
        }
        let full = format!("{}.{}", ns, name);
        (self.lookup_var(&full).is_some() || self.functions.contains_key(&full)).then_some(full)
    }

    /// `ns.field = ...` where `ns` is a namespace and `field` one of its statics
    fn namespace_write_target(&self, object: &Expr, field: &str) -> Option<String> {
        if let Expr::Ident(ns, _) = object {
            if self.lookup_var(ns).is_none() && self.lookup_var(&format!("{}.{}", ns, field)).is_some() {
                return Some(ns.clone());
            }
        }
        None
    }

    /// a namespace member used from another file must be exported. `Some((namespace, member))` when it is not
    /// the struct is declared in a different file than the code at `pos`
    fn struct_in_other_file(&self, struct_name: &str, pos: &p::Pos) -> bool {
        match self.struct_files.get(struct_name) {
            Some(file) => *file != pos.file,
            None => false,
        }
    }

    /// `Type.method` is declared in another file and is not `public`
    fn struct_method_private(&self, type_name: &str, method: &str, pos: &p::Pos) -> bool {
        matches!(
            self.member_visibility.get(&format!("{}.{}", type_name, method)),
            Some((false, file)) if *file != pos.file
        ) && self.struct_files.contains_key(type_name)
    }

    /// `Type.new` (an associated function) declared in another file without `public`
    fn struct_static_private(&self, full: &str, pos: &p::Pos) -> Option<(String, String)> {
        let (ty, member) = full.rsplit_once('.')?;
        if !self.struct_files.contains_key(ty) {
            return None;
        }
        match self.member_visibility.get(full) {
            Some((false, file)) if *file != pos.file => {
                Some((spg_parser::ast::display_name(ty).to_string(), spg_parser::ast::display_name(member).to_string()))
            }
            _ => None,
        }
    }

    fn namespace_private(&self, full: &str, pos: &p::Pos) -> Option<(String, String)> {
        let (ns, member) = full.rsplit_once('.')?;
        if !self.namespace_names.contains(ns) {
            return None;
        }
        match self.member_visibility.get(full) {
            Some((false, file)) if *file != pos.file => {
                Some((spg_parser::ast::display_name(ns).to_string(), spg_parser::ast::display_name(member).to_string()))
            }
            _ => None,
        }
    }

    /// a name that no scope declares. inside a function lifted out of a block, the usual
    /// cause is a variable of the function around it, which the lifted function can't read
    fn undefined_variable(&mut self, name: &str, pos: &p::Pos) {
        self.errors.push(TypeError::UndefinedVariable { name: name.to_string(), pos: pos.clone(), suggestion: self.closest_variable(name) });
    }

    fn lookup_var(&self, name: &str) -> Option<&VarInfo> {
        for scope in self.scopes.iter().rev() {
            if let Some(info) = scope.get(name) {
                return Some(info);
            }
        }
        None
    }

    /// records `name = ...` on the innermost binding of `name`
    fn mark_assigned(&mut self, name: &str) {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(info) = scope.get_mut(name) {
                info.assigned = true;
                return;
            }
        }
    }

    /// the type of a field path a condition has proved (`n.next` after `n.next != none`), if any
    fn narrowed_path_ty(&self, key: &str) -> Option<Ty> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(key))
            .filter(|info| info.narrowed_from.is_some())
            .map(|info| info.ty.clone())
    }

    /// the type of a path like `n.next.value`, using the facts already proved for its prefixes
    fn path_ty(&self, key: &str) -> Option<Ty> {
        let mut parts = key.split('.');
        let base = parts.next()?;
        let mut ty = self.lookup_var(base)?.ty.clone();
        let mut prefix = base.to_string();
        for field in parts {
            prefix.push('.');
            prefix.push_str(field);
            ty = match self.narrowed_path_ty(&prefix) {
                Some(t) => t,
                None => self.field_ty_quiet(&ty, field)?,
            };
        }
        Some(ty)
    }

    /// a struct field's declared type, without reporting anything (used to look ahead at paths)
    fn field_ty_quiet(&self, ty: &Ty, field: &str) -> Option<Ty> {
        let Ty::Named(name) = ty else { return None };
        self.struct_defs
            .get(name)?
            .iter()
            .find(|p| p.name == field)
            .map(|p| resolve_type_expr(&p.type_ann))
    }

    /// `if (n.next != none)`: inside the scope, `n.next` has the inner type of the optional
    fn narrow_path(&mut self, key: &str) {
        let Some(Ty::Optional(inner)) = self.path_ty(key) else { return };
        let shadow = VarInfo {
            ty: *inner.clone(),
            mutable: false,
            assigned: true,
            origin: None,
            narrowed_from: Some(Ty::Optional(inner)),
            pending: None,
        };
        self.scopes.last_mut().expect("at least one scope always active").insert(key.to_string(), shadow);
    }

    /// forgets the field facts under `under` (the path itself and its fields), or all of them
    fn drop_path_narrowings(&mut self, under: Option<&str>) {
        for scope in self.scopes.iter_mut() {
            scope.retain(|key, info| {
                if info.narrowed_from.is_none() || !key.contains('.') {
                    return true;
                }
                match under {
                    None => false,
                    Some(p) => !(key.as_str() == p || key.starts_with(&format!("{p}."))),
                }
            });
        }
    }

    /// a call that can write to struct fields: a user function, a lambda, or any method
    fn call_may_write(&self, callee: &Expr) -> bool {
        match callee {
            Expr::Ident(name, _) => self.functions.contains_key(name) || self.lookup_var(name).is_some(),
            _ => true,
        }
    }

    /// inside the current scope, `names` (optionals a condition proved aren't
    /// `none`) get their inner type. the entry is a shadow of the real binding
    /// (or replaces it, when both live in this scope). either way, a later
    /// assignment ends it again (`unnarrow`). the narrowing gets forgotten.
    fn narrow(&mut self, names: &[String]) {
        for name in names {
            if name.contains('.') {
                self.narrow_path(name);
                continue;
            }
            let found = self.scopes.iter().enumerate().rev().find_map(|(i, s)| s.get(name).map(|info| (i, info.clone())));
            let Some((scope, info)) = found else { continue };
            let Ty::Optional(inner) = &info.ty else { continue };
            let narrowed = VarInfo {
                ty: inner.as_ref().clone(),
                mutable: info.mutable,
                assigned: info.assigned,
                origin: Some(info.origin.unwrap_or(scope)),
                narrowed_from: Some(info.ty.clone()),
                pending: None,
            };
            self.scopes.last_mut().expect("at least one scope always active").insert(name.clone(), narrowed);
        }
    }

    /// `when (type(x)) { "int" { ... } }`: inside that arm `x` has the member the arm names. the same
    /// shadow `narrow` makes for an optional, for a member of a union. no assignment is needed to undo
    /// it: the arm's scope goes away with the shadow.
    fn narrow_member(&mut self, name: &str, member: Ty) {
        let found = self.scopes.iter().enumerate().rev().find_map(|(i, s)| s.get(name).map(|info| (i, info.clone())));
        let Some((scope, info)) = found else { return };
        let Ty::Union(members) = &info.ty else { return };
        // a member, or a smaller union of members (what a chain of `else`s has left over)
        let fits = match &member {
            Ty::Union(sub) => sub.iter().all(|t| members.contains(t)) && sub.len() < members.len(),
            t => members.contains(t),
        };
        if !fits {
            return;
        }
        let narrowed = VarInfo {
            ty: member,
            mutable: info.mutable,
            assigned: info.assigned,
            origin: Some(info.origin.unwrap_or(scope)),
            narrowed_from: Some(info.ty.clone()),
            pending: None,
        };
        self.scopes.last_mut().expect("at least one scope always active").insert(name.to_string(), narrowed);
    }

    /// applies the facts of `type_facts`, in the current scope. `Not` narrows to the member left
    /// once every excluded member is taken out of the union.
    fn narrow_types(&mut self, facts: &[TypeFact]) {
        for fact in facts {
            match fact {
                TypeFact::Is(name, ty) => self.narrow_member(name, ty.clone()),
                TypeFact::Not(name, _) => {
                    let Some(Ty::Union(members)) = self.resolve_name(name) else { continue };
                    let left: Vec<Ty> = members
                        .iter()
                        .filter(|m| !facts.iter().any(|f| matches!(f, TypeFact::Not(n, t) if n == name && t == *m)))
                        .cloned()
                        .collect();
                    // one member left: the variable is it. several left: the rest of the union, so
                    // the next `else` in the chain still sees what is excluded
                    match left.as_slice() {
                        [only] => self.narrow_member(name, only.clone()),
                        [_, _, ..] if left.len() < members.len() => self.narrow_member(name, Ty::Union(left)),
                        _ => {}
                    }
                }
            }
        }
    }

    /// undoes `narrow` for `name`: the shadow disappears, or the real binding gets
    /// its optional type back. welcome back, `?`.
    fn unnarrow(&mut self, name: &str) {
        let Some(idx) = self.scopes.iter().rposition(|s| s.contains_key(name)) else { return };
        let info = self.scopes[idx].get(name).cloned().expect("found just above");
        let Some(original) = info.narrowed_from else { return };
        if info.origin == Some(idx) {
            let entry = self.scopes[idx].get_mut(name).expect("found just above");
            entry.ty = original;
            entry.narrowed_from = None;
            entry.origin = None;
        } else {
            self.scopes[idx].remove(name);
        }
    }

    /// `left ?? right`
    fn coalesce(&mut self, left: TypedExpr, right: TypedExpr, pos: &p::Pos) -> Option<TypedExpr> {
        let Ty::Optional(inner) = left.ty().clone() else {
            self.errors.push(TypeError::CoalesceNeedsOptional { found: left.ty().clone(), pos: pos.clone() });
            return None;
        };
        let inner = *inner;
        let ty = if inner == *right.ty() {
            inner
        } else if Ty::Optional(Box::new(inner.clone())).accepts(right.ty()) {
            Ty::Optional(Box::new(inner))
        } else {
            self.errors.push(TypeError::InvalidOperandTypes {
                op: "Coalesce".to_string(),
                left: left.ty().clone(),
                right: right.ty().clone(),
                pos: pos.clone(),
            });
            return None;
        };
        Some(TypedExpr::Coalesce { left: Box::new(left), right: Box::new(right), ty })
    }

    /// a call to a builtin (`@string.len(s)`, `print(...)`, ...) whose args
    /// are already checked. `name` must be in the builtin table (callers test
    /// `builtin_signatures().contains_key(..)` first). check before you call.
    ///
    /// builtins get checked against a separate table, so their params can use
    /// `Ty::Any`/`Ty::AnyArray`/`Ty::AnyMap` without messing up FunctionSig. a
    /// name can have several overloads. the first whose arity and arg
    /// types both match wins. simple rule, no drama.
    /// a builtin call. `@math` functions take f32 too: an f32 argument goes in as the float it is (exact),
    /// the function runs in f64, and a float result comes back rounded to f32. one rounding, at the end,
    /// so the result is the f32 nearest to the f64 result
    fn check_builtin_call(&mut self, name: String, typed_args: Vec<TypedExpr>, pos: &p::Pos) -> Option<TypedExpr> {
        // `type(x)` on a variable of a sized int or an f32 gives its type name (`u8`), not the runtime kind (`int`)
        if name == "type" && typed_args.len() == 1 {
            if let TypedExpr::Ident { ty, .. } = &typed_args[0] {
                if ty.sized_bounds().is_some() || *ty == Ty::F32 {
                    return Some(TypedExpr::StringLit(ty.to_string()));
                }
            }
        }
        // `@into.T(literal)` without `w`: a literal that does not fit T is an error here, at compile time.
        // the `w` names wrap, so they take any literal
        // `@into.T(text)` for a sized T: the text is parsed as an int (@into.int), then converted as an int is
        let typed_args: Vec<TypedExpr> = match (into_sized_name(&name), typed_args.as_slice()) {
            (true, [arg]) if arg.ty() == &Ty::String => vec![TypedExpr::Call { pos: None,
                callee: Box::new(TypedExpr::Ident { name: "@into.int".to_string(), ty: Ty::Int }),
                args: vec![arg.clone()],
                ty: Ty::Int,
                builtin: Some(BuiltinId::ParseInt),
            }],
            _ => typed_args,
        };
        // `@into.T(x)` with x a u64, T not u64 and not the `w` name: the u64 must fit an int first, then T is checked
        let typed_args: Vec<TypedExpr> = match (into_checked_target(&name), typed_args.as_slice()) {
            (Some(target), [arg]) if target != Ty::U64 && arg.ty() == &Ty::U64 => {
                let arg = arg.clone();
                vec![TypedExpr::Call { pos: None,
                    callee: Box::new(TypedExpr::Ident { name: "@into.int".to_string(), ty: Ty::Int }),
                    args: vec![arg],
                    ty: Ty::Int,
                    builtin: Some(BuiltinId::U64ToInt),
                }]
            }
            _ => typed_args,
        };
        if let (Some(target), [arg]) = (into_checked_target(&name), typed_args.as_slice()) {
            // the literal's value, `-` included (a negated literal is a unary node over the literal)
            let literal = match arg {
                TypedExpr::IntLit(v) => Some(*v),
                TypedExpr::Unary { op: UnaryOp::Neg, expr, .. } => match &**expr {
                    TypedExpr::IntLit(v) => v.checked_neg(),
                    _ => None,
                },
                _ => None,
            };
            if let (Some(value), Some((lo, hi))) = (literal, target.sized_bounds()) {
                if !(lo..=hi).contains(&value) {
                    self.errors.push(TypeError::IntoOutOfRange { value, ty: target.clone(), pos: pos.clone() });
                }
            }
        }
        if !name.starts_with("@math.") || !typed_args.iter().any(|a| a.ty() == &Ty::F32) {
            return self.check_builtin_call_plain(name, typed_args, pos);
        }
        let args: Vec<TypedExpr> = typed_args.into_iter().map(f32_to_float).collect();
        let call = self.check_builtin_call_plain(name, args, pos)?;
        Some(if call.ty() == &Ty::Float { float_to_f32(call) } else { call })
    }

    fn check_builtin_call_plain(&mut self, name: String, typed_args: Vec<TypedExpr>, pos: &p::Pos) -> Option<TypedExpr> {
        let spots = std::mem::take(&mut self.arg_spots);
        let outer = std::mem::replace(&mut self.builtin_spots, spots);
        let result = self.check_builtin_call_body(name, typed_args, pos);
        self.builtin_spots = outer;
        result
    }

    fn check_builtin_call_body(&mut self, name: String, typed_args: Vec<TypedExpr>, pos: &p::Pos) -> Option<TypedExpr> {
        let builtins = builtin_signatures();
        let overloads = builtins.get(&name).expect("the caller checked that this is a builtin");
        // `print`, `println`, `printError` and `printlnError` take ANY number of args (zero
        // included), each of any type. the table's single-`Any`
        // signature is just their name tag. they never fail on arity. free speech.
        if let Some(first) = overloads.first() {
            if matches!(first.id, BuiltinId::Print | BuiltinId::PrintLn | BuiltinId::PrintError | BuiltinId::PrintLnError) {
                for (i, a) in typed_args.iter().enumerate() {
                    if !ty_matches(&Ty::Any, a.ty()) {
                        self.errors.push(TypeError::ArgTypeMismatch {
                            function_name: name.clone(),
                            param_index: i,
                            expected: Ty::Any,
                            found: a.ty().clone(),
                            pos: self.builtin_spots.get(i).cloned().unwrap_or_else(|| pos.clone()),
                        });
                    }
                }
                // an f32 is printed as its own shortest text, not as the f64 it is stored in
                let typed_args: Vec<TypedExpr> = typed_args.into_iter().map(f32_as_text).collect();
                return Some(TypedExpr::Call { pos: None,
                    callee: Box::new(TypedExpr::Ident { name, ty: Ty::Void }),
                    args: typed_args,
                    ty: Ty::Void,
                    builtin: Some(first.id),
                });
            }
        }
        // `@into.string(color)`: the variant's name
        if name == "@into.string" && typed_args.len() == 1 && self.is_enum_ty(typed_args[0].ty()) {
            return Some(TypedExpr::Call { pos: None,
                callee: Box::new(TypedExpr::Ident { name, ty: Ty::String }),
                args: typed_args,
                ty: Ty::String,
                builtin: Some(BuiltinId::EnumToString),
            });
        }
        // `@into.string(x)` for any type without its own overload (array, map,
        // struct, ...): the same text `print` shows. consistency, always.
        if name == "@into.string"
            && typed_args.len() == 1
            && !matches!(typed_args[0].ty(), Ty::Int | Ty::Float | Ty::Bool | Ty::F32 | Ty::U64)
        {
            // a value with u64 or f32 inside carries its shape, so those numbers read right
            let mut args = typed_args;
            if let Some(shape) = type_shape(args[0].ty()) {
                args.push(TypedExpr::StringLit(shape));
            }
            return Some(TypedExpr::Call { pos: None,
                callee: Box::new(TypedExpr::Ident { name, ty: Ty::String }),
                args,
                ty: Ty::String,
                builtin: Some(BuiltinId::AnyToString),
            });
        }
        // `@math.max(x, 3)` with `x` an i32: the plain literal takes its sibling's sized type
        let mut typed_args = typed_args;
        if name.starts_with("@math.") {
            type_literals_like_sibling(&mut typed_args);
        }
        let arg_types: Vec<&Ty> = typed_args.iter().map(|a| a.ty()).collect();
        let matched = overloads.iter().find(|sig| {
            sig.params.len() == arg_types.len()
                && sig.params.iter().zip(arg_types.iter()).all(|(p, a)| ty_matches(p, a))
        });

        return match matched {
            Some(sig) => {
                // a builtin that returns AnyArray/Any
                // (pop, sort, reverse, slice, ...) figures out its
                // real return type from the matched arg
                // instead of staying a wildcard. a wildcard
                // return type would fail every `let x: T = ...`
                // at the call site, since T is never literally
                // "AnyArray". the first AnyArray/Any param
                // that matched a real arg tells us what T is.
                let resolved_return = if sig.id.is_map_builtin() {
                    self.check_map_call(sig.id, &name, &arg_types, pos)?
                } else if sig.id.is_array_checked() {
                    self.check_array_call(sig.id, &name, &arg_types, pos)?
                } else if sig.id == BuiltinId::TaskAll {
                    self.check_task_all(&name, &arg_types, pos)?
                } else {
                    resolve_wildcard_return(&sig.return_type, &sig.params, &arg_types)
                };
                // `@json.stringify(v)` and `@json.pretty(v)`: the value's static shape rides along as a second argument,
                // so a u64 comes out unsigned and an f32 as its own text (print passes its shape the same way)
                let mut typed_args = typed_args;
                if matches!(name.as_str(), "@json.stringify" | "@json.pretty") && typed_args.len() == 1 {
                    if let Some(shape) = type_shape(typed_args[0].ty()) {
                        typed_args.push(TypedExpr::StringLit(shape));
                    }
                }
                Some(TypedExpr::Call { pos: None,
                    callee: Box::new(TypedExpr::Ident { name, ty: resolved_return.clone() }),
                    args: typed_args,
                    ty: resolved_return,
                    builtin: Some(sig.id),
                })
            }
            None => {
                // no overload matched. report against the
                // first overload's arity, the most useful
                // single diagnostic (like how a normal
                // function reports ArityMismatch/ArgTypeMismatch). consistent, as always.
                let first = &overloads[0];
                if first.params.len() != arg_types.len() {
                    self.errors.push(TypeError::ArityMismatch {
                        function_name: name.clone(),
                        expected: first.params.len(),
                        found: arg_types.len(),
                        pos: pos.clone(),
                    });
                } else {
                    for (i, (p, a)) in first.params.iter().zip(arg_types.iter()).enumerate() {
                        if !ty_matches(p, a) {
                            self.errors.push(TypeError::ArgTypeMismatch {
                                function_name: name.clone(),
                                param_index: i,
                                expected: p.clone(),
                                found: (*a).clone(),
                                pos: self.builtin_spots.get(i).cloned().unwrap_or_else(|| pos.clone()),
                            });
                        }
                    }
                }
                None
            }
        };
    }

    /// `recv.method(args)` where `recv` is a string, array or map. same as
    /// `@ns.method(recv, args)`, checked by the same builtin rules (so
    /// every overload and type check of the plain call applies). `recv` is
    /// arg #0, evaluated first and once. arity and arg errors
    /// count only the args the caller wrote, never the receiver.
    fn check_native_method(
        &mut self,
        receiver: TypedExpr,
        ns: &str,
        method: &str,
        args: &[Expr],
        pos: &p::Pos,
    ) -> Option<TypedExpr> {
        let name = format!("@{}.{}", ns, method);
        // only builtins whose FIRST param takes the receiver are methods
        // (`@array.range(a, b)` and friends that start with an int are NOT methods. yes.)
        let takes_receiver = builtin_signatures()
            .get(&name)
            .map_or(false, |overloads| overloads.iter().any(|sig| sig.params.first().map_or(false, |p| ty_matches(p, receiver.ty()))));
        if !takes_receiver {
            self.errors.push(TypeError::NoSuchNativeMethod {
                suggestion: closest_native_method(receiver.ty(), &method[..]),
                found: receiver.ty().clone(),
                method: method.to_string(),
                pos: pos.clone(),
            });
            return None;
        }
        // named args of a native method: the receiver's name is not written, so it is skipped
        let ordered: Vec<Expr>;
        let args: &[Expr] = if args.iter().any(|a| matches!(a, Expr::NamedArg { .. })) {
            ordered = self.order_lib_named(&name, args, 1, pos)?;
            &ordered
        } else {
            args
        };
        let mut typed_args = vec![receiver];
        for arg in args {
            typed_args.push(self.check_expr(arg)?);
        }
        let first_new_error = self.errors.len();
        let result = self.check_builtin_call(name, typed_args, pos);
        for e in &mut self.errors[first_new_error..] {
            match e {
                TypeError::ArityMismatch { expected, found, .. } => {
                    *expected = expected.saturating_sub(1);
                    *found = found.saturating_sub(1);
                }
                TypeError::ArgTypeMismatch { param_index, .. } => *param_index = param_index.saturating_sub(1),
                _ => {}
            }
        }
        result
    }

    /// `obj.method(args)` -> the plain call `Struct.method(obj, args)`.
    ///
    /// a method is a normal function the parser registered as
    /// `<Struct>.<method>` with `me: Struct` as its first param, so the
    /// the whole feature is this lookup plus putting the receiver first. no new
    /// typed node, no opcode. `obj` is evaluated first and exactly once (it's
    /// just arg #0). arity and arg errors count only the args the
    /// caller wrote, never `me`. `me` is free. it's always there.
    /// the compiled name of the value method `type.method` that a call at `pos` may use:
    /// an exported one anywhere, or a private one declared in the caller's own file
    fn visible_value_method(&self, type_name: &str, method: &str, pos: &p::Pos) -> Option<String> {
        self.value_methods
            .get(&format!("{}.{}", type_name, method))?
            .iter()
            .find(|m| m.exported || m.file == pos.file)
            .map(|m| m.internal.clone())
    }

    /// the value type whose method of this `@namespace` name exists in another file, not exported
    fn hidden_namespace_method(&self, name: &str, pos: &p::Pos) -> Option<(String, String)> {
        let (ns, member) = name.strip_prefix('@')?.split_once('.')?;
        spg_parser::ast::VALUE_TYPE_NAMES.iter().find_map(|ty| {
            (value_method_namespace(ty) == Some(ns)
                && self.value_methods.get(&format!("{}.{}", ty, member)).map_or(false, |ms| !ms.is_empty())
                && self.visible_value_method(ty, member, pos).is_none())
            .then(|| (ty.to_string(), member.to_string()))
        })
    }

    /// `@string.greet(s)` / `@math.double(x)`: a user method declared with `type::methods.add`
    /// and visible here, reached through the native namespace of its type. returns the compiled
    /// name of the method, so the call is checked like a call to that function with the target
    /// first. two value types can share one namespace (`int` and `float` both use `@math`): then
    /// the first argument's type picks the method. `bool` has no namespace.
    fn user_namespace_method(&mut self, name: &str, args: &[Expr], pos: &p::Pos) -> Option<String> {
        let (ns, member) = name.strip_prefix('@')?.split_once('.')?;
        let mut candidates: Vec<(String, String)> = Vec::new();
        for ty in spg_parser::ast::VALUE_TYPE_NAMES {
            if value_method_namespace(ty) != Some(ns) {
                continue;
            }
            if let Some(internal) = self.visible_value_method(ty, member, pos) {
                candidates.push((internal, ty.to_string()));
            }
        }
        if candidates.len() <= 1 {
            return candidates.pop().map(|(internal, _)| internal);
        }
        // several candidates: the first argument decides. checked speculatively (its errors are
        // dropped here, and it is checked again for real by the call)
        let mark = self.errors.len();
        let first = self.check_expr(args.first()?);
        self.errors.truncate(mark);
        let found = first?.ty().clone();
        candidates.into_iter().find_map(|(internal, _)| {
            let me = self.functions.get(&internal)?.params.first()?;
            ty_matches(&resolve_type_expr(&me.type_ann), &found).then_some(internal)
        })
    }

    /// `x.int()` / `@into.int(x)` on a variable `x` of a union type, one branch per member:
    /// the member that already is the target is the value itself, and every other member is
    /// converted by its own conversion. the `if` chain's narrowing gives `x` its member's type
    /// in each branch. a member with no implicit conversion (a string to int) is an error,
    /// never a guessed parse.
    fn union_conversion(&mut self, target: &str, var: &str, members: &[Ty], pos: &p::Pos) -> Option<TypedExpr> {
        let target_ty = match target {
            "int" => Ty::Int,
            "float" => Ty::Float,
            _ => Ty::String,
        };
        let mut branches: Vec<(String, p::Expr)> = Vec::new();
        for member in members {
            let conv = if *member == target_ty {
                p::Expr::Ident(var.to_string(), pos.clone())
            } else {
                let implicit = match (member, &target_ty) {
                    (Ty::Float, Ty::Int) | (Ty::Int, Ty::Float) => true,
                    (Ty::Int | Ty::Float | Ty::Bool, Ty::String) => true,
                    _ => false,
                };
                if !implicit {
                    self.errors.push(TypeError::UnionConversion {
                        target: target.to_string(),
                        member: member.to_string(),
                        var: var.to_string(),
                        pos: pos.clone(),
                    });
                    return None;
                }
                p::Expr::Call {
                    callee: Box::new(p::Expr::Ident(format!("@into.{}", target), pos.clone())),
                    args: vec![p::Expr::Ident(var.to_string(), pos.clone())],
                    pos: pos.clone(),
                }
            };
            branches.push((member.to_string(), conv));
        }
        // the last member needs no test: it is what the chain's final else sees
        let mut rev = branches.into_iter().rev();
        let (_, last) = rev.next()?;
        let mut chain = last;
        for (member_name, conv) in rev {
            let test = p::Expr::Binary {
                left: Box::new(p::Expr::Call {
                    callee: Box::new(p::Expr::Ident("type".to_string(), pos.clone())),
                    args: vec![p::Expr::Ident(var.to_string(), pos.clone())],
                    pos: pos.clone(),
                }),
                op: BinaryOp::Eq,
                right: Box::new(p::Expr::StringLit(member_name, pos.clone())),
                pos: pos.clone(),
            };
            chain = p::Expr::IfExpr {
                cond: Box::new(test),
                then_branch: Box::new(one_expr_block(conv, pos)),
                else_branch: Box::new(one_expr_block(chain, pos)),
                pos: pos.clone(),
            };
        }
        self.check_expr(&chain)
    }

    /// a call with named args (`desenha(1, cor: "azul")`), put back in parameter order. each
    /// named arg fills the slot of the param it names; a slot the call leaves out takes that
    /// param's default. the result is plain positional args, so the rest of the checker
    /// (types, arity, defaults) runs as it does for any call. `params` excludes `me`.
    /// reorders the named args of a library call by the overload whose parameter names match.
    /// `skip` drops leading names that the call does not write: a method's receiver.
    /// a library without names keeps its args as they are, so the arm in check_expr reports them
    fn order_lib_named(&mut self, name: &str, args: &[Expr], skip: usize, pos: &p::Pos) -> Option<Vec<Expr>> {
        let overloads: Vec<Vec<String>> = crate::builtins::lib_named_overloads(name)
            .into_iter()
            .map(|names| names.into_iter().skip(skip).collect())
            .collect();
        if overloads.is_empty() {
            return Some(args.to_vec());
        }
        let fits = overloads.iter().find(|names| {
            names.len() == args.len()
                && args.iter().all(|a| match a {
                    Expr::NamedArg { name: n, .. } => names.contains(n),
                    _ => true,
                })
        });
        match fits {
            Some(names) => {
                let params: Vec<Param> = names
                    .iter()
                    .map(|n| Param {
                        name: n.clone(),
                        type_ann: TypeExpr::Named("any".to_string()),
                        default: None,
                        public: false,
                    })
                    .collect();
                self.order_named_args(name, &params, args, pos)
            }
            None => {
                // a name that no overload declares is the clearer report; otherwise the count is wrong
                let unknown = args.iter().find_map(|a| match a {
                    Expr::NamedArg { name: n, pos: apos, .. } if !overloads.iter().any(|names| names.contains(n)) => {
                        Some((n.clone(), apos.clone()))
                    }
                    _ => None,
                });
                match unknown {
                    Some((arg_name, apos)) => self.errors.push(TypeError::UnknownArgument {
                        function: name.to_string(),
                        name: arg_name,
                        pos: apos,
                    }),
                    None => self.errors.push(TypeError::ArityMismatch {
                        function_name: name.to_string(),
                        expected: overloads[0].len(),
                        found: args.len(),
                        pos: pos.clone(),
                    }),
                }
                None
            }
        }
    }

    fn order_named_args(&mut self, function: &str, params: &[Param], args: &[Expr], pos: &p::Pos) -> Option<Vec<Expr>> {
        let positional = args.iter().take_while(|a| !matches!(a, Expr::NamedArg { .. })).count();
        if positional > params.len() {
            self.errors.push(TypeError::ArityMismatch {
                function_name: function.to_string(),
                expected: params.len(),
                found: args.len(),
                pos: pos.clone(),
            });
            return None;
        }
        let mut slots: Vec<Option<Expr>> = vec![None; params.len()];
        for (i, arg) in args[..positional].iter().enumerate() {
            slots[i] = Some(arg.clone());
        }
        // the parser keeps every named arg after the positional ones
        for arg in &args[positional..] {
            let Expr::NamedArg { name, value, pos: arg_pos } = arg else { continue };
            match params.iter().position(|p| &p.name == name) {
                None => {
                    self.errors.push(TypeError::UnknownArgument {
                        function: function.to_string(),
                        name: name.clone(),
                        pos: arg_pos.clone(),
                    });
                    return None;
                }
                Some(i) if slots[i].is_some() => {
                    self.errors.push(TypeError::DuplicateArgument {
                        function: function.to_string(),
                        name: name.clone(),
                        pos: arg_pos.clone(),
                    });
                    return None;
                }
                Some(i) => slots[i] = Some((**value).clone()),
            }
        }
        let mut ordered = Vec::with_capacity(params.len());
        for (slot, param) in slots.into_iter().zip(params.iter()) {
            match (slot, &param.default) {
                (Some(arg), _) => ordered.push(arg),
                (None, Some(default)) => ordered.push(default.clone()),
                (None, None) => {
                    self.errors.push(TypeError::MissingArgument {
                        function: function.to_string(),
                        name: param.name.clone(),
                        pos: pos.clone(),
                    });
                    return None;
                }
            }
        }
        Some(ordered)
    }

    fn check_method_call(&mut self, object: &Expr, method: &str, args: &[Expr], pos: &p::Pos) -> Option<TypedExpr> {
        // `Type.name(args)`: a call to an associated function. the object is a struct NAME,
        // not a value. a local variable with that name wins (then it's a plain method call)
        if let Expr::Ident(type_name, _) = object {
            // `Foo.bar()` where `Foo` is not a struct, and a `function Foo.x` was already
            // reported as an unknown type: the declaration error is the one to show, so
            // the name is not also reported as an undefined variable here
            let declared_for_unknown = !self.is_type_name(type_name)
                && self.lookup_var(type_name).is_none()
                && self.associated.iter().any(|f| f.split_once('.').map_or(false, |(t, _)| t == type_name));
            if declared_for_unknown {
                return None;
            }
            // `Cor.Vermelho()` on an enum is a variant, not a static call: it keeps its own path
            let is_variant = self.enum_defs.get(type_name).map_or(false, |vs| vs.iter().any(|v| v == method));
            if self.lookup_var(type_name).is_none() && self.is_type_name(type_name) && !is_variant {
                let full = format!("{}.{}", type_name, method);
                if !self.associated.contains(&full) {
                    self.errors.push(TypeError::NoAssociatedFunction {
                        type_name: type_name.clone(),
                        name: method.to_string(),
                        pos: pos.clone(),
                    });
                    return None;
                }
                if let Some((struct_name, method)) = self.struct_static_private(&full, pos) {
                    self.errors.push(TypeError::StructMethodPrivate { struct_name, method, pos: pos.clone() });
                    return None;
                }
                if let Some((namespace, member)) = self.namespace_private(&full, pos) {
                    self.errors.push(TypeError::NamespaceMemberPrivate { namespace, member, pos: pos.clone() });
                    return None;
                }
                let call = Expr::Call {
                    callee: Box::new(Expr::Ident(full, pos.clone())),
                    args: args.to_vec(),
                    pos: pos.clone(),
                };
                return self.check_expr(&call);
            }
        }
        // `x.push(v)` on `let x = []`: the value's type is the element type, so it is checked before the array
        if method == "push" && args.len() == 1 && self.is_pending_array(object) {
            let value = self.check_expr(&args[0])?;
            if let Some(pos) = args[0].pos() {
                self.pre_checked.insert((pos.line, pos.col), value.clone());
            }
            if let p::Expr::Ident(var, _) = object {
                self.fix_pending_elem(var, value.ty().clone());
            }
        }
        let typed_object = self.check_expr(object)?;
        // a method of a native object is a call of the module's function, with the object first
        if let Some((module, native)) = self.native_object_of(typed_object.ty()) {
            let Some(&(_, function)) = native.methods.iter().find(|(name, _)| *name == method) else {
                self.errors.push(TypeError::NoSuchMethod {
                    struct_name: native.name.to_string(),
                    method: method.to_string(),
                    is_field: native.fields.iter().any(|f| f.name == method),
                    pos: pos.clone(),
                });
                return None;
            };
            // named args of a native object's method: the receiver (its first param) is not written
            let ordered: Vec<Expr>;
            let args: &[Expr] = if args.iter().any(|a| matches!(a, Expr::NamedArg { .. })) {
                ordered = self.order_lib_named(&format!("@{}.{}", module, function), args, 1, pos)?;
                &ordered
            } else {
                args
            };
            let mut typed_args = vec![typed_object];
            for arg in args {
                typed_args.push(self.check_expr(arg)?);
            }
            return self.lib_call(module, function, typed_args, pos);
        }
        // an associated function is not a method: `p.name()` is refused, whatever `p` is
        if let Ty::Named(type_name) = typed_object.ty() {
            if self.associated.contains(&format!("{}.{}", type_name, method)) {
                self.errors.push(TypeError::AssociatedCalledOnValue {
                    type_name: type_name.clone(),
                    name: method.to_string(),
                    pos: pos.clone(),
                });
                return None;
            }
        }
        // a struct method of another file is callable only when it is `public`
        if let Ty::Named(type_name) = typed_object.ty() {
            if self.struct_method_private(type_name, method, pos) {
                self.errors.push(TypeError::StructMethodPrivate {
                    struct_name: type_name.clone(),
                    method: method.to_string(),
                    pos: pos.clone(),
                });
                return None;
            }
        }
        // `x.string()`, `x.int()`, `x.float()`: shorthand for `@into.string(x)` etc. on
        // any value. a struct's own method with the same name wins
        // the sized names (`x.u8()`) too: they are `@into.u8(x)`
        let sized_method = into_checked_target(&format!("@into.{}", method));
        // `f64` is `float` (the lexer reads both as the float keyword), so only `f32` needs its own name here
        if (matches!(method, "string" | "int" | "float" | "f32") || sized_method.is_some()) && args.is_empty() {
            let user_method = match typed_object.ty() {
                Ty::Named(n) => self.functions.contains_key(&format!("{}.{}", n, method)),
                _ => false,
            };
            if !user_method {
                // already of the target type: the conversion is the value itself (`2.5.float()`)
                let same = match method {
                    "int" => Ty::Int,
                    "float" => Ty::Float,
                    "string" => Ty::String,
                    "f32" => Ty::F32,
                    _ => sized_method.clone().unwrap_or(Ty::String),
                };
                if *typed_object.ty() == same {
                    return Some(typed_object);
                }
                if let Ty::Union(members) = typed_object.ty().clone() {
                    return match object {
                        Expr::Ident(var, _) => self.union_conversion(method, var, &members, pos),
                        _ => {
                            self.errors.push(TypeError::UnionConversionNeedsName { target: method.to_string(), pos: pos.clone() });
                            None
                        }
                    };
                }
                return self.check_builtin_call(format!("@into.{}", method), vec![typed_object], pos);
            }
        }
        if self.is_enum_ty(typed_object.ty()) {
            self.errors.push(TypeError::NoMethodsOnType {
                found: typed_object.ty().clone(),
                method: method.to_string(),
                pos: pos.clone(),
            });
            return None;
        }
        // `x.copy()`: a deep, mutable copy of an array, map or struct, typed as the receiver.
        // a struct's own `copy` method wins, like any other method name
        if method == "copy" && args.is_empty() {
            let user_method = match typed_object.ty() {
                Ty::Named(n) => self.functions.contains_key(&format!("{}.copy", n)),
                _ => false,
            };
            if !user_method && matches!(typed_object.ty(), Ty::Array(_) | Ty::Map(..) | Ty::Named(_)) {
                let ty = typed_object.ty().clone();
                return Some(TypedExpr::Call { pos: None,
                    callee: Box::new(TypedExpr::Ident { name: "@copy".to_string(), ty: Ty::Void }),
                    args: vec![typed_object],
                    ty,
                    builtin: Some(BuiltinId::ValueCopy),
                });
            }
        }
        // `t.wait()`: the value of a task. the result type is the task's own T
        if let (Ty::Task(inner), "wait", true) = (typed_object.ty().clone(), method, args.is_empty()) {
            return Some(TypedExpr::Call { pos: None,
                callee: Box::new(TypedExpr::Ident { name: "@task.wait".to_string(), ty: Ty::Void }),
                args: vec![typed_object],
                ty: *inner,
                builtin: Some(BuiltinId::TaskWait),
            });
        }
        // `s.len()`, `xs.push(1)`, `m.has(k)`, `n.abs()`, `f.sqrt()`: the methods of a
        // value are the builtins of the method namespaces that take it first
        let receiver_ty = typed_object.ty().clone();
        // a user method on a value type (`fn string.shout(s: string)`): it is a plain call with
        // the value first. its name cannot clash with a built-in (checked at its declaration)
        let value_method = value_type_of_ty(&receiver_ty)
            .and_then(|t| self.visible_value_method(t, method, pos).map(|internal| (t, internal)));
        let value_internal = value_method.as_ref().map(|(_, internal)| internal.clone());
        if value_method.is_none() {
            if let Some(ns) = method_namespace(&receiver_ty, method) {
                return self.check_native_method(typed_object, ns, method, args, pos);
            }
            // a method of this value type that exists but is not visible here: another file's, not exported
            if let Some(type_name) = value_type_of_ty(&receiver_ty) {
                let key = format!("{}.{}", type_name, method);
                if self.value_methods.get(&key).map_or(false, |ms| !ms.is_empty()) {
                    self.errors.push(TypeError::ValueMethodNotVisible {
                        type_name: type_name.to_string(),
                        method: method.to_string(),
                        pos: pos.clone(),
                    });
                    return None;
                }
            }
            if matches!(receiver_ty, Ty::String | Ty::Array(_) | Ty::Map(..) | Ty::Int | Ty::Float) {
                self.errors.push(TypeError::NoSuchNativeMethod {
                    suggestion: closest_native_method(&receiver_ty, &method[..]),
                    found: receiver_ty,
                    method: method.to_string(),
                    pos: pos.clone(),
                });
                return None;
            }
        }
        let struct_name = match (value_method, typed_object.ty()) {
            (Some((t, _)), _) => t.to_string(),
            (None, Ty::Named(n)) => n.clone(),
            (None, other) => {
                self.errors.push(TypeError::NoMethodsOnType {
                    found: other.clone(),
                    method: method.to_string(),
                    pos: pos.clone(),
                });
                return None;
            }
        };

        // the method's declared params (after `self`) tell each argument its expected type
        let full_name = value_internal.unwrap_or_else(|| format!("{}.{}", struct_name, method));
        // a generic method of an instance is a generic function with the receiver first: the call
        // path instantiates it, inferring the method's own type parameters from the arguments
        if self.generic_fn_fixed.contains_key(&full_name) || self.generic_fns.contains_key(&full_name) {
            let mut call_args = vec![object.clone()];
            call_args.extend(args.iter().cloned());
            let call = Expr::Call {
                callee: Box::new(Expr::Ident(full_name, pos.clone())),
                args: call_args,
                pos: pos.clone(),
            };
            return self.check_expr(&call);
        }
        let method_params: Vec<Ty> = self
            .functions
            .get(&full_name)
            .map(|sig| sig.params.iter().skip(1).map(|p| resolve_type_expr(&p.type_ann)).collect())
            .unwrap_or_default();
        // named args of a method: reorder against its params after `me`
        let ordered: Vec<Expr>;
        let args: &[Expr] = if args.iter().any(|a| matches!(a, Expr::NamedArg { .. })) {
            let params = self.functions.get(&full_name).map(|sig| sig.params.clone());
            match params {
                Some(params) => {
                    ordered = self.order_named_args(method, params.get(1..).unwrap_or(&[]), args, pos)?;
                    &ordered
                }
                None => args,
            }
        } else {
            args
        };
        let mut typed_args = vec![typed_object];
        for (i, arg) in args.iter().enumerate() {
            typed_args.push(self.check_expr_expecting(arg, method_params.get(i))?);
        }
        let (expected_params, expected_return, method_defaults) = match self.functions.get(&full_name).cloned() {
            Some(sig) => (
                sig.params.iter().skip(1).map(|p| resolve_type_expr(&p.type_ann)).collect::<Vec<Ty>>(),
                sig.return_type.clone(),
                sig.params.iter().skip(1).map(|p| p.default.clone()).collect::<Vec<Option<p::Expr>>>(),
            ),
            None => {
                // the receiver's struct was never made (a generic instance that failed): its error is
                // already reported, and "no such method" would be a second, false one
                if !self.struct_defs.contains_key(&struct_name) {
                    return None;
                }
                let is_field = self
                    .struct_defs
                    .get(&struct_name)
                    .map_or(false, |fields| fields.iter().any(|f| f.name == method));
                self.errors.push(TypeError::NoSuchMethod {
                    struct_name,
                    method: method.to_string(),
                    is_field,
                    pos: pos.clone(),
                });
                return None;
            }
        };

        let given = typed_args.len() - 1;
        let required = method_defaults.iter().filter(|d| d.is_none()).count();
        if given < required || given > expected_params.len() {
            self.errors.push(TypeError::ArityMismatch {
                function_name: full_name,
                expected: expected_params.len(),
                found: given,
                pos: pos.clone(),
            });
            return None;
        }
        for (i, (arg, expected)) in typed_args.iter().skip(1).zip(expected_params.iter()).enumerate() {
            if !ty_matches(expected, arg.ty()) {
                self.errors.push(TypeError::ArgTypeMismatch {
                    function_name: full_name.clone(),
                    param_index: i,
                    expected: expected.clone(),
                    found: arg.ty().clone(),
                    pos: pos.clone(),
                });
            }
        }
        // left-out args take the method's default values (same rule as functions)
        for i in given..expected_params.len() {
            let Some(default) = method_defaults[i].as_ref() else { break };
            let Some(typed_default) = self.check_expr_expecting(default, Some(&expected_params[i])) else { return None };
            if !ty_matches(&expected_params[i], typed_default.ty()) {
                self.errors.push(TypeError::ArgTypeMismatch {
                    function_name: full_name.clone(),
                    param_index: i,
                    expected: expected_params[i].clone(),
                    found: typed_default.ty().clone(),
                    pos: pos.clone(),
                });
            }
            typed_args.push(typed_default);
        }

        Some(TypedExpr::Call { pos: None,
            callee: Box::new(TypedExpr::Ident { name: full_name, ty: expected_return.clone() }),
            args: typed_args,
            ty: expected_return,
            builtin: None,
        })
    }

    // statements (the bulk of it)

    /// the guarded struct that `object` (the target of a field write) is, if any.
    /// the type is probed with its errors dropped: the real check of the statement
    /// reports them. `$`-named temporaries are already the wrapped form of a write.
    fn guarded_object(&mut self, object: &Expr) -> Option<String> {
        if self.guarded_structs.is_empty() {
            return None;
        }
        if let Expr::Ident(n, _) = object {
            if n.starts_with('$') {
                return None;
            }
        }
        // inside a guard body, `me` is the struct the guard checks: its corrections are plain writes
        if self.guard_body_of.is_some() {
            if let Expr::Ident(n, _) = object {
                if n == "me" {
                    return None;
                }
            }
        }
        let before = self.errors.len();
        let typed = self.check_expr(object);
        self.errors.truncate(before);
        let ty = typed?.ty().clone();
        match ty {
            Ty::Named(name) if self.guarded_structs.contains(&name) => Some(name),
            _ => None,
        }
    }

    /// `if (true) {
    ///   let $o = object; let $old = $o.field; <write on $o>;
    ///   let $d = @guard.enter("S");           // running guards of S in this task, before us
    ///   try {
    ///     if ($d > 0) { throw "..." }         // a guard of S is already running: refuse
    ///     $o.__guard()
    ///   } catch ($err) {
    ///     @guard.leave("S"); $o.field = $old; throw $err
    ///   }
    ///   @guard.leave("S")
    /// }`
    /// the write runs first, then the guards; a refusal puts the old value back.
    /// enter and leave always pair up, on the success and the refusal path.
    fn wrap_guarded_write(&self, struct_name: &str, object: &Expr, field: &str, pos: &p::Pos, write: &dyn Fn(Expr) -> Stmt) -> Stmt {
        let tmp = format!("$guard_obj_{}_{}", pos.line, pos.col);
        let depth = format!("$guard_depth_{}_{}", pos.line, pos.col);
        let err = format!("$guard_err_{}_{}", pos.line, pos.col);
        let var = |n: &str| Expr::Ident(n.to_string(), pos.clone());
        let call = |name: &str, args: Vec<Expr>| Expr::Call {
            callee: Box::new(Expr::Ident(name.to_string(), pos.clone())),
            args,
            pos: pos.clone(),
        };
        let name_arg = || Expr::StringLit(struct_name.to_string(), pos.clone());

        // a copy of every field before the write. a refusal puts all of them back, so the
        // corrections a guard made before it refused are undone too. arrays, maps and
        // structs are copied deep: a plain read would keep sharing their contents.
        // only the fields the guards can change need a copy, plus the one being written
        let named = self.guard_snapshots.get(struct_name).cloned().unwrap_or(None);
        let fields: Vec<Param> = self
            .struct_defs
            .get(struct_name)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|f| match &named {
                None => true,
                Some(names) => f.name == field || names.contains(&f.name),
            })
            .collect();
        let mut stmts = vec![Stmt::Let { name: tmp.clone(), type_ann: None, value: object.clone(), exported: false, pos: pos.clone() }];
        let mut saved: Vec<(String, String)> = Vec::new();
        for f in &fields {
            let old = format!("$guard_old_{}_{}_{}", pos.line, pos.col, f.name);
            let current = Expr::Field { object: Box::new(var(&tmp)), field: f.name.clone(), pos: pos.clone() };
            let value = if self.needs_deep_copy(&f.type_ann) {
                Expr::Call {
                    callee: Box::new(Expr::Field { object: Box::new(current), field: "copy".to_string(), pos: pos.clone() }),
                    args: Vec::new(),
                    pos: pos.clone(),
                }
            } else {
                current
            };
            stmts.push(Stmt::Let { name: old.clone(), type_ann: None, value, exported: false, pos: pos.clone() });
            saved.push((f.name.clone(), old));
        }
        stmts.push(write(var(&tmp)));
        stmts.push(Stmt::Let {
            name: depth.clone(),
            type_ann: None,
            value: call("@guard.enter", vec![name_arg()]),
            exported: false,
            pos: pos.clone(),
        });
        stmts.push(Stmt::Try {
            try_block: p::Block {
                stmts: vec![
                    Stmt::IfStmt {
                        cond: Expr::Binary {
                            left: Box::new(var(&depth)),
                            op: BinaryOp::Gt,
                            right: Box::new(Expr::IntLit(0, pos.clone())),
                            pos: pos.clone(),
                        },
                        then_branch: p::Block {
                            stmts: vec![Stmt::Throw {
                                value: Expr::StringLit(
                                    format!("a write to a {} ran inside a guard of {}: a guard cannot change its own struct", struct_name, struct_name),
                                    pos.clone(),
                                ),
                                pos: pos.clone(),
                            }],
                            pos: pos.clone(),
                        },
                        else_branch: None,
                        pos: pos.clone(),
                    },
                    Stmt::ExprStmt(Expr::Call {
                        callee: Box::new(Expr::Field { object: Box::new(var(&tmp)), field: "__guard".to_string(), pos: pos.clone() }),
                        args: Vec::new(),
                        pos: pos.clone(),
                    }),
                ],
                pos: pos.clone(),
            },
            catch_var: err.clone(),
            catch_type: None,
            catch_block: {
                let mut restore = vec![Stmt::ExprStmt(call("@guard.leave", vec![name_arg()]))];
                for (f, old) in &saved {
                    restore.push(Stmt::FieldAssign {
                        object: var(&tmp),
                        field: f.clone(),
                        value: var(old),
                        pos: pos.clone(),
                    });
                }
                restore.push(Stmt::Throw { value: var(&err), pos: pos.clone() });
                p::Block { stmts: restore, pos: pos.clone() }
            },
            pos: pos.clone(),
        });
        stmts.push(Stmt::ExprStmt(call("@guard.leave", vec![name_arg()])));
        Stmt::IfStmt {
            cond: Expr::BoolLit(true, pos.clone()),
            then_branch: p::Block { stmts, pos: pos.clone() },
            else_branch: None,
            pos: pos.clone(),
        }
    }

    /// arrays, maps and structs are shared by reference: a snapshot must copy them
    fn needs_deep_copy(&self, ty: &p::TypeExpr) -> bool {
        match ty {
            p::TypeExpr::Array(_) | p::TypeExpr::Map(_, _) => true,
            p::TypeExpr::Named(n) => self.struct_defs.contains_key(n),
            _ => false,
        }
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> Option<TypedStmt> {
        let result = self.check_stmt_inner(stmt);
        match stmt {
            // a name written to ends the facts about its fields (`n.next`)
            Stmt::Assign { name, .. } => self.drop_path_narrowings(Some(name)),
            Stmt::FieldAssign { object, field, .. } | Stmt::FieldCompoundAssign { object, field, .. } => {
                if let Some(p) = field_path_of(object) {
                    self.drop_path_narrowings(Some(&format!("{p}.{field}")));
                }
            }
            Stmt::ExprStmt(Expr::IncDec { target, .. }) => {
                if let Expr::Field { object, field, .. } = &**target {
                    if let Some(p) = field_path_of(object) {
                        self.drop_path_narrowings(Some(&format!("{p}.{field}")));
                    }
                }
            }
            _ => {}
        }
        result
    }

    fn check_stmt_inner(&mut self, stmt: &Stmt) -> Option<TypedStmt> {
        set_pos_for(stmt);
        self.settle_generic_requests();
        match stmt {
            Stmt::Let { name, type_ann, value, exported, pos } => {
                let hint = type_ann.as_ref().map(resolve_type_expr);
                // `let f = fn(..) -> T { .. f(..) .. }`: the type is known before the body is
                // checked, so the body can call the name (a recursive lambda). it is declared
                // first, and the normal declaration below is skipped
                let self_fn = match (value, type_ann) {
                    (p::Expr::Lambda { params, return_type: Some(rt), .. }, None)
                        if !self.scopes.last().is_some_and(|scope| scope.contains_key(name)) =>
                    {
                        Some(Ty::Function {
                            params: params.iter().map(|p| resolve_type_expr(&p.type_ann)).collect(),
                            ret: Box::new(resolve_type_expr(rt)),
                            sig: Some(params.clone()),
                        })
                    }
                    _ => None,
                };
                if let Some(ty) = &self_fn {
                    self.scopes.last_mut().expect("at least one scope always active").insert(
                        name.to_string(),
                        VarInfo { ty: ty.clone(), mutable: true, assigned: false, origin: None, narrowed_from: None, pending: None },
                    );
                }
                let Some(mut typed_value) = self.check_expr_expecting(value, hint.as_ref()) else {
                    // the value's own error is already reported: still declare the name, so the
                    // uses of it later don't add errors of their own
                    if self_fn.is_none() {
                        let ty = hint.clone().unwrap_or(Ty::Any);
                        self.declare(name, ty, true, pos);
                    }
                    return None;
                };
                let inferred = typed_value.ty().clone();
                if inferred == Ty::Void {
                    self.errors.push(TypeError::VoidValue { pos: pos.clone() });
                }

                let final_ty = if let Some(ann) = type_ann {
                    let unknown_before = unknown_type_count();
                    let declared = resolve_type_expr(ann);
                    // a name that is not a type was already reported as unknown: no mismatch on top of it
                    let declared = if unknown_type_count() > unknown_before { Ty::Any } else { declared };
                    if !declared.accepts(&inferred) && !matches!(declared, Ty::Any) {
                        // what the types cannot prove is checked when the program runs; the rest is an error now
                        if crate::variadic::fit(&declared, &inferred) == crate::variadic::Fit::Runtime {
                            typed_value = self.runtime_check(&declared, typed_value, pos);
                        } else {
                            // the span is the value's: the squiggle lands on what does not fit
                            let at = value.pos().cloned().unwrap_or_else(|| pos.clone());
                            self.errors.push(TypeError::AnnotationMismatch {
                                expected: declared.clone(),
                                found: inferred,
                                pos: at,
                            });
                        }
                    }
                    declared
                } else {
                    if inferred.is_empty_map() {
                        self.errors.push(TypeError::EmptyMapNeedsType { pos: pos.clone() });
                    }
                    if inferred == Ty::NoneLit {
                        self.errors.push(TypeError::NoneNeedsType { pos: pos.clone() });
                    }
                    inferred
                };

                if self_fn.is_none() {
                    self.declare(name, final_ty.clone(), true, pos);
                    if type_ann.is_none() && matches!(value, p::Expr::ArrayLit(items, _) if items.is_empty()) {
                        if let Some(info) = self.scopes.last_mut().and_then(|scope| scope.get_mut(name)) {
                            info.pending = Some(pos.clone());
                        }
                    }
                }
                Some(TypedStmt::Let { name: name.clone(), ty: final_ty, value: typed_value, exported: *exported })
            }

            Stmt::Const { name, type_ann, value, exported, pos } => {
                // same as `let`: the annotation is the expected type, so `const X: i8 = 124` is checked against i8
                let hint = type_ann.as_ref().map(resolve_type_expr);
                let typed_value = self.check_expr_expecting(value, hint.as_ref())?;
                let inferred = typed_value.ty().clone();
                if inferred == Ty::Void {
                    self.errors.push(TypeError::VoidValue { pos: pos.clone() });
                }

                let final_ty = if let Some(ann) = type_ann {
                    let unknown_before = unknown_type_count();
                    let declared = resolve_type_expr(ann);
                    let declared = if unknown_type_count() > unknown_before { Ty::Any } else { declared };
                    if !declared.accepts(&inferred) {
                        self.errors.push(TypeError::AnnotationMismatch {
                            expected: declared.clone(),
                            found: inferred,
                            pos: pos.clone(),
                        });
                    }
                    declared
                } else {
                    if inferred.is_empty_map() {
                        self.errors.push(TypeError::EmptyMapNeedsType { pos: pos.clone() });
                    }
                    if inferred == Ty::NoneLit {
                        self.errors.push(TypeError::NoneNeedsType { pos: pos.clone() });
                    }
                    inferred
                };

                self.declare(name, final_ty.clone(), false, pos);
                Some(TypedStmt::Const { name: name.clone(), ty: final_ty, value: typed_value, exported: *exported })
            }

            Stmt::Match { subject, arms, else_branch, pos } => {
                let typed_subject = self.check_expr(subject)?;
                let subject_ty = typed_subject.ty().clone();
                // `Opt.Some(v)` over an `Opt<int>` subject: the pattern names the instance, as the subject does
                let instance_arms = instance_patterns(arms, &subject_ty, &self.instance_base);
                let arms = &instance_arms;

                // enum subjects carry their variant names. int and string ones have none. sad.
                let variants: Option<Vec<String>> = match &subject_ty {
                    Ty::Named(n) => self.enum_named(n).cloned(),
                    _ => None,
                };
                if variants.is_none() && !matches!(subject_ty, Ty::Int | Ty::String) && subject_ty.sized_bounds().is_none() {
                    self.errors.push(TypeError::MatchSubjectType { found: subject_ty.clone(), pos: pos.clone() });
                    return None;
                }

                let mut typed_arms: Vec<(Vec<TypedExpr>, TypedBlock)> = Vec::new();
                let mut covered: Vec<usize> = Vec::new();
                let mut bad_case = false;
                let mut type_covered: Vec<Ty> = Vec::new();
                // `when (type(x))` arms are type names: a string that names no type is reported, like in `==`
                if type_test_subject(subject).is_some() {
                    for arm in arms {
                        for value in &arm.values {
                            if let Expr::StringLit(name, vpos) = value {
                                if !self.is_known_type_test_name(name) {
                                    self.errors.push(TypeError::UnknownTypeName { name: name.clone(), pos: vpos.clone() });
                                    bad_case = true;
                                }
                            }
                        }
                    }
                }
                let mut seen_literals: Vec<String> = Vec::new();
                // an enum with fields: its arms test the variant (`VariantIs`) instead of comparing values
                let payload_enum = matches!(&subject_ty, Ty::Named(n) if self.enum_has_payload(n));
                let pattern_subject = TypedExpr::Ident { name: "$match".to_string(), ty: subject_ty.clone() };
                for arm in arms {
                    let mut values = Vec::new();
                    // the names an arm binds to fields (`Shape.Rect(w, h)` binds w and h), with the field index and type
                    let mut arm_bindings: Vec<(String, usize, Ty)> = Vec::new();
                    for value in &arm.values {
                        // `Shape.Circle(r)` / `Shape.Rect(w, _)`: a pattern over a variant with fields
                        if let (true, Expr::Call { callee, args, pos: call_pos }) = (payload_enum, value) {
                            if let Some((n, index)) = self.variant_callee(callee) {
                                if matches!(&subject_ty, Ty::Named(e) if *e == n) {
                                    let variant = self.enum_named(&n).and_then(|v| v.get(index)).cloned().unwrap_or_default();
                                    let field_tys = self.enum_fields.get(&n).and_then(|v| v.get(index)).cloned().unwrap_or_default();
                                    // the errors below are reported, but the names still get declared, so the arm
                                    // body does not add "undefined variable" errors on top of the real one
                                    if args.len() != field_tys.len() {
                                        self.errors.push(TypeError::VariantArity {
                                            enum_name: n.clone(),
                                            variant: variant.clone(),
                                            expected: field_tys.len(),
                                            found: args.len(),
                                            pos: call_pos.clone(),
                                        });
                                        bad_case = true;
                                    }
                                    let mut named = Vec::new();
                                    for (i, a) in args.iter().enumerate() {
                                        match (a, field_tys.get(i)) {
                                            (Expr::Ident(name, _), _) if name == "_" => {}
                                            (Expr::Ident(name, _), Some(ty)) => named.push((name.clone(), i, ty.clone())),
                                            (Expr::Ident(..), None) => {}
                                            _ => {
                                                self.errors.push(TypeError::VariantPattern {
                                                    enum_name: n.clone(),
                                                    variant: variant.clone(),
                                                    reason: "each field takes a name or _, not a value",
                                                    pos: call_pos.clone(),
                                                });
                                                bad_case = true;
                                            }
                                        }
                                    }
                                    if !named.is_empty() && arm.values.len() > 1 {
                                        self.errors.push(TypeError::VariantPattern {
                                            enum_name: n.clone(),
                                            variant: variant.clone(),
                                            reason: "an arm that names fields takes one pattern",
                                            pos: call_pos.clone(),
                                        });
                                        bad_case = true;
                                    }
                                    if seen_literals.contains(&variant) {
                                        self.errors.push(TypeError::MatchDuplicateCase { value: variant.clone(), pos: arm.pos.clone() });
                                    } else {
                                        seen_literals.push(variant.clone());
                                    }
                                    covered.push(index);
                                    arm_bindings.extend(named);
                                    values.push(TypedExpr::VariantIs { operand: Box::new(pattern_subject.clone()), index });
                                    continue;
                                }
                            }
                        }
                        let typed_value = if subject_ty.sized_bounds().is_some() {
                            self.check_operand_expecting(value, &subject_ty)?
                        } else {
                            self.check_expr(value)?
                        };
                        // the first matching case wins, so a repeat can never run. dead code, friend.
                        let key = match &typed_value {
                            TypedExpr::IntLit(n) | TypedExpr::SizedIntLit { value: n, .. } => Some(format!("{}", n)),
                            TypedExpr::StringLit(st) => Some(format!("{:?}", st)),
                            TypedExpr::EnumLit { index, .. } => variants.as_ref().map(|v| v[*index].clone()),
                            _ => None,
                        };
                        if let Some(k) = key {
                            if seen_literals.contains(&k) {
                                self.errors.push(TypeError::MatchDuplicateCase { value: k.clone(), pos: arm.pos.clone() });
                            } else {
                                seen_literals.push(k);
                            }
                        }
                        if typed_value.ty() != &subject_ty {
                            self.errors.push(TypeError::MatchCaseType {
                                expected: subject_ty.clone(),
                                found: typed_value.ty().clone(),
                                pos: arm.pos.clone(),
                            });
                            bad_case = true;
                            continue;
                        }
                        if let TypedExpr::EnumLit { index, .. } = &typed_value {
                            covered.push(*index);
                            if payload_enum {
                                values.push(TypedExpr::VariantIs { operand: Box::new(pattern_subject.clone()), index: *index });
                                continue;
                            }
                        }
                        values.push(typed_value);
                    }
                    self.push_scope();
                    if let Some((var, member)) = type_test_arm(subject, &arm.values) {
                        type_covered.push(member.clone());
                        self.narrow_member(&var, member);
                    }
                    for (name, _, ty) in &arm_bindings {
                        self.declare(name, ty.clone(), false, &arm.pos);
                    }
                    let mut typed_body = self.check_block(&arm.body);
                    // the bound names are read from the subject at the top of the arm
                    if !arm_bindings.is_empty() {
                        let loc = SrcLoc { file: arm.pos.file.clone(), line: arm.pos.line, col: arm.pos.col, len: 0, focus: 0 };
                        let mut lets = Vec::new();
                        let mut lets_locs = Vec::new();
                        for (name, index, ty) in &arm_bindings {
                            lets.push(TypedStmt::Let {
                                name: name.clone(),
                                ty: ty.clone(),
                                value: TypedExpr::VariantField { operand: Box::new(pattern_subject.clone()), index: *index, ty: ty.clone() },
                                exported: false,
                            });
                            lets_locs.push(loc.clone());
                        }
                        lets.append(&mut typed_body.stmts);
                        lets_locs.append(&mut typed_body.locs);
                        typed_body.stmts = lets;
                        typed_body.locs = lets_locs;
                    }
                    self.pop_scope();
                    typed_arms.push((values, typed_body));
                }

                let typed_else = else_branch.as_ref().map(|b| {
                    self.push_scope();
                    let t = self.check_block(b);
                    self.pop_scope();
                    t
                });

                // `when (type(x))` without `else` is exhaustive when its arms name every member of x's union
                if let (None, true) = (&typed_else, bad_case) {
                    if type_test_subject(subject).is_some() {
                        self.exhaustive_matches.insert((pos.file.clone(), pos.line, pos.col));
                    }
                }
                if let (None, false) = (&typed_else, bad_case) {
                    if let Some(var) = type_test_subject(subject) {
                        if let Some(Ty::Union(members)) = self.resolve_name(&var) {
                            if members.iter().all(|m| type_covered.contains(m)) {
                                self.exhaustive_matches.insert((pos.file.clone(), pos.line, pos.col));
                            }
                        }
                    }
                }

                // an enum match without `else` has to name every variant. no skipping.
                if let (Some(_), None, true) = (&variants, &typed_else, bad_case) {
                    // the bad case is already reported: the match still counts as exhaustive, so its
                    // paths don't also report a missing return (a second, false, mistake)
                    self.exhaustive_matches.insert((pos.file.clone(), pos.line, pos.col));
                }
                if let (Some(names), None, false) = (&variants, &typed_else, bad_case) {
                    let missing: Vec<String> = names
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| !covered.contains(i))
                        .map(|(_, n)| n.clone())
                        .collect();
                    if !missing.is_empty() {
                        self.errors.push(TypeError::MatchNonExhaustive { missing, pos: pos.clone() });
                    } else {
                        self.exhaustive_matches.insert((pos.file.clone(), pos.line, pos.col));
                    }
                }

                // lowering: `let $match = subject;` then an if/elif chain comparing
                // against it (enums compare as their int index, like `==` does). sneaky.
                let hidden = "$match".to_string();
                let is_enum = variants.is_some() && !payload_enum;
                let wrap = |e: TypedExpr| if is_enum { TypedExpr::AsInt(Box::new(e)) } else { e };
                let subject_ref = TypedExpr::Ident { name: hidden.clone(), ty: subject_ty.clone() };
                let loc = SrcLoc { file: pos.file.clone(), line: pos.line, col: pos.col, len: 0, focus: 0 };

                let mut chain: Option<TypedBlock> = typed_else;
                for (values, body) in typed_arms.into_iter().rev() {
                    // an enum with fields: each value is already a test of the variant (`VariantIs`), so the arm is their `or`
                    let cond = if payload_enum {
                        values.into_iter().reduce(|a, b| TypedExpr::Binary { pos: None, left: Box::new(a), op: BinaryOp::Or, right: Box::new(b), ty: Ty::Bool })
                    } else {
                        values
                            .into_iter()
                            .map(|v| TypedExpr::Binary { pos: None,
                                left: Box::new(wrap(subject_ref.clone())),
                                op: BinaryOp::Eq,
                                right: Box::new(wrap(v)),
                                ty: Ty::Bool,
                            })
                            .reduce(|a, b| TypedExpr::Binary { pos: None, left: Box::new(a), op: BinaryOp::Or, right: Box::new(b), ty: Ty::Bool })
                    };
                    if let Some(cond) = cond {
                        chain = Some(TypedBlock {
                            stmts: vec![TypedStmt::IfStmt { cond, then_branch: body, else_branch: chain }],
                            locs: vec![loc.clone()],
                            ty: Ty::Void,
                        });
                    }
                }

                let mut stmts = vec![TypedStmt::Let { name: hidden, ty: subject_ty, value: typed_subject, exported: false }];
                let mut locs = vec![loc.clone()];
                if let Some(c) = chain {
                    stmts.extend(c.stmts);
                    locs.extend(c.locs);
                }
                Some(TypedStmt::Block { body: TypedBlock { stmts, locs, ty: Ty::Void } })
            }

            Stmt::IfStmt { cond, then_branch, else_branch, pos } => {
                let typed_cond = self.check_expr(cond)?;
                if typed_cond.ty() != &Ty::Bool {
                    self.errors.push(TypeError::NonBoolCondition { found: typed_cond.ty().clone(), pos: pos.clone() });
                }

                let (when_true, when_false) = narrowing(cond);
                let (type_true, type_false) = type_facts(cond);

                self.push_scope();
                self.narrow(&when_true);
                self.narrow_types(&type_true);
                let typed_then = self.check_block(then_branch);
                self.pop_scope();

                let typed_else = else_branch.as_ref().map(|b| {
                    self.push_scope();
                    self.narrow(&when_false);
                    self.narrow_types(&type_false);
                    let t = self.check_block(b);
                    self.pop_scope();
                    t
                });

                // a branch that always leaves (return, throw, break, continue) means the
                // OTHER side of the condition holds for everything after the `if`. logic, babe.
                let then_exits = block_exits(then_branch);
                let else_exits = else_branch.as_ref().is_some_and(|b| block_exits(b));
                if then_exits && !else_exits {
                    self.narrow(&when_false);
                    self.narrow_types(&type_false);
                } else if else_exits && !then_exits {
                    self.narrow(&when_true);
                    self.narrow_types(&type_true);
                }

                Some(TypedStmt::IfStmt { cond: typed_cond, then_branch: typed_then, else_branch: typed_else })
            }

            // the body is checked before the condition, but it can't see the body's
            // names: the condition is outside the body's scope, like in most languages
            Stmt::DoWhile { body, cond, pos } => {
                self.loop_depth += 1;
                self.push_scope();
                let typed_body = self.check_block(body);
                self.pop_scope();
                self.loop_depth -= 1;
                let typed_cond = self.check_expr(cond)?;
                if typed_cond.ty() != &Ty::Bool {
                    self.errors.push(TypeError::NonBoolCondition { found: typed_cond.ty().clone(), pos: pos.clone() });
                }
                Some(TypedStmt::DoWhile { body: typed_body, cond: typed_cond })
            }

            Stmt::While { cond, body, pos } => {
                let typed_cond = self.check_expr(cond)?;
                if typed_cond.ty() != &Ty::Bool {
                    self.errors.push(TypeError::NonBoolCondition { found: typed_cond.ty().clone(), pos: pos.clone() });
                }
                let (when_true, _) = narrowing(cond);
                let (type_true, _) = type_facts(cond);
                self.push_scope();
                self.narrow(&when_true);
                self.narrow_types(&type_true);
                self.loop_depth += 1;
                let typed_body = self.check_block(body);
                self.loop_depth -= 1;
                self.pop_scope();
                Some(TypedStmt::While { cond: typed_cond, body: typed_body })
            }

            Stmt::ForIn { var_name, index_var, iterable, body, pos } => {
                // `for c in Color { }`: the enum's name (not a variable) iterates
                // its variants in declaration order. lowered to a loop over an
                // array literal of the variants. nothing downstream notices. good.
                if let Expr::Ident(n, _) = iterable {
                    if self.enum_named(n).is_some() && self.enum_has_payload(n) {
                        self.errors.push(TypeError::EnumNotIterable { enum_name: n.clone(), pos: pos.clone() });
                        return None;
                    }
                }
                let typed_iterable = match iterable {
                    Expr::Ident(n, _) if self.enum_named(n).is_some() => {
                        let variants = self.enum_named(n).cloned().unwrap_or_default();
                        let ty = Ty::Named(n.clone());
                        TypedExpr::ArrayLit {
                            items: (0..variants.len())
                                .map(|index| TypedExpr::EnumLit { name: n.clone(), index, ty: ty.clone() })
                                .collect(),
                            ty: Ty::Array(Box::new(ty)),
                        }
                    }
                    _ => self.check_expr(iterable)?,
                };
                // `for c in s`: the characters of s, the same as `s.split("")`. lowered here, so the
                // loop below is the array loop and nothing downstream sees a string
                let typed_iterable = if matches!(typed_iterable.ty(), Ty::String) {
                    TypedExpr::Call { pos: None,
                        callee: Box::new(TypedExpr::Ident { name: "@string.split".to_string(), ty: Ty::Void }),
                        args: vec![typed_iterable, TypedExpr::StringLit(String::new())],
                        ty: Ty::Array(Box::new(Ty::String)),
                        builtin: Some(BuiltinId::Split),
                    }
                } else {
                    typed_iterable
                };
                // `for k, v in map`: loops over the keys in insertion order, and reads each
                // value from the map. both names are needed, so a map is never a single-name loop
                if let Ty::Map(key_ty, val_ty) = typed_iterable.ty() {
                    let (key_ty, val_ty) = ((**key_ty).clone(), (**val_ty).clone());
                    let index = match index_var {
                        Some(index) => index.clone(),
                        None => {
                            self.errors.push(TypeError::NotIterable { found: typed_iterable.ty().clone(), pos: pos.clone() });
                            return None;
                        }
                    };
                    let keys = TypedExpr::Call { pos: None,
                        callee: Box::new(TypedExpr::Ident { name: "@map.keys".to_string(), ty: Ty::Void }),
                        args: vec![typed_iterable.clone()],
                        ty: Ty::Array(Box::new(key_ty.clone())),
                        builtin: Some(BuiltinId::MapKeys),
                    };
                    self.push_scope();
                    self.declare(&index, key_ty.clone(), true, pos);
                    self.declare(var_name, val_ty, true, pos);
                    self.loop_depth += 1;
                    let typed_body = self.check_block(body);
                    self.loop_depth -= 1;
                    self.pop_scope();
                    return Some(TypedStmt::ForIn {
                        var_name: var_name.clone(),
                        index_var: Some(index),
                        elem_ty: key_ty,
                        iterable: keys,
                        body: typed_body,
                        map_source: Some(Box::new(typed_iterable)),
                    });
                }

                let elem_ty = match typed_iterable.ty() {
                    Ty::Array(inner) => (**inner).clone(),
                    // an iterable whose own error was already reported: its loop variable stays an error value
                    Ty::Any => Ty::Any,
                    other => {
                        self.errors.push(TypeError::NotIterable { found: other.clone(), pos: pos.clone() });
                        Ty::Void
                    }
                };

                self.push_scope();
                if let Some(index) = index_var {
                    self.declare(index, Ty::Int, true, pos);
                }
                self.declare(var_name, elem_ty.clone(), true, pos);
                self.loop_depth += 1;
                let typed_body = self.check_block(body);
                self.loop_depth -= 1;
                self.pop_scope();

                Some(TypedStmt::ForIn {
                    var_name: var_name.clone(),
                    index_var: index_var.clone(),
                    elem_ty,
                    iterable: typed_iterable,
                    body: typed_body,
                    map_source: None,
                })
            }

            Stmt::ForRange { var_name, start, end, step, body, pos } => {
                // all three are evaluated once, before the loop, in the
                // enclosing scope. each gets checked even if an earlier one
                // failed, so one run reports every bad part. complaints, all at once.
                let mut typed_start = self.check_expr(start);
                let mut typed_end = self.check_expr(end);
                let typed_step = step.as_ref().map(|s| self.check_expr(s));
                // a sized endpoint makes the range that type: a literal endpoint takes it (`for (i in 0..n)` with n: u8)
                let range_ty = [typed_start.as_ref().map(|t| t.ty().clone()), typed_end.as_ref().map(|t| t.ty().clone())]
                    .into_iter()
                    .flatten()
                    .find(|t| t.sized_bounds().is_some())
                    .unwrap_or(Ty::Int);
                if range_ty.sized_bounds().is_some() {
                    if literal_int(start).is_some() {
                        typed_start = self.check_operand_expecting(start, &range_ty);
                    }
                    if literal_int(end).is_some() {
                        typed_end = self.check_operand_expecting(end, &range_ty);
                    }
                }
                let range_ok_ty = |t: &Ty| *t == range_ty;

                let mut ok = true;
                for (which, e) in [("start", &mut typed_start), ("end", &mut typed_end)] {
                    if let Some(te) = e {
                        if !range_ok_ty(te.ty()) {
                            self.errors.push(TypeError::RangeNotInt {
                                which,
                                found: te.ty().clone(),
                                pos: pos.clone(),
                            });
                            ok = false;
                        }
                    } else {
                        ok = false;
                    }
                }

                let range_step = match (&typed_step, step) {
                    (None, _) => Some(RangeStep::One),
                    (Some(None), _) => {
                        ok = false;
                        None
                    }
                    (Some(Some(te)), Some(src)) => {
                        let step_literal = literal_int(src).is_some() && *te.ty() == Ty::Int;
                        if !range_ok_ty(te.ty()) && !step_literal {
                            self.errors.push(TypeError::RangeNotInt {
                                which: "step",
                                found: te.ty().clone(),
                                pos: pos.clone(),
                            });
                            ok = false;
                            None
                        } else if let Some(n) = literal_int(src) {
                            if n == 0 {
                                self.errors.push(TypeError::RangeZeroStep { pos: pos.clone() });
                                ok = false;
                                None
                            } else {
                                Some(RangeStep::Const(n))
                            }
                        } else {
                            Some(RangeStep::Dynamic(Box::new(te.clone())))
                        }
                    }
                    _ => None,
                };

                self.push_scope();
                self.declare(var_name, range_ty.clone(), true, pos);
                self.loop_depth += 1;
                let typed_body = self.check_block(body);
                self.loop_depth -= 1;
                let var_assigned = self.scopes.last().and_then(|sc| sc.get(var_name.as_str())).map_or(true, |v| v.assigned);
                self.pop_scope();

                if !ok {
                    return None;
                }
                Some(TypedStmt::ForRange {
                    var_name: var_name.clone(),
                    start: typed_start?,
                    end: typed_end?,
                    step: range_step?,
                    var_assigned,
                    body: typed_body,
                })
            }

            Stmt::Return { value, pos } => {
                let typed_value = match value {
                    Some(v) => {
                        let hint = self.current_return.clone();
                        Some(self.check_expr_expecting(v, hint.as_ref())?)
                    }
                    None => None,
                };
                // compared here, in the same pass that checked the
                // expression (see `current_return`). skipped when the
                // function's inference already failed. that was reported
                // as CannotInferReturnType, and comparing to the
                // Void placeholder would only add noise. redundant noise. ugh.
                if let Some(expected) = self.current_return.clone() {
                    let found = typed_value.as_ref().map(|v| v.ty().clone()).unwrap_or(Ty::Void);
                    if !expected.accepts(&found) {
                        self.errors.push(TypeError::ReturnTypeMismatch {
                            expected,
                            found,
                            pos: pos.clone(),
                        });
                    }
                }
                Some(TypedStmt::Return { value: typed_value })
            }

            Stmt::Throw { value, pos } => {
                let typed_value = self.check_expr(value)?;
                if *typed_value.ty() != Ty::String {
                    self.errors.push(TypeError::ThrowNotString { found: typed_value.ty().clone(), pos: pos.clone() });
                    return None;
                }
                Some(TypedStmt::Throw { value: typed_value })
            }

            Stmt::Try { try_block, catch_var, catch_type, catch_block, pos } => {
                self.push_scope();
                let typed_try = self.check_block(try_block);
                self.pop_scope();

                // what a `catch` gets is the thrown STRING (the message of a
                // `throw`, or the text of a runtime error, like a div by zero)
                let catch_ty = Ty::String;
                if let Some(ann) = catch_type {
                    let declared = resolve_type_expr(ann);
                    if declared != Ty::String {
                        self.errors.push(TypeError::CatchNotString { found: declared, pos: pos.clone() });
                    }
                }

                self.push_scope();
                self.declare(catch_var, catch_ty.clone(), true, pos);
                let typed_catch = self.check_block(catch_block);
                self.pop_scope();

                Some(TypedStmt::Try {
                    try_block: typed_try,
                    catch_var: catch_var.clone(),
                    catch_ty,
                    catch_block: typed_catch,
                })
            }

            Stmt::FunctionDecl { name, params, return_type, body, exported, pos, .. } => {
                // the real return type was already resolved during
                // collect_function_signatures. for an explicit `-> Type`
                // that's just resolve_type_expr. for an omitted one it's
                // whatever infer_return_type decided. reading it back
                // from `self.functions` avoids inferring twice (and
                // possibly disagreeing with itself if it did). trust, but verify.
                let expected_return = self
                    .functions
                    .get(name)
                    .map(|sig| sig.return_type.clone())
                    .unwrap_or_else(|| return_type.as_ref().map(resolve_type_expr).unwrap_or(Ty::Void));

                // a `fn som.x` body sees the namespace's statics; params and locals start at this depth
                let saved_namespace = self.namespace_ctx.take();
                let saved_guard_body = self.guard_body_of.take();
                self.guard_body_of = guard_struct_of(name).map(|s| s.to_string());
                if let Some((ns, _)) = name.split_once('.') {
                    self.namespace_ctx = Some((ns.to_string(), self.scopes.len()));
                }
                let saved_nested_fn = std::mem::replace(&mut self.in_nested_fn, spg_parser::ast::is_lifted_fn(name));
                // a function owns its variables. one declared inside another (lifted out of it) shares the
                // owner of the function around it: it reads that function's locals as captures
                let saved_owner = self.current_owner.clone();
                if !spg_parser::ast::is_lifted_fn(name) {
                    self.current_owner = name.clone();
                }
                self.push_scope();
                for p in params {
                    self.declare(&p.name, resolve_type_expr(&p.type_ann), true, pos);
                }

                let saved_loop_depth = self.loop_depth;
                self.loop_depth = 0;
                let saved_return = self.current_return.take();
                // a `-> task<T>` body returns a plain T: the task wrapping happens at call time
                let body_return = match &expected_return {
                    Ty::Task(inner) => inner.as_ref().clone(),
                    other => other.clone(),
                };
                if !self.uninferrable_functions.contains(name) {
                    self.current_return = Some(body_return.clone());
                }
                let typed_body = self.check_block(body);
                self.current_return = saved_return;
                self.check_all_paths_return(&body.stmts, &body_return, name, pos);
                self.loop_depth = saved_loop_depth;

                self.pop_scope();
                self.in_nested_fn = saved_nested_fn;
                self.namespace_ctx = saved_namespace;
                self.guard_body_of = saved_guard_body;
                // the owner that was active while the body was checked is the one the node carries
                let owner = std::mem::replace(&mut self.current_owner, saved_owner);

                Some(TypedStmt::FunctionDecl {
                    name: name.clone(),
                    params: params.clone(),
                    return_type: expected_return,
                    body: typed_body,
                    exported: *exported,
                    captures: Vec::new(),
                    owner,
                })
            }

            Stmt::EnumDecl { type_params, .. } if !type_params.is_empty() => None,
            Stmt::EnumDecl { name, variants, values, exported, pos, .. } => {
                let fields = self.enum_fields.get(name).cloned().unwrap_or_default();
                // an enum with no finite value is already reported: its field types are not checked on top of that
                let uninhabited = self.reported_uninhabited.contains(name);
                for (index, field_tys) in fields.iter().enumerate() {
                    for ty in field_tys {
                        if !uninhabited {
                            if let Some(err) = self.field_error(name, &variants[index], ty, pos) {
                                self.errors.push(err);
                            }
                        }
                    }
                }
                // each field's shape (the text of its u64 / f32 numbers, `p` for a plain one), so printing a
                // variant reads its fields as their types say, like a struct does
                let field_shapes: Vec<Vec<String>> = fields
                    .iter()
                    .map(|tys| tys.iter().map(|ty| type_shape(ty).unwrap_or_else(|| "p".to_string())).collect())
                    .collect();
                Some(TypedStmt::EnumDecl {
                    name: name.clone(),
                    variants: variants.clone(),
                    values: values.clone(),
                    exported: *exported,
                    field_shapes,
                })
            }

            Stmt::StructDecl { type_params, .. } if !type_params.is_empty() => None,
            Stmt::StructDecl { name, fields, exported, .. } => {
                Some(TypedStmt::StructDecl { name: name.clone(), fields: fields.clone(), exported: *exported })
            }

            Stmt::Use { names, from, .. } => {
                Some(TypedStmt::Use { names: names.clone(), from: from.clone() })
            }

            // consumed by spg-modules along with every `Import`. one
            // reaching the checker means the resolver skipped it. resolver, explain yourself.
            Stmt::ReExport { .. } => {
                unreachable!("compiler bug: `public (..) from` reached the typechecker (spg-modules should have consumed it)")
            }
            Stmt::Attach { .. } => {
                unreachable!("compiler bug: `attach` reached the typechecker (spg-modules should have consumed it)")
            }

            Stmt::Assign { name, value, pos } => {
                if let Some(full) = self.namespace_member(name) {
                    return self.check_stmt(&Stmt::Assign { name: full, value: value.clone(), pos: pos.clone() });
                }
                // an empty `let x = []` takes its element type from the array assigned to it, not from its own
                let pending = self.lookup_var(name).is_some_and(|info| info.pending.is_some());
                let hint = if pending { None } else { self.lookup_var(name).map(|info| info.ty.clone()) };
                let mut typed_value = self.check_expr_expecting(value, hint.as_ref())?;
                let found_ty = typed_value.ty().clone();
                if let (true, Ty::Array(elem)) = (pending, &found_ty) {
                    self.fix_pending_elem(name, (**elem).clone());
                }
                // assigning to a captured variable is allowed: the capture is shared
                self.register_capture(name);

                match self.lookup_var(name) {
                    None => {
                        if spg_lexer::is_install_namespace(name.as_str()) {
                        // a bare `http` / `ps` (no `.member`): say what it is instead of "undefined"
                        self.errors.push(TypeError::NeedsAttach { lib: name.to_string(), pos: pos.clone() });
                    } else {
                        self.undefined_variable(name, pos);
                    }
                        None
                    }
                    Some(info) if !info.mutable => {
                        self.errors.push(TypeError::AssignToConst { name: name.clone(), pos: pos.clone() });
                        None
                    }
                    Some(info) => {
                        // while narrowed, the variable can still get anything its real type allows
                        let expected = info.narrowed_from.clone().unwrap_or_else(|| info.ty.clone());
                        let narrowed = info.narrowed_from.is_some();
                        if !expected.accepts(&found_ty) {
                            // what the types cannot prove is checked when the program runs; the rest is an error now
                            if crate::variadic::fit(&expected, &found_ty) == crate::variadic::Fit::Runtime {
                                typed_value = self.runtime_check(&expected, typed_value, pos);
                            } else {
                                self.errors.push(TypeError::AssignTypeMismatch {
                                    name: name.clone(),
                                    expected,
                                    found: found_ty,
                                    pos: pos.clone(),
                                });
                                return None;
                            }
                        }
                        if narrowed {
                            self.unnarrow(name);
                        }
                        self.mark_assigned(name);
                        Some(TypedStmt::Assign { name: name.clone(), value: typed_value })
                    }
                }
            }

            Stmt::IndexAssign { array, index, value, pos } => {
                // `x[i] = v` on `let x = []`: the value's type is the element type
                let mut early_value = None;
                if self.is_pending_array(array) {
                    let typed = self.check_expr_expecting(value, None)?;
                    if let p::Expr::Ident(var, _) = array {
                        self.fix_pending_elem(var, typed.ty().clone());
                    }
                    early_value = Some(typed);
                }
                let typed_array = self.check_expr(array)?;
                let typed_index = self.check_index_expr(typed_array.ty(), index)?;
                let elem_ty = self.index_target(typed_array.ty(), typed_index.ty(), pos)?;
                let typed_value = match early_value {
                    Some(typed) => typed,
                    None => self.check_expr_expecting(value, Some(&elem_ty))?,
                };

                if !elem_ty.accepts(typed_value.ty()) {
                    if matches!(typed_array.ty(), Ty::Map(..)) {
                        self.errors.push(TypeError::MapValueMismatch {
                            expected: elem_ty,
                            found: typed_value.ty().clone(),
                            pos: pos.clone(),
                        });
                    } else {
                        self.errors.push(TypeError::IndexAssignTypeMismatch {
                            expected: elem_ty,
                            found: typed_value.ty().clone(),
                            pos: pos.clone(),
                        });
                    }
                    return None;
                }

                Some(TypedStmt::IndexAssign { array: typed_array, index: typed_index, value: typed_value })
            }

            Stmt::IndexCompoundAssign { array, index, op, value, pos } => {
                let typed_array = self.check_expr(array)?;
                let typed_index = self.check_index_expr(typed_array.ty(), index)?;
                let elem_ty = self.index_target(typed_array.ty(), typed_index.ty(), pos)?;
                let typed_value = self.check_operand_expecting(value, &elem_ty)?;

                // `elem OP value` must both typecheck as a binary
                // operation (e.g. no string *= int) and give back the
                // element type. same rule an ordinary `x OP= value`
                // enforces for a local, just checked against elem_ty
                // instead of a variable's declared type. close enough.
                let result_ty = self.binary_result_type(op, &elem_ty, typed_value.ty(), pos)?;
                if !elem_ty.accepts(&result_ty) {
                    self.errors.push(TypeError::IndexAssignTypeMismatch {
                        expected: elem_ty,
                        found: result_ty,
                        pos: pos.clone(),
                    });
                    return None;
                }

                Some(TypedStmt::IndexCompoundAssign {
                    array: typed_array,
                    index: typed_index,
                    op: op.clone(),
                    value: typed_value,
                })
            }

            Stmt::FieldAssign { object, field, value, pos } => {
                if let Some(namespace) = self.namespace_write_target(object, field) {
                    self.errors.push(TypeError::NamespaceReadOnly { namespace, member: field.clone(), pos: pos.clone() });
                    return None;
                }
                if let Some(sname) = self.guarded_object(object) {
                    let (val, fld) = (value.clone(), field.clone());
                    let wrapped = self.wrap_guarded_write(&sname, object, field, pos, &|o| Stmt::FieldAssign {
                        object: o,
                        field: fld.clone(),
                        value: val.clone(),
                        pos: pos.clone(),
                    });
                    return self.check_stmt(&wrapped);
                }
                let typed_object = self.check_expr(object)?;
                if let Ty::TupleVar(elems) = typed_object.ty().clone() {
                    return self.tuple_var_write(object, typed_object, &elems, field, None, value, pos);
                }
                if let Ty::Tuple(items) = typed_object.ty().clone() {
                    return self.tuple_write(object, typed_object, &items, field, None, value, pos);
                }
                // a struct field's declared type is what its value is checked against (`obj.tags = [1, "a"]`)
                let hint = match typed_object.ty() {
                    Ty::Named(n) => self
                        .struct_defs
                        .get(n)
                        .and_then(|fields| fields.iter().find(|p| &p.name == field))
                        .map(|p| resolve_type_expr(&p.type_ann)),
                    _ => None,
                };
                let typed_value = self.check_expr_expecting(value, hint.as_ref())?;

                if let Some((module, native)) = self.native_object_of(typed_object.ty()) {
                    let struct_name = native.name.to_string();
                    let Some(def) = native.fields.iter().find(|f| f.name == field) else {
                        self.errors.push(TypeError::NoSuchField {
                            struct_name,
                            field: field.clone(),
                            suggestion: crate::error::closest_in(&field[..], native.fields.iter().map(|f| f.name)),
                            pos: pos.clone(),
                        });
                        return None;
                    };
                    let Some(setter) = def.set else {
                        self.errors.push(TypeError::ReadOnlyField { struct_name, field: field.clone(), pos: pos.clone() });
                        return None;
                    };
                    let call = self.lib_call(module, setter, vec![typed_object, typed_value], pos)?;
                    return Some(TypedStmt::ExprStmt(call));
                }

                let (struct_name, field_ty) = self.resolve_field(typed_object.ty(), field, pos)?;

                if !field_ty.accepts(typed_value.ty()) {
                    self.errors.push(TypeError::StructFieldTypeMismatch {
                        struct_name,
                        field: field.clone(),
                        expected: field_ty,
                        found: typed_value.ty().clone(),
                        pos: pos.clone(),
                    });
                    return None;
                }

                Some(TypedStmt::FieldAssign { object: typed_object, field: field.clone(), value: typed_value })
            }

            Stmt::FieldCompoundAssign { object, field, op, value, pos } => {
                if let Some(namespace) = self.namespace_write_target(object, field) {
                    self.errors.push(TypeError::NamespaceReadOnly { namespace, member: field.clone(), pos: pos.clone() });
                    return None;
                }
                if let Some(sname) = self.guarded_object(object) {
                    let (val, fld, opr) = (value.clone(), field.clone(), op.clone());
                    let wrapped = self.wrap_guarded_write(&sname, object, field, pos, &|o| Stmt::FieldCompoundAssign {
                        object: o,
                        field: fld.clone(),
                        op: opr.clone(),
                        value: val.clone(),
                        pos: pos.clone(),
                    });
                    return self.check_stmt(&wrapped);
                }
                let typed_object = self.check_expr(object)?;
                if let Ty::TupleVar(elems) = typed_object.ty().clone() {
                    return self.tuple_var_write(object, typed_object, &elems, field, Some(op), value, pos);
                }
                if let Ty::Tuple(items) = typed_object.ty().clone() {
                    return self.tuple_write(object, typed_object, &items, field, Some(op), value, pos);
                }
                let field_hint = match typed_object.ty() {
                    Ty::Named(n) => self
                        .struct_defs
                        .get(n)
                        .and_then(|fields| fields.iter().find(|p| &p.name == field))
                        .map(|p| resolve_type_expr(&p.type_ann)),
                    _ => None,
                };
                let typed_value = match &field_hint {
                    Some(hint) => self.check_operand_expecting(value, hint)?,
                    None => self.check_expr(value)?,
                };

                if let Some((module, native)) = self.native_object_of(typed_object.ty()) {
                    let struct_name = native.name.to_string();
                    let Some(def) = native.fields.iter().find(|f| f.name == field) else {
                        self.errors.push(TypeError::NoSuchField {
                            struct_name,
                            field: field.clone(),
                            suggestion: crate::error::closest_in(&field[..], native.fields.iter().map(|f| f.name)),
                            pos: pos.clone(),
                        });
                        return None;
                    };
                    let Some(setter) = def.set else {
                        self.errors.push(TypeError::ReadOnlyField { struct_name, field: field.clone(), pos: pos.clone() });
                        return None;
                    };
                    // the getter and the setter both take the object, but the object must be
                    // evaluated only once (it may have side effects, like `make().x += 1`).
                    // a plain name is read twice harmlessly; any other object goes through a
                    // hidden local, the same trick `when` uses for its subject.
                    let loc = SrcLoc { file: pos.file.clone(), line: pos.line, col: pos.col, len: 0, focus: 0 };
                    let object_ty = typed_object.ty().clone();
                    let (bind, target) = if is_name_path(object) {
                        (None, typed_object)
                    } else {
                        let hidden = "$compound".to_string();
                        let bind = TypedStmt::Let {
                            name: hidden.clone(),
                            ty: object_ty.clone(),
                            value: typed_object,
                            exported: false,
                        };
                        (Some(bind), TypedExpr::Ident { name: hidden, ty: object_ty })
                    };
                    let current = self.lib_call(module, def.get, vec![target.clone()], pos)?;
                    let result_ty = self.binary_result_type(op, current.ty(), typed_value.ty(), pos)?;
                    let next = TypedExpr::Binary { pos: None,
                        left: Box::new(current),
                        op: op.clone(),
                        right: Box::new(typed_value),
                        ty: result_ty,
                    };
                    let call = self.lib_call(module, setter, vec![target, next], pos)?;
                    let stmt = TypedStmt::ExprStmt(call);
                    return Some(match bind {
                        None => stmt,
                        Some(bind) => TypedStmt::Block {
                            body: TypedBlock { stmts: vec![bind, stmt], locs: vec![loc.clone(), loc], ty: Ty::Void },
                        },
                    });
                }

                let (struct_name, field_ty) = self.resolve_field(typed_object.ty(), field, pos)?;

                let result_ty = self.binary_result_type(op, &field_ty, typed_value.ty(), pos)?;
                if !field_ty.accepts(&result_ty) {
                    self.errors.push(TypeError::StructFieldTypeMismatch {
                        struct_name,
                        field: field.clone(),
                        expected: field_ty,
                        found: result_ty,
                        pos: pos.clone(),
                    });
                    return None;
                }

                Some(TypedStmt::FieldCompoundAssign {
                    object: typed_object,
                    field: field.clone(),
                    op: op.clone(),
                    value: typed_value,
                })
            }

            // `attach {}` with nothing in it: the expansion already removed it; nothing to check
            Stmt::Empty { .. } => None,

            Stmt::Break { pos } => {
                if self.loop_depth == 0 {
                    self.errors.push(TypeError::LoopControlOutsideLoop {
                        keyword: "break".to_string(),
                        pos: pos.clone(),
                    });
                    return None;
                }
                Some(TypedStmt::Break)
            }

            Stmt::Continue { pos } => {
                if self.loop_depth == 0 {
                    self.errors.push(TypeError::LoopControlOutsideLoop {
                        keyword: "continue".to_string(),
                        pos: pos.clone(),
                    });
                    return None;
                }
                Some(TypedStmt::Continue)
            }

            // `x++;` as a statement is `x += 1`: the same typed node, so the VM and the JIT
            // keep their fused paths. the `1` is int or float, following the target's type
            Stmt::ExprStmt(Expr::IncDec { target, delta, pos, .. }) => {
                if let Expr::Field { object, field, .. } = &**target {
                    if let Some(sname) = self.guarded_object(object) {
                        let is_float = self
                            .struct_defs
                            .get(&sname)
                            .and_then(|fs| fs.iter().find(|f| &f.name == field))
                            .map_or(false, |f| matches!(resolve_type_expr(&f.type_ann), Ty::Float | Ty::F32));
                        let one = if is_float {
                            Expr::FloatLit(delta.abs() as f64, pos.clone())
                        } else {
                            Expr::IntLit(delta.abs(), pos.clone())
                        };
                        let op = if *delta > 0 { BinaryOp::Add } else { BinaryOp::Sub };
                        let as_compound = Stmt::FieldCompoundAssign {
                            object: (**object).clone(),
                            field: field.clone(),
                            op,
                            value: one,
                            pos: pos.clone(),
                        };
                        return self.check_stmt(&as_compound);
                    }
                }
                let typed_target = self.check_incdec_target(target, pos)?;
                let ty = typed_target.ty().clone();
                self.check_incdec_numeric(&ty, *delta, pos)?;
                let op = if *delta > 0 { p::BinaryOp::Add } else { p::BinaryOp::Sub };
                let one = match &ty {
                    Ty::Float => TypedExpr::FloatLit(1.0),
                    Ty::F32 => TypedExpr::F32Lit(1.0),
                    t if t.sized_bounds().is_some() => TypedExpr::SizedIntLit { value: 1, ty: t.clone() },
                    _ => TypedExpr::IntLit(1),
                };
                match typed_target {
                    TypedExpr::Ident { name, ty } => {
                        let value = TypedExpr::Binary { pos: None,
                            left: Box::new(TypedExpr::Ident { name: name.clone(), ty: ty.clone() }),
                            op,
                            right: Box::new(one),
                            ty,
                        };
                        Some(TypedStmt::Assign { name, value })
                    }
                    TypedExpr::Index { array, index, .. } => {
                        Some(TypedStmt::IndexCompoundAssign { array: *array, index: *index, op, value: one })
                    }
                    TypedExpr::Field { object, field, .. } => {
                        Some(TypedStmt::FieldCompoundAssign { object: *object, field, op, value: one })
                    }
                    _ => None,
                }
            }

            Stmt::ExprStmt(expr) => {
                let typed = self.check_expr(expr)?;
                Some(TypedStmt::ExprStmt(typed))
            }
        }
    }

    fn check_block(&mut self, block: &p::Block) -> TypedBlock {
        let mut typed_stmts = Vec::new();
        let mut locs = Vec::new();
        let mut last_loc = SrcLoc::default();
        let mut last_ty = Ty::Void;

        // the functions declared directly in this block are known before any statement runs
        // (they can be called before their declaration, from inside another nested function)
        // a generic one is instantiated at its calls, like a top-level generic (it can't capture)
        for s in &block.stmts {
            if let p::Stmt::FunctionDecl { name, type_params, .. } = s {
                if !type_params.is_empty() {
                    self.generic_fns.insert(name.clone(), s.clone());
                    self.nested_generics.insert(name.clone());
                }
            }
        }
        let nested_here: Vec<String> = block
            .stmts
            .iter()
            .filter_map(|s| match s {
                p::Stmt::FunctionDecl { name, type_params, .. } if type_params.is_empty() => Some(name.clone()),
                _ => None,
            })
            .collect();
        if !nested_here.is_empty() {
            let decls: Vec<p::Stmt> = block
                .stmts
                .iter()
                .filter(|s| matches!(s, p::Stmt::FunctionDecl { type_params, .. } if type_params.is_empty()))
                .cloned()
                .collect();
            self.nested_names.extend(nested_here.iter().cloned());
            self.collect_function_signatures(&decls);
        }

        // `#> strict`: what follows a `return`/`break`/`continue`/`throw` in the
        // same block can never run (reported once per block). dead code, go home.
        let mut dead: Option<(&'static str, p::Pos)> = None;
        let mut reported = false;
        for stmt in &block.stmts {
            if let Some((keyword, pos)) = dead.take() {
                if self.strict && !reported {
                    reported = true;
                    self.errors.push(TypeError::UnreachableCode { keyword, pos });
                }
            }
            let loc = stmt_loc(stmt, &last_loc);
            last_loc = loc.clone();
            if let p::Stmt::FunctionDecl { name, type_params, .. } = stmt {
                if type_params.is_empty() {
                    self.check_nested_fn(name, stmt);
                }
                continue;
            }
            if let Some(typed) = self.check_stmt(stmt) {
                if let TypedStmt::ExprStmt(e) = &typed {
                    last_ty = e.ty().clone();
                }
                typed_stmts.push(typed);
                locs.push(loc);
            }
            match stmt {
                Stmt::Return { pos, .. } => dead = Some(("return", pos.clone())),
                Stmt::Break { pos } => dead = Some(("break", pos.clone())),
                Stmt::Continue { pos } => dead = Some(("continue", pos.clone())),
                Stmt::Throw { pos, .. } => dead = Some(("throw", pos.clone())),
                _ => {}
            }
        }

        if !nested_here.is_empty() {
            self.settle_nested_captures(&nested_here, &block.pos);
        }
        TypedBlock { stmts: typed_stmts, locs, ty: last_ty }
    }

    /// makes every instance that a type written so far asks for, and reports the bare generic names
    fn settle_generic_requests(&mut self) {
        loop {
            // oldest first: `L<L<int>>` asks for `L<int>` before `L<L<int>>`, and the outer instance needs
            // the inner one to exist when its fields are checked
            let next = GENERIC_REQUESTS.with(|r| {
                let mut r = r.borrow_mut();
                if r.is_empty() { None } else { Some(r.remove(0)) }
            });
            let Some(request) = next else { break };
            let pos = CURRENT_POS.with(|c| c.borrow().clone()).expect("set for the statement being checked");
            match request {
                GenericRequest::Bare { name } => self.errors.push(TypeError::GenericNeedsArgs { name, pos }),
                GenericRequest::Instance { base, args } => {
                    self.instantiate_generic(&base, args, &pos);
                }
            }
        }
    }

    /// makes the instance `base<args>`: a plain struct with the type parameters replaced by the
    /// arguments. returns its name, or None after reporting why it can't be made
    fn instantiate_generic(&mut self, base: &str, args: Vec<Ty>, pos: &p::Pos) -> Option<String> {
        let instance = instance_name(base, &args);
        if self.instance_base.contains_key(&instance) {
            return Some(instance);
        }
        // the same request can come from several spellings of one annotation: fail only once
        if GENERIC_FAILED.with(|f| f.borrow().contains(&instance)) {
            return None;
        }
        let too_deep = args.iter().any(|a| type_nesting(a) + 1 > MAX_STRUCT_NESTING);
        if too_deep || self.instance_base.len() >= MAX_STRUCT_INSTANCES {
            // each bigger instance has a new name, so the report is kept once per generic
            let marker = format!("too deep: {}", base);
            if GENERIC_FAILED.with(|f| f.borrow_mut().insert(marker)) {
                self.errors.push(TypeError::GenericTooDeep { name: base.to_string(), pos: pos.clone() });
            }
            // this exact instance also stands for `any` wherever its name comes back (a substituted type)
            GENERIC_FAILED.with(|f| f.borrow_mut().insert(instance));
            return None;
        }
        let failed = instance.clone();
        match self.make_instance_or_report(base, args, pos, instance) {
            Some(name) => Some(name),
            None => {
                GENERIC_FAILED.with(|f| f.borrow_mut().insert(failed));
                None
            }
        }
    }

    /// `Opt<int>`: a generic enum made concrete for one set of type arguments. the variants and their values
    /// stay the same, the field types get the arguments substituted, and the enum is lifted like any other
    fn make_enum_instance(&mut self, base: &str, args: Vec<Ty>, pos: &p::Pos, instance: String) -> Option<String> {
        let Some(Stmt::EnumDecl { type_params, variants, values, fields, .. }) = self.generic_enum_decls.get(base).cloned() else {
            return None;
        };
        if args.len() != type_params.len() {
            self.errors.push(TypeError::GenericArity { name: base.to_string(), expected: type_params.len(), found: args.len(), pos: pos.clone() });
            return None;
        }
        let mut subst: Vec<(String, TypeExpr)> = Vec::new();
        for (tp, arg) in type_params.iter().zip(args.iter()) {
            let Some(spelling) = ty_to_type_expr(arg) else {
                self.errors.push(TypeError::GenericNotInferred { function_name: base.to_string(), param: tp.name.clone(), pos: pos.clone() });
                return None;
            };
            subst.push((tp.name.clone(), spelling));
        }
        let field_tys: Vec<Vec<Ty>> = fields
            .iter()
            .map(|fs| fs.iter().map(|t| resolve_type_expr(&subst_type_expr(t, &subst))).collect())
            .collect();
        let field_shapes: Vec<Vec<String>> = field_tys
            .iter()
            .map(|tys| tys.iter().map(|ty| type_shape(ty).unwrap_or_else(|| "p".to_string())).collect())
            .collect();
        let value_ty = match values.first() {
            Some(spg_parser::ast::EnumValue::Float(_)) => Ty::Float,
            Some(spg_parser::ast::EnumValue::Str(_)) => Ty::String,
            Some(spg_parser::ast::EnumValue::Bool(_)) => Ty::Bool,
            _ => Ty::Int,
        };
        self.instance_base.insert(instance.clone(), base.to_string());
        INSTANCE_ARGS.with(|m| m.borrow_mut().insert(instance.clone(), (base.to_string(), args.clone())));
        self.enum_defs.insert(instance.clone(), variants.clone());
        self.enum_fields.insert(instance.clone(), field_tys);
        self.enum_value_tys.insert(instance.clone(), value_ty);
        self.lifted.push(TypedStmt::EnumDecl { name: instance.clone(), variants, values, exported: false, field_shapes });
        Some(instance)
    }

    fn make_instance_or_report(&mut self, base: &str, args: Vec<Ty>, pos: &p::Pos, instance: String) -> Option<String> {
        if self.generic_enum_decls.contains_key(base) {
            return self.make_enum_instance(base, args, pos, instance);
        }
        let Some(Stmt::StructDecl { type_params, fields, guarded, snapshot, .. }) = self.generic_struct_decls.get(base).cloned() else {
            // a generic that this file cannot see: report it, never drop the statement silently
            self.errors.push(TypeError::UndefinedStruct { name: base.to_string(), pos: pos.clone() });
            return None;
        };
        if args.len() != type_params.len() {
            self.errors.push(TypeError::GenericArity { name: base.to_string(), expected: type_params.len(), found: args.len(), pos: pos.clone() });
            return None;
        }
        let mut subst: Vec<(String, TypeExpr)> = Vec::new();
        for (tp, arg) in type_params.iter().zip(args.iter()) {
            if let Some(bound) = &tp.bound {
                let allowed = match bound {
                    TypeExpr::Named(n) if n == "Numeric" => numeric_tys(),
                    _ => match resolve_type_expr(bound) {
                        Ty::Union(members) => members,
                        single => vec![single],
                    },
                };
                let bound_name = match bound {
                    TypeExpr::Named(n) if n == "Numeric" => n.clone(),
                    _ => allowed.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(" | "),
                };
                if !allowed.contains(arg) {
                    self.errors.push(TypeError::GenericBound {
                        function_name: base.to_string(),
                        param: tp.name.clone(),
                        bound: allowed,
                        bound_name,
                        found: arg.clone(),
                        pos: pos.clone(),
                    });
                    return None;
                }
            }
            let Some(spelling) = ty_to_type_expr(arg) else {
                self.errors.push(TypeError::GenericNotInferred { function_name: base.to_string(), param: tp.name.clone(), pos: pos.clone() });
                return None;
            };
            subst.push((tp.name.clone(), spelling));
        }
        let inst_fields: Vec<p::Param> = fields
            .iter()
            .map(|f| {
                let mut field = f.clone();
                field.type_ann = subst_type_expr(&f.type_ann, &subst);
                field
            })
            .collect();
        self.instance_base.insert(instance.clone(), base.to_string());
        INSTANCE_ARGS.with(|m| m.borrow_mut().insert(instance.clone(), (base.to_string(), args.clone())));
        self.struct_defs.insert(instance.clone(), inst_fields.clone());
        self.report_uninhabited(Some(pos.clone()));
        self.lifted.push(TypedStmt::StructDecl { name: instance.clone(), fields: inst_fields, exported: false });
        if guarded {
            self.guarded_structs.insert(instance.clone());
            self.guard_snapshots.insert(instance.clone(), snapshot.clone());
        }

        // the methods (and guards) of the instance: the signature now, the body when the
        // program is otherwise checked. their own `T` is bound to this instance's argument
        let bindings: Vec<(String, Ty)> = type_params.iter().map(|tp| tp.name.clone()).zip(args.iter().cloned()).collect();
        let methods = self.generic_methods.get(base).cloned().unwrap_or_default();
        for method in methods {
            let Stmt::FunctionDecl { name, type_params: own, .. } = &method else { continue };
            let member = name.split_once('.').map(|(_, rest)| rest.to_string()).unwrap_or_default();
            let mut decl = method.clone();
            if let Stmt::FunctionDecl { name, type_params, .. } = &mut decl {
                *name = format!("{}.{}", instance, member);
                if !own.is_empty() {
                    // its own type parameters are inferred at each call: the instance's arguments are fixed now
                    let fn_name = format!("{}.{}", instance, member);
                    self.generic_fn_fixed.insert(fn_name.clone(), bindings.clone());
                    self.generic_fns.insert(fn_name, decl);
                    continue;
                }
                type_params.clear();
            }
            bind(&bindings);
            self.collect_function_signatures(std::slice::from_ref(&decl));
            unbind(bindings.len());
            // the parameters' type expressions are read again at each call, outside any scope:
            // they must already name the instance's types
            let sig_name = format!("{}.{}", instance, member);
            if let Some(sig) = self.functions.get_mut(&sig_name) {
                for param in sig.params.iter_mut() {
                    param.type_ann = subst_type_expr(&param.type_ann, &subst);
                }
            }
            self.pending_methods.push((decl, bindings.clone()));
        }
        Some(instance)
    }

    /// checks the methods of the instances made so far, with their type parameters in scope
    fn settle_generic_methods(&mut self) {
        while let Some((decl, bindings)) = self.pending_methods.pop() {
            bind(&bindings);
            let typed = self.check_stmt(&decl);
            unbind(bindings.len());
            if let Some(typed) = typed {
                self.lifted.push(typed);
            }
        }
    }

    /// `Box { value: 3 }` for a generic `Box`. the annotation, when it names an instance of
    /// `Box`, decides the arguments (and the values are checked against them). otherwise the
    /// arguments come from the values' types
    fn check_generic_literal(
        &mut self,
        base: &str,
        fields: &[(String, Expr)],
        pos: &p::Pos,
        expected: Option<&Ty>,
    ) -> Option<TypedExpr> {
        if let Some(Ty::Named(n)) = expected {
            if self.instance_base.get(n).is_some_and(|b| b == base) {
                let lit = Expr::StructLit { name: n.clone(), fields: fields.to_vec(), pos: pos.clone() };
                return self.check_expr_expecting(&lit, expected);
            }
        }
        let Some(Stmt::StructDecl { type_params, fields: decl_fields, .. }) = self.generic_struct_decls.get(base).cloned() else {
            return None;
        };
        let params: Vec<String> = type_params.iter().map(|tp| tp.name.clone()).collect();

        // the values' types, from a check whose errors are kept out for now: the literal below
        // checks the values for real and reports them once
        let before = self.errors.len();
        let mut bindings: Vec<(String, Ty)> = Vec::new();
        let mut clash = None;
        for (fname, value) in fields {
            let Some(decl) = decl_fields.iter().find(|f| &f.name == fname) else { continue };
            let Some(typed) = self.check_expr(value) else { continue };
            if let Err(c) = unify_type_param(&decl.type_ann, typed.ty(), &params, &mut bindings) {
                clash.get_or_insert(c);
            }
        }
        if self.errors.len() > before {
            return None;
        }
        self.errors.truncate(before);
        if let Some((param, first, second)) = clash {
            self.errors.push(TypeError::GenericConflict { name: base.to_string(), param, first, second, pos: pos.clone() });
            return None;
        }
        let mut args = Vec::new();
        for param in &params {
            match bindings.iter().find(|(p, _)| p == param) {
                Some((_, ty)) => args.push(ty.clone()),
                None => {
                    self.errors.push(TypeError::GenericNotInferred { function_name: base.to_string(), param: param.clone(), pos: pos.clone() });
                    return None;
                }
            }
        }
        let instance = self.instantiate_generic(base, args, pos)?;
        let lit = Expr::StructLit { name: instance, fields: fields.to_vec(), pos: pos.clone() };
        self.check_expr_expecting(&lit, expected)
    }

    /// checks a function declared inside a block, in place, so it can see the locals around it.
    /// the names it reads from those locals become its captures (a lambda frame records them)
    fn check_nested_fn(&mut self, name: &str, stmt: &p::Stmt) {
        let visible: std::collections::HashSet<String> = self.scopes.iter().flat_map(|s| s.keys().cloned()).collect();
        self.nested_visible.insert(name.to_string(), visible);
        self.lambdas.push(LambdaFrame { base: self.scopes.len(), captures: Vec::new() });
        self.nested_stack.push(name.to_string());
        let typed = self.check_stmt(stmt);
        self.nested_stack.pop();
        let frame = self.lambdas.pop().expect("the frame pushed above");
        self.nested_declared.insert(name.to_string());
        self.nested_captures.insert(name.to_string(), frame.captures.into_iter().map(|(n, _)| n).collect());
        if let Some(typed) = typed {
            self.lifted.push(typed);
        }
    }

    /// a call to a function declared in this file's blocks. from a block's own statements it must
    /// come after the declaration (its captures have to exist there); from another nested body it
    /// may come any time, and its captures are added to that body when the block settles
    fn note_nested_call(&mut self, name: &str, pos: &p::Pos) {
        if !self.nested_names.contains(name) {
            return;
        }
        match self.nested_stack.last().cloned() {
            Some(caller) => {
                self.pending_calls.entry(caller).or_default().insert(name.to_string());
            }
            None => {
                if !self.nested_declared.contains(name) {
                    self.errors.push(TypeError::NestedCalledBeforeDeclaration { name: name.to_string(), pos: pos.clone() });
                    return;
                }
            }
        }
        if let Some(caps) = self.nested_captures.get(name).cloned() {
            for c in caps {
                self.register_capture(&c);
            }
        }
    }

    /// when every function of a block is checked: a nested body that calls a sibling takes the
    /// sibling's captures too (repeated until nothing changes, so chains of calls work)
    fn settle_nested_captures(&mut self, names: &[String], pos: &p::Pos) {
        loop {
            let mut changed = false;
            for m in names {
                let callees: Vec<String> = self.pending_calls.get(m).map(|set| set.iter().cloned().collect()).unwrap_or_default();
                for l in callees {
                    let caps = self.nested_captures.get(&l).cloned().unwrap_or_default();
                    for c in caps {
                        if self.nested_captures.get(m).is_some_and(|v| v.contains(&c)) {
                            continue;
                        }
                        // the capture must already exist where `m` is declared
                        if !self.nested_visible.get(m).is_some_and(|v| v.contains(&c)) {
                            self.errors.push(TypeError::UndefinedVariable { name: c.clone(), pos: pos.clone(), suggestion: None });
                            continue;
                        }
                        self.nested_captures.entry(m.clone()).or_default().push(c.clone());
                        self.register_capture(&c);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// a non-void function must return on EVERY possible path.
    /// (return TYPES are checked separately, at each `return`). real flow analysis: if/else needs both branches to always
    /// return. while/for never guarantee one, since the body can run
    /// zero times. try/catch needs both try and catch to return. fair.
    fn check_all_paths_return(&mut self, stmts: &[Stmt], expected: &Ty, fn_name: &str, pos: &p::Pos) {
        // inference already failed and reported CannotInferReturnType for
        // this function. skip the normal comparison to the Void
        // placeholder, it'd only add confusing, redundant noise
        if self.uninferrable_functions.contains(fn_name) {
            return;
        }

        if *expected != Ty::Void && !always_returns(stmts, &self.exhaustive_matches) {
            self.errors.push(TypeError::MissingReturn {
                function_name: fn_name.to_string(),
                expected: expected.clone(),
                pos: pos.clone(),
            });
        }
    }

    /// lightweight inference, only used by `collect_return_types_in_stmts`:
    /// reuses check_expr's logic but throws away the typed node, keeping just
    /// the resolved Ty. the caller throws away its errors
    /// (`infer_return_type` snapshots/restores `self.errors`), so it can
    /// never double-report. no echoes here.
    fn infer_expr_ty(&mut self, expr: &Expr) -> Ty {
        self.check_expr(expr).map(|e| e.ty().clone()).unwrap_or(Ty::Void)
    }

    // maps (the hash people)

    /// map keys must hash: int, string, bool or an enum. never float, array, struct.
    /// the index of `container[index]`: a literal takes the map's key type (`m[1]` with `map<u8, ...>`)
    /// the position a tuple access names (`t.0`): the field name must be a number below the arity
    /// `t.N` and `t.-k` on a variadic tuple. `t.N` is fixed only before the first variadic element: after it the
    /// position depends on the length, so it is refused here. `t.-k` is counted from the end of the whole tuple:
    /// its type is exact when the last k elements are fixed (or k is 1 and the last element takes at least one
    /// item), and otherwise the union of the element types. the run time checks the tuple has k items
    fn tuple_var_read(&mut self, object: TypedExpr, elems: &[(Ty, crate::variadic::Repeat)], field: &str, pos: &p::Pos) -> Option<TypedExpr> {
        use crate::variadic::Repeat;
        let object_ty = object.ty().clone();
        if let Some(rest) = field.strip_prefix('-') {
            let Ok(k) = rest.parse::<usize>() else {
                self.errors.push(TypeError::TupleFieldName { field: field.to_string(), ty: object_ty, pos: pos.clone() });
                return None;
            };
            if k == 0 {
                self.errors.push(TypeError::TupleFieldName { field: field.to_string(), ty: object_ty, pos: pos.clone() });
                return None;
            }
            let exact = exact_from_end(elems, k);
            let ty = exact.unwrap_or_else(|| union_of(elems.iter().map(|(t, _)| t.clone()).collect()));
            return Some(TypedExpr::TupleFromEnd { value: Box::new(object), k, ty });
        }
        let Ok(index) = field.parse::<usize>() else {
            self.errors.push(TypeError::TupleFieldName { field: field.to_string(), ty: object_ty, pos: pos.clone() });
            return None;
        };
        let prefix = elems.iter().take_while(|(_, r)| *r == Repeat::Once).count();
        if index < prefix {
            return Some(TypedExpr::Index {
                pos: None,
                array: Box::new(object),
                index: Box::new(TypedExpr::IntLit(index as i64)),
                ty: elems[index].0.clone(),
            });
        }
        self.errors.push(TypeError::TupleVarPosition { index, ty: object_ty, pos: pos.clone() });
        None
    }

    /// `t.N = v` and `t.-k = v` on a variadic tuple. a fixed position before the first variadic element is written as
    /// in a fixed tuple. a position counted from the end is written only where its type is exact (see
    /// exact_from_end), with `=`: then the value keeps the tuple's pattern. anything else is refused (E0236)
    fn tuple_var_write(
        &mut self,
        place: &Expr,
        object: TypedExpr,
        elems: &[(Ty, crate::variadic::Repeat)],
        field: &str,
        op: Option<&BinaryOp>,
        value: &Expr,
        pos: &p::Pos,
    ) -> Option<TypedStmt> {
        use crate::variadic::Repeat;
        let object_ty = object.ty().clone();
        let prefix: Vec<Ty> = elems.iter().take_while(|(_, r)| *r == Repeat::Once).map(|(t, _)| t.clone()).collect();
        if let Ok(index) = field.parse::<usize>() {
            if index >= prefix.len() {
                self.errors.push(TypeError::TupleVarPosition { index, ty: object_ty, pos: pos.clone() });
                return None;
            }
            return self.tuple_write(place, object, &prefix, field, op, value, pos);
        }
        if let Some(k) = field.strip_prefix('-').and_then(|r| r.parse::<usize>().ok()).filter(|k| *k > 0) {
            if let (Some(exact), None) = (exact_from_end(elems, k), op) {
                if !is_simple_place(place) {
                    self.errors.push(TypeError::TupleNotPlace { pos: pos.clone() });
                    return None;
                }
                let typed_value = self.check_expr_expecting(value, Some(&exact))?;
                if !exact.accepts(typed_value.ty()) {
                    self.errors.push(TypeError::AnnotationMismatch {
                        expected: exact,
                        found: typed_value.ty().clone(),
                        pos: pos.clone(),
                    });
                    return None;
                }
                return Some(TypedStmt::TupleSetFromEnd { target: object, k, value: typed_value });
            }
        }
        self.errors.push(TypeError::TupleVarWrite { ty: object_ty, pos: pos.clone() });
        None
    }

    fn tuple_position(&mut self, object: &Ty, items: &[Ty], field: &str, pos: &p::Pos) -> Option<usize> {
        let Ok(index) = field.parse::<usize>() else {
            self.errors.push(TypeError::TupleFieldName { field: field.to_string(), ty: object.clone(), pos: pos.clone() });
            return None;
        };
        if index >= items.len() {
            self.errors.push(TypeError::TupleIndexOutOfRange {
                index,
                len: items.len(),
                ty: object.clone(),
                pos: pos.clone(),
            });
            return None;
        }
        Some(index)
    }

    /// `t.N = v` and `t.N op= v` on a tuple. the same typed nodes as an array element write, with
    /// the position as the index: the VM writes into the tuple it already holds.
    /// only a place (a variable, a field, an element) can change; a call or a literal cannot
    fn tuple_write(
        &mut self,
        place: &Expr,
        object: TypedExpr,
        items: &[Ty],
        field: &str,
        op: Option<&BinaryOp>,
        value: &Expr,
        pos: &p::Pos,
    ) -> Option<TypedStmt> {
        if !is_simple_place(place) {
            self.errors.push(TypeError::TupleNotPlace { pos: pos.clone() });
            return None;
        }
        let object_ty = object.ty().clone();
        let index = self.tuple_position(&object_ty, items, field, pos)?;
        let elem = items[index].clone();
        match op {
            None => {
                let typed_value = self.check_expr_expecting(value, Some(&elem))?;
                if !elem.accepts(typed_value.ty()) {
                    self.errors.push(TypeError::TupleItemMismatch {
                        index,
                        tuple: Ty::Tuple(items.to_vec()),
                        expected: elem,
                        found: typed_value.ty().clone(),
                        pos: pos.clone(),
                    });
                    return None;
                }
                Some(TypedStmt::IndexAssign { array: object, index: TypedExpr::IntLit(index as i64), value: typed_value })
            }
            Some(op) => {
                let typed_value = self.check_operand_expecting(value, &elem)?;
                let result_ty = self.binary_result_type(op, &elem, typed_value.ty(), pos)?;
                if !elem.accepts(&result_ty) {
                    self.errors.push(TypeError::TupleItemMismatch {
                        index,
                        tuple: Ty::Tuple(items.to_vec()),
                        expected: elem,
                        found: result_ty,
                        pos: pos.clone(),
                    });
                    return None;
                }
                Some(TypedStmt::IndexCompoundAssign {
                    array: object,
                    index: TypedExpr::IntLit(index as i64),
                    op: op.clone(),
                    value: typed_value,
                })
            }
        }
    }

    /// a value the types cannot prove fits the variadic `expected`: it is checked when the program runs. when the
    /// element types cannot be checked at run time, the error is reported here and the value is kept as it is
    fn runtime_check(&mut self, expected: &Ty, value: TypedExpr, pos: &p::Pos) -> TypedExpr {
        match crate::variadic::runtime_pattern(expected) {
            Some(codes) => TypedExpr::CheckPattern { value: Box::new(value), ty: expected.clone(), codes },
            None => {
                self.errors.push(TypeError::VariadicNoRuntime { ty: expected.clone(), pos: pos.clone() });
                value
            }
        }
    }

    fn check_index_expr(&mut self, container: &Ty, index: &Expr) -> Option<TypedExpr> {
        match container {
            Ty::Map(key, _) => self.check_operand_expecting(index, key),
            _ => self.check_expr(index),
        }
    }

    fn valid_map_key(&mut self, key: &Ty, pos: &p::Pos) -> bool {
        if let Ty::Named(n) = key {
            if self.enum_has_payload(n) {
                self.errors.push(TypeError::EnumMapKey { enum_name: n.clone(), pos: pos.clone() });
                return false;
            }
        }
        let ok = matches!(key, Ty::Int | Ty::String | Ty::Bool) || key.sized_bounds().is_some() || self.is_enum_ty(key);
        if !ok {
            self.errors.push(TypeError::MapKeyType { found: key.clone(), pos: pos.clone() });
        }
        ok
    }

    /// `container[index]` (read, assign or compound assign): the type of the
    /// element/value, or `None` after reporting. arrays want an `int` index,
    /// maps want their key type. don't mix them up.
    fn index_target(&mut self, container: &Ty, index: &Ty, pos: &p::Pos) -> Option<Ty> {
        match container {
            Ty::Array(inner) => {
                if index != &Ty::Int {
                    self.errors.push(TypeError::IndexTypeMismatch { found: index.clone(), pos: pos.clone() });
                    return None;
                }
                Some((**inner).clone())
            }
            Ty::Map(key, value) => {
                if !self.valid_map_key(key, pos) {
                    return None;
                }
                if **key != *index {
                    self.errors.push(TypeError::MapKeyMismatch {
                        expected: (**key).clone(),
                        found: index.clone(),
                        pos: pos.clone(),
                    });
                    return None;
                }
                Some((**value).clone())
            }
            other => {
                if index != &Ty::Int {
                    self.errors.push(TypeError::IndexTypeMismatch { found: index.clone(), pos: pos.clone() });
                } else {
                    self.errors.push(TypeError::NotIndexable { found: other.clone(), pos: pos.clone() });
                }
                None
            }
        }
    }

    /// `@array.push/contains/indexOf/insert/fill/concat`: the element (or the
    /// other array) must agree with the array's type. `fill`/`concat` know
    /// their own result type. an `array<void>` (the unannotated `[]`) accepts
    /// any element, same as `push` always did. chaos, but polite.
    /// `@task.all(tasks)`: the tasks must be an `array<task<T>>`, and the result is an `array<T>`
    fn check_task_all(&mut self, name: &str, args: &[&Ty], pos: &p::Pos) -> Option<Ty> {
        match args[0] {
            Ty::Array(elem) if matches!(**elem, Ty::Void) => Some(Ty::Array(Box::new(Ty::Void))),
            Ty::Array(elem) => match elem.as_ref() {
                Ty::Task(inner) => Some(Ty::Array(inner.clone())),
                _ => None,
            },
            _ => None,
        }
        .or_else(|| {
            self.errors.push(TypeError::ArgTypeMismatch {
                function_name: name.to_string(),
                param_index: 0,
                expected: Ty::Array(Box::new(Ty::Task(Box::new(Ty::Any)))),
                found: args[0].clone(),
                pos: self.builtin_spots.get(0).cloned().unwrap_or_else(|| pos.clone()),
            });
            None
        })
    }

    fn check_array_call(&mut self, id: BuiltinId, name: &str, args: &[&Ty], pos: &p::Pos) -> Option<Ty> {
        let spots = self.builtin_spots.clone();
        let mismatch = |errors: &mut Vec<TypeError>, i: usize, expected: &Ty| {
            errors.push(TypeError::ArgTypeMismatch {
                function_name: name.to_string(),
                param_index: i,
                expected: expected.clone(),
                found: args[i].clone(),
                pos: spots.get(i).cloned().unwrap_or_else(|| pos.clone()),
            });
        };
        let elem = match args[0] {
            Ty::Array(e) => (**e).clone(),
            _ => Ty::Void,
        };
        match id {
            BuiltinId::ArrayFill => {
                if !matches!(args[1], Ty::Int | Ty::Float | Ty::Bool | Ty::String) {
                    self.errors.push(TypeError::ArrayFillType { found: args[1].clone(), pos: pos.clone() });
                    return None;
                }
                Some(Ty::Array(Box::new(args[1].clone())))
            }
            BuiltinId::ArrayPick => Some(if matches!(elem, Ty::Void) { Ty::Any } else { elem.clone() }),
            BuiltinId::ArrayShuffle => Some(args[0].clone()),
            BuiltinId::ArrayConcat => {
                if args[0] != args[1] {
                    mismatch(&mut self.errors, 1, args[0]);
                    return None;
                }
                Some(if args[0].is_empty_array() { args[1].clone() } else { args[0].clone() })
            }
            _ => {
                let at = if id == BuiltinId::ArrayInsert { 2 } else { 1 };
                if !matches!(elem, Ty::Void) && elem != *args[at] {
                    mismatch(&mut self.errors, at, &elem);
                    return None;
                }
                Some(match id {
                    BuiltinId::ArrayContains => Ty::Bool,
                    BuiltinId::ArrayIndexOf => Ty::Int,
                    _ => Ty::Void, // push, insert
                })
            }
        }
    }

    /// the `@map.*` builtins: validates the key / fallback against the map's
    /// own types and returns the call's result type (`None` after reporting)
    fn check_map_call(&mut self, id: BuiltinId, name: &str, args: &[&Ty], pos: &p::Pos) -> Option<Ty> {
        let (key, value) = match args[0] {
            Ty::Map(k, v) => ((**k).clone(), (**v).clone()),
            _ => return None,
        };
        if !self.valid_map_key(&key, pos) {
            return None;
        }
        let mut ok = true;
        let spots = self.builtin_spots.clone();
        let mut want = |i: usize, expected: &Ty, errors: &mut Vec<TypeError>| {
            if args[i] != expected {
                errors.push(TypeError::ArgTypeMismatch {
                    function_name: name.to_string(),
                    param_index: i,
                    expected: expected.clone(),
                    found: args[i].clone(),
                    pos: spots.get(i).cloned().unwrap_or_else(|| pos.clone()),
                });
                ok = false;
            }
        };
        let result = match id {
            BuiltinId::MapHas | BuiltinId::MapRemove => {
                want(1, &key, &mut self.errors);
                Ty::Bool
            }
            BuiltinId::MapGet => {
                want(1, &key, &mut self.errors);
                want(2, &value, &mut self.errors);
                value.clone()
            }
            BuiltinId::MapKeysOf => {
                want(1, &value, &mut self.errors);
                Ty::Array(Box::new(key.clone()))
            }
            BuiltinId::MapSet => {
                want(1, &key, &mut self.errors);
                want(2, &value, &mut self.errors);
                Ty::Void
            }
            BuiltinId::MapLen => Ty::Int,
            BuiltinId::MapKeys => Ty::Array(Box::new(key.clone())),
            _ => Ty::Array(Box::new(value.clone())), // MapValues
        };
        if ok { Some(result) } else { None }
    }

    // expressions (the main event)

    /// `callee(args)` where `callee` is a function value: its arity and arg
    /// types get checked against the function type it has
    fn check_value_call(&mut self, callee: TypedExpr, args: &[Expr], pos: &p::Pos) -> Option<TypedExpr> {
        let (params, ret, sig) = match callee.ty() {
            Ty::Function { params, ret, sig } => (params.clone(), (**ret).clone(), sig.clone()),
            _ => {
                self.errors.push(TypeError::NotCallable { pos: pos.clone() });
                return None;
            }
        };
        // a function value with names or defaults in its signature takes named arguments and leaves
        // out the defaulted ones, exactly like a named function: the arguments are put in order here,
        // and the defaults are checked at this call, so the value itself needs nothing at run time
        let has_defaults = sig.as_ref().is_some_and(|s| s.iter().any(|p| p.default.is_some()));
        let has_names = args.iter().any(|a| matches!(a, Expr::NamedArg { .. }));
        let ordered: Vec<Expr>;
        let args: &[Expr] = match &sig {
            Some(sig) if has_names || has_defaults => {
                ordered = self.order_named_args("this function value", sig, args, pos)?;
                &ordered
            }
            None if has_names => {
                let Expr::NamedArg { name, pos: arg_pos, .. } = args.iter().find(|a| matches!(a, Expr::NamedArg { .. }))?.clone() else {
                    return None;
                };
                self.errors.push(TypeError::NamedArgNotAllowed { name, pos: arg_pos });
                return None;
            }
            _ => args,
        };
        let mut typed_args = Vec::new();
        for (i, arg) in args.iter().enumerate() {
            typed_args.push(self.check_expr_expecting(arg, params.get(i))?);
        }
        if params.len() != typed_args.len() {
            self.errors.push(TypeError::ArityMismatch {
                function_name: "this function value".to_string(),
                expected: params.len(),
                found: typed_args.len(),
                pos: pos.clone(),
            });
            return None;
        }
        for (i, (expected, arg)) in params.iter().zip(typed_args.iter()).enumerate() {
            if !ty_matches(expected, arg.ty()) {
                self.errors.push(TypeError::ArgTypeMismatch {
                    function_name: "this function value".to_string(),
                    param_index: i,
                    expected: expected.clone(),
                    found: arg.ty().clone(),
                    pos: pos.clone(),
                });
            }
        }
        Some(TypedExpr::CallValue { pos: None, callee: Box::new(callee), args: typed_args, ty: ret })
    }

    /// checks the right-hand side of `x OP= v`, `arr[i] = v`, `obj.f = v`: an int or float literal takes the
    /// target's type (a sized int or an f32), as it does in a binary operation. anything else is checked as usual
    fn check_operand_expecting(&mut self, expr: &Expr, target: &Ty) -> Option<TypedExpr> {
        if literal_int(expr).is_some() || literal_float(expr).is_some() || matches!(expr, Expr::UIntLit(..)) {
            return self.check_expr_expecting(expr, Some(target));
        }
        self.check_expr(expr)
    }

    /// checks `expr` where a type is expected. an array or map literal takes its element and key/value
    /// types from there, so `[1, "two"]` fits `array<int or string>` and `["a": [1, "x"]]` fits
    /// `map<string, array<int or string>>`. a `T?` expectation uses its `T`. anything else is checked
    /// as usual (`check_expr`), so the common path does not change
    /// `Opt.Some(3)` or `Opt.Nothing` where `Opt` is a generic enum: the same expression with the enum made
    /// concrete, `Opt<int>.Some(3)`. the type arguments come from the expected type if there is one, else from
    /// the variant's arguments. Ok(None): not a generic variant. Err: the reason was reported
    fn rewrite_generic_variant(&mut self, expr: &p::Expr, expected: Option<&Ty>) -> Result<Option<p::Expr>, ()> {
        let (callee, args, pos) = match expr {
            p::Expr::Call { callee, args, pos } => (callee.as_ref(), Some(args.as_slice()), pos),
            p::Expr::Field { pos, .. } => (expr, None, pos),
            _ => return Ok(None),
        };
        let p::Expr::Field { object, field, .. } = callee else { return Ok(None) };
        let p::Expr::Ident(base, _) = object.as_ref() else { return Ok(None) };
        if !self.generic_enum_decls.contains_key(base) || self.enum_defs.contains_key(base) {
            return Ok(None);
        }
        let Some(Stmt::EnumDecl { type_params, variants, fields, .. }) = self.generic_enum_decls.get(base).cloned() else {
            return Ok(None);
        };
        let Some(index) = variants.iter().position(|v| v == field) else {
            self.errors.push(TypeError::NoSuchVariant { enum_name: base.clone(), variant: field.clone(), variants, pos: pos.clone() });
            return Err(());
        };
        // the instance the place expects (`let o: Opt<int> = Opt.Nothing`)
        let instance = match expected {
            Some(Ty::Named(n)) if self.instance_base.get(n).is_some_and(|b| b == base) => n.clone(),
            _ => {
                let variant_fields = fields.get(index).cloned().unwrap_or_default();
                let names: Vec<String> = type_params.iter().map(|tp| tp.name.clone()).collect();
                let args = args.unwrap_or(&[]);
                if args.len() != variant_fields.len() {
                    self.errors.push(TypeError::VariantArity {
                        enum_name: base.clone(),
                        variant: field.clone(),
                        expected: variant_fields.len(),
                        found: args.len(),
                        pos: pos.clone(),
                    });
                    return Err(());
                }
                // each argument fixes the type parameters its declared field type names
                let mut bindings: Vec<(String, Ty)> = Vec::new();
                for (declared, arg) in variant_fields.iter().zip(args.iter()) {
                    let typed = self.check_expr(arg).ok_or(())?;
                    let _ = unify_type_param(declared, typed.ty(), &names, &mut bindings);
                }
                let mut targs = Vec::new();
                for tp in &type_params {
                    match bindings.iter().find(|(n, _)| n == &tp.name) {
                        Some((_, ty)) => targs.push(ty.clone()),
                        None => {
                            self.errors.push(TypeError::GenericNotInferred { function_name: base.clone(), param: tp.name.clone(), pos: pos.clone() });
                            return Err(());
                        }
                    }
                }
                let name = instance_name(base, &targs);
                if !self.enum_defs.contains_key(&name) && self.make_enum_instance(base, targs, pos, name.clone()).is_none() {
                    return Err(());
                }
                name
            }
        };
        let new_callee = p::Expr::Field {
            object: Box::new(p::Expr::Ident(instance, pos.clone())),
            field: field.clone(),
            pos: pos.clone(),
        };
        Ok(Some(match args {
            Some(args) => p::Expr::Call { callee: Box::new(new_callee), args: args.to_vec(), pos: pos.clone() },
            None => new_callee,
        }))
    }

    /// `x => body` and `(a, b) => body`: the parameters take the types of the function type the place
    /// expects (`fn(T) -> R`), and the lambda is then checked as a lambda with those types written
    fn check_short_lambda(&mut self, expr: &Expr, expected: Option<&Ty>) -> Option<TypedExpr> {
        let Expr::Lambda { params, body, pos, .. } = expr else { return self.check_expr(expr) };
        let expected = match expected {
            Some(Ty::Optional(inner)) => Some(inner.as_ref()),
            other => other,
        };
        let Some(Ty::Function { params: wanted, .. }) = expected else {
            let name = params.first().map(|p| p.name.clone()).unwrap_or_default();
            self.errors.push(TypeError::LambdaNeedsType { name, pos: pos.clone() });
            return None;
        };
        if wanted.len() != params.len() {
            self.errors.push(TypeError::ArityMismatch {
                function_name: "<lambda>".to_string(),
                expected: wanted.len(),
                found: params.len(),
                pos: pos.clone(),
            });
            return None;
        }
        let mut typed_params = Vec::new();
        for (p, ty) in params.iter().zip(wanted.iter()) {
            let Some(type_ann) = ty_to_type_expr(ty) else {
                self.errors.push(TypeError::LambdaNeedsType { name: p.name.clone(), pos: pos.clone() });
                return None;
            };
            typed_params.push(p::Param { name: p.name.clone(), type_ann, default: None, public: false });
        }
        let written = p::Expr::Lambda { params: typed_params, return_type: None, body: body.clone(), pos: pos.clone() };
        self.check_expr(&written)
    }

    fn check_expr_expecting(&mut self, expr: &Expr, expected: Option<&Ty>) -> Option<TypedExpr> {
        self.settle_generic_requests();
        if let Some(done) = take_pre_checked(&mut self.pre_checked, expr) {
            return Some(done);
        }
        match self.rewrite_generic_variant(expr, expected) {
            Ok(Some(rewritten)) => return self.check_expr_expecting(&rewritten, expected),
            Err(()) => return None,
            Ok(None) => {}
        }
        if is_short_lambda(expr) {
            return self.check_short_lambda(expr, expected);
        }
        if let Expr::StructLit { name, fields, pos } = expr {
            if self.generic_struct_decls.contains_key(name) {
                return self.check_generic_literal(name, fields, pos, expected);
            }
        }
        let target = match expected {
            Some(Ty::Optional(inner)) => inner.as_ref(),
            Some(other) => other,
            None => return self.check_expr(expr),
        };
        // a literal above i64::MAX is a u64 bit pattern when a u64 is expected; any other type is an error here
        if let Expr::UIntLit(n, pos) = expr {
            return Some(match target {
                Ty::U64 => TypedExpr::SizedIntLit { value: *n as i64, ty: Ty::U64 },
                other => {
                    self.errors.push(TypeError::UIntOutOfRange { value: *n, target: other.clone(), pos: pos.clone() });
                    match other.sized_bounds() {
                        Some(_) => TypedExpr::SizedIntLit { value: 0, ty: other.clone() },
                        None => TypedExpr::IntLit(0),
                    }
                }
            });
        }
        // an if-expression expected to be a sized int: its int-literal branch values take that type
        if let Expr::IfExpr { .. } = expr {
            if target.sized_bounds().is_some() {
                if let Some(TypedExpr::IfExpr { cond, then_branch, else_branch, ty }) = self.check_expr(expr) {
                    let (mut then_branch, mut else_branch) = (*then_branch, *else_branch);
                    let ty = if ty == Ty::Int {
                        adapt_block_tail(&mut then_branch, target);
                        adapt_block_tail(&mut else_branch, target);
                        if then_branch.ty == *target && else_branch.ty == *target { target.clone() } else { ty }
                    } else {
                        ty
                    };
                    return Some(TypedExpr::IfExpr { cond, then_branch: Box::new(then_branch), else_branch: Box::new(else_branch), ty });
                }
                return None;
            }
        }
        // `~5` for a sized type: the literal takes that type, as in `~` on a sized value
        if let Expr::Unary { op: UnaryOp::BitNot, expr: inner, .. } = expr {
            if target.sized_bounds().is_some() && is_int_literal_tree(inner) {
                let typed = self.check_expr_expecting(inner, Some(target))?;
                return Some(TypedExpr::Unary { pos: None, op: UnaryOp::BitNot, expr: Box::new(typed), ty: target.clone() });
            }
        }
        // arithmetic made only of int literals, for a sized type: each literal takes that type, as in a binary operation.
        // a shift's count keeps its own type (`1 << 63` for u64: only the 1 takes u64), so only its left side takes it
        if let Expr::Binary { left, op, right, pos } = expr {
            let shift = matches!(op, BinaryOp::Shl | BinaryOp::Shr);
            if target.sized_bounds().is_some() && (is_int_literal_tree(expr) || (shift && is_int_literal_tree(left))) {
                let typed_left = self.check_expr_expecting(left, Some(target))?;
                let typed_right = if shift { self.check_expr(right)? } else { self.check_expr_expecting(right, Some(target))? };
                let result_ty = self.binary_result_type(op, typed_left.ty(), typed_right.ty(), pos)?;
                return Some(TypedExpr::Binary { pos: None,
                    left: Box::new(typed_left),
                    op: op.clone(),
                    right: Box::new(typed_right),
                    ty: result_ty,
                });
            }
        }
        // a float literal for f32: rounded once, here. beyond f32's range is an error at the literal
        if let Ty::F32 = target {
            if let Some(v) = literal_float(expr) {
                let pos = match expr {
                    Expr::Unary { pos, .. } | Expr::FloatLit(_, pos) => pos.clone(),
                    _ => return None,
                };
                let rounded = match f32_literal(v) {
                    Some(r) => r as f64,
                    None => {
                        self.errors.push(TypeError::FloatOutOfRange { value: v, pos });
                        v
                    }
                };
                return Some(TypedExpr::F32Lit(rounded));
            }
        }
        // an int literal (`-` included) for a sized type: checked against the range, here and only here
        if let Some((lo, hi)) = target.sized_bounds() {
            if let Some(v) = literal_int(expr) {
                let pos = match expr {
                    Expr::Unary { pos, .. } | Expr::IntLit(_, pos) => pos.clone(),
                    _ => return None,
                };
                // out of range: the error is recorded, but the literal still gets its declared type,
                // so the name stays declared and no second, cascading error follows (one error, one diagnostic)
                if !(lo..=hi).contains(&v) {
                    self.errors.push(TypeError::IntOutOfRange { value: v, ty: target.clone(), pos: pos.clone() });
                }
                return Some(TypedExpr::SizedIntLit { value: v, ty: target.clone() });
            }
        }
        if let Ty::Union(members) = target {
            if literal_int(expr).is_some() && !members.contains(&Ty::Int) {
                let sized: Vec<&Ty> = members.iter().filter(|m| m.sized_bounds().is_some()).collect();
                if sized.len() == 1 {
                    let only = sized[0].clone();
                    return self.check_expr_expecting(expr, Some(&only));
                }
            }
        }
        match (expr, target) {
            // `let p: (u8, i8) = (1, 2)`: each item takes its position's type
            (Expr::Tuple(items, lit_pos), Ty::Tuple(tys)) if items.len() == tys.len() => {
                let mut typed_items = Vec::new();
                for (index, (item, item_ty)) in items.iter().zip(tys.iter()).enumerate() {
                    let t = self.check_expr_expecting(item, Some(item_ty))?;
                    if !item_ty.accepts(t.ty()) {
                        self.errors.push(TypeError::TupleItemMismatch {
                            index,
                            tuple: target.clone(),
                            expected: item_ty.clone(),
                            found: t.ty().clone(),
                            pos: lit_pos.clone(),
                        });
                        return None;
                    }
                    typed_items.push(t);
                }
                Some(TypedExpr::Tuple { items: typed_items, ty: target.clone() })
            }
            // `let t: tuple<i16..> = (1, 2, 3)`: each item takes the type of the element that takes it. a number
            // literal can be any type its value (or its float form) fits, so the split is found over the candidate
            // types of each item, and each literal is checked again with the type of its element
            (Expr::Tuple(items, _), Ty::TupleVar(elems)) => {
                // a number literal is typed only once its element is known (its value may not fit `int` at all)
                let mut typed: Vec<Option<TypedExpr>> = Vec::new();
                let mut candidates: Vec<Vec<Ty>> = Vec::new();
                for item in items {
                    match literal_candidates(item) {
                        Some(list) => {
                            typed.push(None);
                            candidates.push(list);
                        }
                        None => {
                            let t = self.check_expr(item)?;
                            candidates.push(vec![t.ty().clone()]);
                            typed.push(Some(t));
                        }
                    }
                }
                let elements = crate::variadic::elements_of(elems);
                let split = spg_parser::variadic::split_by(&elements, &candidates, &|accept: &Ty, cands: &Vec<Ty>| {
                    cands.contains(accept)
                });
                match split {
                    Some(split) => {
                        let mut out = Vec::new();
                        for (index, (item, t)) in items.iter().zip(typed.into_iter()).enumerate() {
                            match t {
                                Some(t) => out.push(t),
                                None => {
                                    let want = elements[split[index]]
                                        .accepts
                                        .iter()
                                        .find(|a| candidates[index].contains(a))
                                        .cloned()?;
                                    out.push(self.check_expr_expecting(item, Some(&want))?);
                                }
                            }
                        }
                        Some(TypedExpr::Tuple { items: out, ty: target.clone() })
                    }
                    // no split: the plain tuple, which the variadic rule then refuses or checks at run time
                    None => {
                        let mut out = Vec::new();
                        for (item, t) in items.iter().zip(typed.into_iter()) {
                            out.push(match t {
                                Some(t) => t,
                                None => self.check_expr(item)?,
                            });
                        }
                        let ty = Ty::Tuple(out.iter().map(|t| t.ty().clone()).collect());
                        Some(TypedExpr::Tuple { items: out, ty })
                    }
                }
            }
            (Expr::ArrayLit(items, lit_pos), Ty::Array(elem)) => {
                let mut typed_items = Vec::new();
                for item in items {
                    let t = self.check_expr_expecting(item, Some(elem))?;
                    if !elem.accepts(t.ty()) {
                        self.errors.push(TypeError::ArrayItemNotExpected {
                            expected: (**elem).clone(),
                            found: t.ty().clone(),
                            pos: lit_pos.clone(),
                        });
                        return None;
                    }
                    typed_items.push(t);
                }
                Some(TypedExpr::ArrayLit { items: typed_items, ty: target.clone() })
            }
            (Expr::MapLit(entries, pos), Ty::Map(kt, vt)) if !entries.is_empty() => {
                if !self.valid_map_key(kt, pos) {
                    return None;
                }
                let mut typed_entries = Vec::new();
                for (k, v) in entries {
                    let tk = self.check_expr_expecting(k, Some(kt))?;
                    if !kt.accepts(tk.ty()) {
                        self.errors.push(TypeError::MapKeyMismatch {
                            expected: (**kt).clone(),
                            found: tk.ty().clone(),
                            pos: pos.clone(),
                        });
                        return None;
                    }
                    let tv = self.check_expr_expecting(v, Some(vt))?;
                    if !vt.accepts(tv.ty()) {
                        self.errors.push(TypeError::MapValueMismatch {
                            expected: (**vt).clone(),
                            found: tv.ty().clone(),
                            pos: pos.clone(),
                        });
                        return None;
                    }
                    typed_entries.push((tk, tv));
                }
                Some(TypedExpr::MapLit { entries: typed_entries, ty: target.clone() })
            }
            _ => self.check_expr(expr),
        }
    }

    /// `x in arr` / `k in map`: lowered to the builtin that answers membership
    fn check_membership(&mut self, left: &Expr, right: &Expr, pos: &p::Pos) -> Option<TypedExpr> {
        let typed_right = self.check_expr(right)?;
        let key_hint = match typed_right.ty() {
            Ty::Array(elem) => Some((**elem).clone()),
            Ty::Map(key, _) => Some((**key).clone()),
            _ => None,
        };
        let typed_left = match &key_hint {
            Some(hint) => self.check_operand_expecting(left, hint)?,
            None => self.check_expr(left)?,
        };
        let (builtin, key_ty, name) = match typed_right.ty() {
            Ty::Array(elem) => (BuiltinId::ArrayContains, (**elem).clone(), "@array.contains"),
            Ty::Map(key, _) => (BuiltinId::MapHas, (**key).clone(), "@map.has"),
            // `x in s` on a string: is x inside s, as a substring (`"" in s` is true, as in Python)
            Ty::String => (BuiltinId::StrContains, Ty::String, "@string.contains"),
            other => {
                let right_ty = other.clone();
                self.errors.push(TypeError::InvalidOperandTypes {
                    op: "in".to_string(),
                    left: typed_left.ty().clone(),
                    right: right_ty,
                    pos: pos.clone(),
                });
                return None;
            }
        };
        if !key_ty.accepts(typed_left.ty()) {
            self.errors.push(TypeError::InvalidOperandTypes {
                op: "in".to_string(),
                left: typed_left.ty().clone(),
                right: typed_right.ty().clone(),
                pos: pos.clone(),
            });
            return None;
        }
        Some(TypedExpr::Call { pos: None,
            callee: Box::new(TypedExpr::Ident { name: name.to_string(), ty: Ty::Void }),
            args: vec![typed_right, typed_left],
            ty: Ty::Bool,
            builtin: Some(builtin),
        })
    }

    /// `@array.first(arr)` / `@array.last(arr)`: the element, or `none` for an empty array
    /// `@script.file()`, `line()`, `column()`, `func()` and `isEntry()`: facts about the call site,
    /// known when the program is checked, so each one becomes a literal here. the call's own
    /// position is the source location; the function is the owner of the body the call sits in
    fn check_script_info(&mut self, name: &str, typed_args: Vec<TypedExpr>, pos: &p::Pos) -> Option<TypedExpr> {
        if !typed_args.is_empty() {
            self.errors.push(TypeError::ArityMismatch {
                function_name: name.to_string(),
                expected: 0,
                found: typed_args.len(),
                pos: pos.clone(),
            });
            return None;
        }
        let opt_string = Ty::Optional(Box::new(Ty::String));
        Some(match name {
            "@script.file" => match &pos.file {
                Some(file) => TypedExpr::StringLit(script_path(file)),
                None => TypedExpr::NoneLit { ty: opt_string },
            },
            "@script.line" => TypedExpr::IntLit(pos.line as i64),
            "@script.column" => TypedExpr::IntLit(pos.col as i64),
            "@script.func" => {
                if self.current_owner == "main" {
                    TypedExpr::NoneLit { ty: opt_string }
                } else {
                    TypedExpr::StringLit(self.current_owner.clone())
                }
            }
            _ => {
                let entry = ENTRY_FILE.with(|e| e.borrow().clone());
                let is_entry = match (&pos.file, &entry) {
                    (Some(file), Some(entry)) => script_path(file) == script_path(entry),
                    _ => false,
                };
                TypedExpr::BoolLit(is_entry)
            }
        })
    }

    fn check_first_last(&mut self, name: &str, typed_args: Vec<TypedExpr>, pos: &p::Pos) -> Option<TypedExpr> {
        if typed_args.len() != 1 {
            self.errors.push(TypeError::ArityMismatch {
                function_name: name.to_string(),
                expected: 1,
                found: typed_args.len(),
                pos: pos.clone(),
            });
            return None;
        }
        let array = typed_args.into_iter().next()?;
        let elem = match array.ty() {
            Ty::Array(inner) => (**inner).clone(),
            other => {
                let found = other.clone();
                self.arg_mismatch(name, 0, Ty::AnyArray, found, pos);
                return None;
            }
        };
        let builtin = if name == "@array.first" { BuiltinId::ArrayFirst } else { BuiltinId::ArrayLast };
        Some(TypedExpr::Call { pos: None,
            callee: Box::new(TypedExpr::Ident { name: name.to_string(), ty: Ty::Void }),
            args: vec![array],
            ty: Ty::Optional(Box::new(elem)),
            builtin: Some(builtin),
        })
    }

    /// `@map.map(m, fn(k: K, v: V) -> U)` gives `map<K, U>`. `@map.filter(m, fn(k: K, v: V) -> bool)`
    /// keeps the entries where `f` gives true. both go in insertion order
    fn check_map_fn(&mut self, name: &str, typed_args: Vec<TypedExpr>, pos: &p::Pos) -> Option<TypedExpr> {
        let kind = if name == "@map.map" { MapFnKind::Map } else { MapFnKind::Filter };
        if typed_args.len() != 2 {
            self.errors.push(TypeError::ArityMismatch {
                function_name: name.to_string(),
                expected: 2,
                found: typed_args.len(),
                pos: pos.clone(),
            });
            return None;
        }
        let mut args = typed_args.into_iter();
        let map = args.next()?;
        let func = args.next()?;
        let (key_ty, val_ty) = match map.ty() {
            Ty::Map(k, v) => ((**k).clone(), (**v).clone()),
            other => {
                let found = other.clone();
                self.arg_mismatch(name, 0, Ty::AnyMap, found, pos);
                return None;
            }
        };
        let (params, ret) = match func.ty() {
            Ty::Function { params, ret, .. } => (params.clone(), (**ret).clone()),
            other => {
                let found = other.clone();
                let expected = Ty::Function { params: vec![key_ty.clone(), val_ty.clone()], ret: Box::new(Ty::Any), sig: None };
                self.arg_mismatch(name, 1, expected, found, pos);
                return None;
            }
        };
        let entry_params = vec![key_ty.clone(), val_ty.clone()];
        let out_ty = match kind {
            MapFnKind::Map => {
                if params != entry_params {
                    let expected = Ty::Function { params: entry_params, ret: Box::new(ret.clone()), sig: None };
                    self.arg_mismatch(name, 1, expected, func.ty().clone(), pos);
                    return None;
                }
                Ty::Map(Box::new(key_ty), Box::new(ret))
            }
            MapFnKind::Filter => {
                if params != entry_params || ret != Ty::Bool {
                    let expected = Ty::Function { params: entry_params, ret: Box::new(Ty::Bool), sig: None };
                    self.arg_mismatch(name, 1, expected, func.ty().clone(), pos);
                    return None;
                }
                Ty::Map(Box::new(key_ty), Box::new(val_ty))
            }
        };
        Some(TypedExpr::MapFn { kind, map: Box::new(map), func: Box::new(func), ty: out_ty })
    }

    /// `@array.map(arr, f)` gives `U[]` when `f: (T) -> U`. `@array.filter(arr, f)`
    /// keeps the elements where `f` gives true. `@array.reduce(arr, f, init)` folds
    /// with `f: (A, T) -> A`, starting from `init`
    fn check_array_fn(&mut self, name: &str, typed_args: Vec<TypedExpr>, pos: &p::Pos) -> Option<TypedExpr> {
        let (kind, arity) = match name {
            "@array.map" => (ArrayFnKind::Map, 2),
            "@array.filter" => (ArrayFnKind::Filter, 2),
            _ => (ArrayFnKind::Reduce, 3),
        };
        if typed_args.len() != arity {
            self.errors.push(TypeError::ArityMismatch {
                function_name: name.to_string(),
                expected: arity,
                found: typed_args.len(),
                pos: pos.clone(),
            });
            return None;
        }
        let mut args = typed_args.into_iter();
        let array = args.next()?;
        let func = args.next()?;
        let init = if kind == ArrayFnKind::Reduce { args.next() } else { None };

        let elem = match array.ty() {
            Ty::Array(inner) => (**inner).clone(),
            other => {
                let found = other.clone();
                self.arg_mismatch(name, 0, Ty::AnyArray, found, pos);
                return None;
            }
        };
        let (params, ret) = match func.ty() {
            Ty::Function { params, ret, .. } => (params.clone(), (**ret).clone()),
            other => {
                let found = other.clone();
                let expected = Ty::Function { params: vec![elem.clone()], ret: Box::new(Ty::Any), sig: None };
                self.arg_mismatch(name, 1, expected, found, pos);
                return None;
            }
        };

        let (ty, init) = match kind {
            ArrayFnKind::Map => {
                if params != vec![elem.clone()] {
                    let expected = Ty::Function { params: vec![elem.clone()], ret: Box::new(ret.clone()), sig: None };
                    self.arg_mismatch(name, 1, expected, func.ty().clone(), pos);
                    return None;
                }
                (Ty::Array(Box::new(ret)), None)
            }
            ArrayFnKind::Filter => {
                if params != vec![elem.clone()] || ret != Ty::Bool {
                    let expected = Ty::Function { params: vec![elem.clone()], ret: Box::new(Ty::Bool), sig: None };
                    self.arg_mismatch(name, 1, expected, func.ty().clone(), pos);
                    return None;
                }
                (Ty::Array(Box::new(elem)), None)
            }
            ArrayFnKind::Reduce => {
                let init = init?;
                let acc = init.ty().clone();
                if params != vec![acc.clone(), elem.clone()] || ret != acc {
                    let expected = Ty::Function { params: vec![acc.clone(), elem.clone()], ret: Box::new(acc.clone()), sig: None };
                    self.arg_mismatch(name, 1, expected, func.ty().clone(), pos);
                    return None;
                }
                (acc, Some(Box::new(init)))
            }
        };
        Some(TypedExpr::ArrayFn { kind, array: Box::new(array), func: Box::new(func), init, ty })
    }

    fn arg_mismatch(&mut self, name: &str, param_index: usize, expected: Ty, found: Ty, pos: &p::Pos) {
        self.errors.push(TypeError::ArgTypeMismatch {
            function_name: name.to_string(),
            param_index,
            expected,
            found,
            pos: self.builtin_spots.get(param_index).cloned().unwrap_or_else(|| pos.clone()),
        });
    }

    /// the typed place a `++`/`--` works on: a variable, an array element or a
    /// struct field. same rules as the plain assignment to that place
    fn check_incdec_target(&mut self, target: &Expr, pos: &p::Pos) -> Option<TypedExpr> {
        match target {
            Expr::Ident(name, npos) => {
                self.register_capture(name);
                let found = self.lookup_var(name).map(|info| (info.mutable, info.ty.clone()));
                let (mutable, ty) = match found {
                    Some(found) => found,
                    None => {
                        self.undefined_variable(name, npos);
                        return None;
                    }
                };
                if !mutable {
                    self.errors.push(TypeError::AssignToConst { name: name.clone(), pos: npos.clone() });
                    return None;
                }
                self.mark_assigned(name);
                Some(TypedExpr::Ident { name: name.clone(), ty })
            }
            Expr::Index { array, index, pos: ipos } => {
                let typed_array = self.check_expr(array)?;
                let typed_index = self.check_index_expr(typed_array.ty(), index)?;
                let elem_ty = self.index_target(typed_array.ty(), typed_index.ty(), ipos)?;
                Some(TypedExpr::Index { pos: None, array: Box::new(typed_array), index: Box::new(typed_index), ty: elem_ty })
            }
            Expr::Field { object, field, pos: fpos } => {
                let typed_object = self.check_expr(object)?;
                if matches!(typed_object.ty(), Ty::Tuple(_) | Ty::TupleVar(_)) {
                    self.errors.push(TypeError::IncDecTarget { pos: pos.clone() });
                    return None;
                }
                if self.native_object_of(typed_object.ty()).is_some() {
                    self.errors.push(TypeError::IncDecTarget { pos: pos.clone() });
                    return None;
                }
                let (_, field_ty) = self.resolve_field(typed_object.ty(), field, fpos)?;
                Some(TypedExpr::Field { object: Box::new(typed_object), field: field.clone(), ty: field_ty })
            }
            _ => {
                self.errors.push(TypeError::IncDecTarget { pos: pos.clone() });
                None
            }
        }
    }

    /// `++`/`--` only count int and float
    fn check_incdec_numeric(&mut self, ty: &Ty, delta: i64, pos: &p::Pos) -> Option<()> {
        if matches!(ty, Ty::Int | Ty::Float | Ty::F32) || ty.sized_bounds().is_some() {
            return Some(());
        }
        let op_text = if delta > 0 { "++" } else { "--" };
        self.errors.push(TypeError::InvalidOperandTypes {
            op: op_text.to_string(),
            left: ty.clone(),
            right: ty.clone(),
            pos: pos.clone(),
        });
        None
    }

    /// `int::max` and friends: the property is a constant, so it becomes a literal
    /// right here (the compiler never sees a property). the list is the whole API.
    fn check_type_prop(&mut self, ty: &str, name: &str, pos: &p::Pos) -> Option<TypedExpr> {
        let value = match (ty, name) {
            // `int::methods`: the native methods of the type, then the user ones in `add` order.
            // a snapshot: an array of names, the same every time it is read
            (_, "methods") if spg_parser::ast::is_value_type_name(ty) => {
                // the type's own table entry: its ty, and its built-in method names (none for the sized ones)
                let vty = value_type_of(ty).expect("a value type name has a type");
                let mut names = native_method_names(&vty);
                // `f64` is the float conversion under its other name: listed wherever `float` is
                if names.iter().any(|n| n == "float") {
                    names.push("f64".to_string());
                    names.sort();
                }
                let prefix = format!("{}.", ty);
                let mut user: Vec<(usize, String)> = Vec::new();
                // only the ones this file can call: its own, and the exported ones of the others
                for (k, ms) in &self.value_methods {
                    if let Some(member) = k.strip_prefix(prefix.as_str()) {
                        user.extend(
                            ms.iter()
                                .filter(|m| m.exported || m.file == pos.file)
                                .map(|m| (m.seq, member.to_string())),
                        );
                    }
                }
                user.sort();
                names.extend(user.into_iter().map(|(_, n)| n));
                let items = names.into_iter().map(TypedExpr::StringLit).collect();
                TypedExpr::ArrayLit { items, ty: Ty::Array(Box::new(Ty::String)) }
            }
            // `array::methods`: the native array functions, sorted. a snapshot, like the others.
            ("array", "methods") => {
                let items = native_array_method_names().into_iter().map(TypedExpr::StringLit).collect();
                TypedExpr::ArrayLit { items, ty: Ty::Array(Box::new(Ty::String)) }
            }
            ("int", "bits") => TypedExpr::IntLit(64),
            // sized ints: their range, typed as that type. `u64::max` is i64::MAX, the u64 range of this phase
            ("i8", "max") | ("i8", "min") | ("i16", "max") | ("i16", "min") | ("i32", "max") | ("i32", "min")
            | ("u8", "max") | ("u8", "min") | ("u16", "max") | ("u16", "min") | ("u32", "max") | ("u32", "min")
            | ("u64", "max") | ("u64", "min") => {
                let sty = match ty { "i8" => Ty::I8, "i16" => Ty::I16, "i32" => Ty::I32, "u8" => Ty::U8, "u16" => Ty::U16, "u32" => Ty::U32, _ => Ty::U64 };
                // u64::max is u64::MAX: all bits set (-1 as i64), not the int range's top
                let value = match (sty.clone(), name) {
                    (Ty::U64, "max") => -1,
                    _ => {
                        let (lo, hi) = sty.sized_bounds().expect("a sized type has a range");
                        if name == "max" { hi } else { lo }
                    }
                };
                TypedExpr::SizedIntLit { value, ty: sty }
            }
            ("i8", "bits") => TypedExpr::IntLit(8),
            ("i16", "bits") => TypedExpr::IntLit(16),
            ("i32", "bits") => TypedExpr::IntLit(32),
            ("u8", "bits") => TypedExpr::IntLit(8),
            ("u16", "bits") => TypedExpr::IntLit(16),
            ("u32", "bits") => TypedExpr::IntLit(32),
            ("u64", "bits") => TypedExpr::IntLit(64),
            // f32: the values of f32 itself, already single precision
            ("f32", "max") => TypedExpr::F32Lit(f32::MAX as f64),
            ("f32", "min") => TypedExpr::F32Lit(f32::MIN as f64), // most negative, like float::min
            ("f32", "epsilon") => TypedExpr::F32Lit(f32::EPSILON as f64),
            ("f32", "inf") => TypedExpr::F32Lit(f64::INFINITY),
            ("f32", "nan") => TypedExpr::F32Lit(f64::NAN),
            // the characters of text: plain strings, so `in` and `for` work on them directly
            ("string", "newline") => TypedExpr::StringLit("\n".to_string()),
            ("string", "tab") => TypedExpr::StringLit("\t".to_string()),
            ("string", "empty") => TypedExpr::StringLit(String::new()),
            ("string", "digits") => TypedExpr::StringLit("0123456789".to_string()),
            ("string", "lower") => TypedExpr::StringLit("abcdefghijklmnopqrstuvwxyz".to_string()),
            ("string", "upper") => TypedExpr::StringLit("ABCDEFGHIJKLMNOPQRSTUVWXYZ".to_string()),
            ("int", "max") => TypedExpr::IntLit(i64::MAX),
            ("int", "min") => TypedExpr::IntLit(i64::MIN),
            ("float", "max") => TypedExpr::FloatLit(f64::MAX),
            ("float", "min") => TypedExpr::FloatLit(f64::MIN), // most negative, like int::min
            ("float", "epsilon") => TypedExpr::FloatLit(f64::EPSILON),
            ("float", "inf") => TypedExpr::FloatLit(f64::INFINITY),
            ("float", "nan") => TypedExpr::FloatLit(f64::NAN),
            _ => {
                self.errors.push(TypeError::UnknownTypeProperty {
                    ty: ty.to_string(),
                    name: name.to_string(),
                    pos: pos.clone(),
                });
                return None;
            }
        };
        Some(value)
    }

    fn check_expr(&mut self, expr: &Expr) -> Option<TypedExpr> {
        if let Some(done) = take_pre_checked(&mut self.pre_checked, expr) {
            return Some(done);
        }
        match self.rewrite_generic_variant(expr, None) {
            Ok(Some(rewritten)) => return self.check_expr(&rewritten),
            Err(()) => return None,
            Ok(None) => {}
        }
        let result = self.check_expr_inner(expr);
        // a user function or method can write to any struct field it reaches, so the
        // field facts go once the call's arguments have been checked (builtins like `print` keep them)
        if let Expr::Call { callee, .. } = expr {
            if self.call_may_write(callee) {
                self.drop_path_narrowings(None);
            }
        }
        result
    }

    fn check_expr_inner(&mut self, expr: &Expr) -> Option<TypedExpr> {
        let typed = self.check_expr_kind(expr)?;
        // the operations that can fail at run time remember the span of the source expression, so
        // a run-time error can point its caret at `a / b` or `arr[i]` and not at the whole statement
        let at = match expr {
            Expr::Binary { pos, .. } | Expr::Call { pos, .. } | Expr::Index { pos, .. } | Expr::Unary { pos, .. } => Some(pos),
            _ => None,
        };
        Some(match (typed, at) {
            (TypedExpr::Binary { left, op, right, ty, .. }, Some(pos)) => {
                TypedExpr::Binary { left, op, right, ty, pos: Some(expr_src_loc(pos)) }
            }
            (TypedExpr::Call { callee, args, ty, builtin, .. }, Some(pos)) => {
                TypedExpr::Call { callee, args, ty, builtin, pos: Some(expr_src_loc(pos)) }
            }
            (TypedExpr::CallValue { callee, args, ty, .. }, Some(pos)) => {
                TypedExpr::CallValue { callee, args, ty, pos: Some(expr_src_loc(pos)) }
            }
            (TypedExpr::Index { array, index, ty, .. }, Some(pos)) => {
                TypedExpr::Index { array, index, ty, pos: Some(expr_src_loc(pos)) }
            }
            (TypedExpr::Unary { op, expr, ty, .. }, Some(pos)) => {
                TypedExpr::Unary { op, expr, ty, pos: Some(expr_src_loc(pos)) }
            }
            (other, _) => other,
        })
    }

    fn check_expr_kind(&mut self, expr: &Expr) -> Option<TypedExpr> {
        self.settle_generic_requests();
        match expr {
            Expr::TypeProp { ty, name, pos } => self.check_type_prop(ty, name, pos),
            // a curly that survived the expansion (see spg-parser curly.rs): it sits where it can't expand
            // no type to give it: the error stops this expression's check, so nothing cascades
            Expr::Curly(_, pos) => {
                self.errors.push(TypeError::CurlyOutOfPlace { pos: pos.clone() });
                None
            }
            Expr::IntLit(n, _) => Some(TypedExpr::IntLit(*n)),
            // without a u64 expected, it is an error: the value does not fit an int
            Expr::UIntLit(n, pos) => {
                self.errors.push(TypeError::UIntOutOfRange { value: *n, target: Ty::Int, pos: pos.clone() });
                Some(TypedExpr::IntLit(0))
            }
            Expr::FloatLit(f, _) => Some(TypedExpr::FloatLit(*f)),
            Expr::StringLit(s, _) => Some(TypedExpr::StringLit(s.clone())),
            Expr::BoolLit(b, _) => Some(TypedExpr::BoolLit(*b)),
            Expr::NoneLit(_) => Some(TypedExpr::NoneLit { ty: Ty::NoneLit }),

            // `(a, b)`: a tuple of the types its items have
            Expr::Tuple(items, _) => {
                let mut typed_items = Vec::new();
                for item in items {
                    typed_items.push(self.check_expr(item)?);
                }
                let ty = Ty::Tuple(typed_items.iter().map(|t| t.ty().clone()).collect());
                Some(TypedExpr::Tuple { items: typed_items, ty })
            }

            // one name of `let (a, b) = v`: position `index` of the hidden value. a tuple must have
            // exactly `arity` positions; an array is indexed as it always was
            Expr::Element { object, index, arity, open, pos } => {
                let typed_object = self.check_expr(object)?;
                // a variadic tuple: the names before a rest name must be fixed positions (before its first variadic element)
                if let Ty::TupleVar(elems) = typed_object.ty().clone() {
                    if !*open {
                        self.errors.push(TypeError::TupleVarDestructure { ty: typed_object.ty().clone(), pos: pos.clone() });
                        return None;
                    }
                    let prefix = elems.iter().take_while(|(_, r)| *r == crate::variadic::Repeat::Once).count();
                    if *index >= prefix {
                        self.errors.push(TypeError::TupleVarPosition {
                            index: *index,
                            ty: typed_object.ty().clone(),
                            pos: pos.clone(),
                        });
                        return None;
                    }
                    return Some(TypedExpr::Index {
                        pos: None,
                        array: Box::new(typed_object),
                        index: Box::new(TypedExpr::IntLit(*index as i64)),
                        ty: elems[*index].0.clone(),
                    });
                }
                if let Ty::Tuple(items) = typed_object.ty().clone() {
                    // with a rest name, at least the names before it must be there
                    let fits = if *open { items.len() >= *arity } else { items.len() == *arity };
                    if !fits {
                        // one name per Element: the mismatch is reported once, at the first of them
                        let reported = self.errors.iter().any(|e| {
                            matches!(e, TypeError::TupleArity { pos: p, .. } if p.line == pos.line && p.col == pos.col)
                        });
                        if !reported {
                            self.errors.push(TypeError::TupleArity {
                                expected: items.len(),
                                found: *arity,
                                ty: typed_object.ty().clone(),
                                pos: pos.clone(),
                            });
                        }
                        return None;
                    }
                    let ty = items[*index].clone();
                    return Some(TypedExpr::Index {
                        pos: None,
                        array: Box::new(typed_object),
                        index: Box::new(TypedExpr::IntLit(*index as i64)),
                        ty,
                    });
                }
                let elem_ty = self.index_target(typed_object.ty(), &Ty::Int, pos)?;
                Some(TypedExpr::Index {
                    pos: None,
                    array: Box::new(typed_object),
                    index: Box::new(TypedExpr::IntLit(*index as i64)),
                    ty: elem_ty,
                })
            }

            // `rest..` in `let (first, rest..) = t`: the positions from `start` on. the type keeps the pattern of the
            // rest: a variadic tuple's rest is variadic, and only a fixed prefix can be cut off (see Element)
            Expr::Slice { object, start, pos } => {
                let typed_object = self.check_expr(object)?;
                let rest = match typed_object.ty().clone() {
                    Ty::Tuple(items) => {
                        if *start > items.len() {
                            self.errors.push(TypeError::TupleArity {
                                expected: items.len(),
                                found: *start,
                                ty: typed_object.ty().clone(),
                                pos: pos.clone(),
                            });
                            return None;
                        }
                        Ty::Tuple(items[*start..].to_vec())
                    }
                    Ty::TupleVar(elems) => {
                        let prefix = elems.iter().take_while(|(_, r)| *r == crate::variadic::Repeat::Once).count();
                        if *start > prefix {
                            self.errors.push(TypeError::TupleVarPosition {
                                index: *start,
                                ty: typed_object.ty().clone(),
                                pos: pos.clone(),
                            });
                            return None;
                        }
                        let tail = elems[*start..].to_vec();
                        if tail.iter().all(|(_, r)| *r == crate::variadic::Repeat::Once) {
                            Ty::Tuple(tail.into_iter().map(|(t, _)| t).collect())
                        } else {
                            Ty::TupleVar(tail)
                        }
                    }
                    other => {
                        self.errors.push(TypeError::TupleRestNotTuple { ty: other, pos: pos.clone() });
                        return None;
                    }
                };
                Some(TypedExpr::Slice { value: Box::new(typed_object), start: *start, ty: rest })
            }
            Expr::ArrayLit(items, lit_pos) => {
                let mut typed_items = Vec::new();
                let mut elem_ty = Ty::Void;
                for (i, item) in items.iter().enumerate() {
                    let t = self.check_expr(item)?;
                    if i == 0 {
                        elem_ty = t.ty().clone();
                    } else if let Some(unified) = unify_optional(&elem_ty, t.ty()) {
                        elem_ty = unified;
                    } else if *t.ty() != elem_ty {
                        self.errors.push(TypeError::ArrayItemMismatch {
                            expected: elem_ty.clone(),
                            found: t.ty().clone(),
                            pos: lit_pos.clone(),
                        });
                        return None;
                    } else if elem_ty.is_empty_array() || elem_ty.is_empty_map() {
                        // `[[], [1]]`: keep the item type that actually says something. the empty one is lying.
                        elem_ty = t.ty().clone();
                    }
                    typed_items.push(t);
                }
                Some(TypedExpr::ArrayLit { items: typed_items, ty: Ty::Array(Box::new(elem_ty)) })
            }

            Expr::MapLit(entries, pos) => {
                if entries.is_empty() {
                    let ty = Ty::Map(Box::new(Ty::Void), Box::new(Ty::Void));
                    return Some(TypedExpr::MapLit { entries: Vec::new(), ty });
                }
                let mut typed_entries = Vec::new();
                let mut types: Option<(Ty, Ty)> = None;
                for (k, v) in entries {
                    let tk = self.check_expr(k)?;
                    let tv = self.check_expr(v)?;
                    match &types {
                        None => {
                            if !self.valid_map_key(tk.ty(), pos) {
                                return None;
                            }
                            types = Some((tk.ty().clone(), tv.ty().clone()));
                        }
                        Some((kt, vt)) => {
                            if tk.ty() != kt {
                                self.errors.push(TypeError::MapKeyMismatch {
                                    expected: kt.clone(),
                                    found: tk.ty().clone(),
                                    pos: pos.clone(),
                                });
                                return None;
                            }
                            if !vt.accepts(tv.ty()) {
                                self.errors.push(TypeError::MapValueMismatch {
                                    expected: vt.clone(),
                                    found: tv.ty().clone(),
                                    pos: pos.clone(),
                                });
                                return None;
                            }
                        }
                    }
                    typed_entries.push((tk, tv));
                }
                let (kt, vt) = types.expect("a non-empty literal sets the types");
                Some(TypedExpr::MapLit { entries: typed_entries, ty: Ty::Map(Box::new(kt), Box::new(vt)) })
            }

            Expr::Ident(name, pos) => {
                if let Some(full) = self.namespace_member(name) {
                    return self.check_expr(&Expr::Ident(full, pos.clone()));
                }
                if let Some(ty) = self.resolve_name(name) {
                    Some(TypedExpr::Ident { name: name.clone(), ty })
                } else if let Some(sig) = self.functions.get(name) {
                    // a named function used as a value (`let f = dobro`). functions are people too.
                    let params: Vec<Ty> = sig.params.iter().map(|p| resolve_type_expr(&p.type_ann)).collect();
                    let ty = Ty::Function { params, ret: Box::new(sig.return_type.clone()), sig: Some(sig.params.clone()) };
                    Some(TypedExpr::Ident { name: name.clone(), ty })
                } else if self.enum_defs.contains_key(name) {
                    self.errors.push(TypeError::EnumAsValue { name: name.clone(), pos: pos.clone() });
                    None
                } else {
                    if spg_lexer::is_install_namespace(name.as_str()) {
                        // a bare `http` / `ps` (no `.member`): say what it is instead of "undefined"
                        self.errors.push(TypeError::NeedsAttach { lib: name.to_string(), pos: pos.clone() });
                    } else {
                        if self.generic_fns.contains_key(name.as_str()) {
                            self.errors.push(TypeError::GenericNeedsCall { name: name.clone(), pos: pos.clone() });
                        } else {
                            self.undefined_variable(name, pos);
                        }
                    }
                    None
                }
            }

            Expr::Binary { left, op: BinaryOp::In, right, pos } => self.check_membership(left, right, pos),

            Expr::Binary { left, op, right, pos } => {
                if matches!(op, BinaryOp::Eq | BinaryOp::NotEq) {
                    if let Some(name) = self.unknown_type_test_name(left, right) {
                        self.errors.push(TypeError::UnknownTypeName { name, pos: pos.clone() });
                        return None;
                    }
                }
                // a literal above i64::MAX is typed by its other operand (below): it is not checked here
                let mut typed_left = if matches!(&**left, Expr::UIntLit(..)) { TypedExpr::IntLit(0) } else { self.check_expr(left)? };
                // `a != none && a.x > 0`: the right side sees what the left side proved
                let proven = match op {
                    BinaryOp::And => narrowing(left).0,
                    BinaryOp::Or => narrowing(left).1,
                    _ => Vec::new(),
                };
                let type_proven = match op {
                    BinaryOp::And => type_facts(left).0,
                    BinaryOp::Or => type_facts(left).1,
                    _ => Vec::new(),
                };
                let checked_right = if matches!(&**right, Expr::UIntLit(..)) {
                    Some(TypedExpr::IntLit(0))
                } else if proven.is_empty() && type_proven.is_empty() {
                    self.check_expr(right)
                } else {
                    self.push_scope();
                    self.narrow(&proven);
                    self.narrow_types(&type_proven);
                    let r = self.check_expr(right);
                    self.pop_scope();
                    r
                };
                let mut typed_right = checked_right?;
                if matches!(op, BinaryOp::Coalesce) {
                    return self.coalesce(typed_left, typed_right, pos);
                }
                // an int literal next to a sized int takes that type, as in Rust: `x + 120` with x: i8.
                // the literal is checked against the range there (out of range is an error at the literal).
                // a plain int variable is never adapted: mixing it with a sized int stays an error
                if matches!(op, BinaryOp::In) && literal_int(left).is_some() && typed_left.ty() == &Ty::Int {
                    if let Ty::Array(elem) = typed_right.ty().clone() {
                        if elem.sized_bounds().is_some() {
                            typed_left = self.check_expr_expecting(left, Some(&elem))?;
                        }
                    }
                }
                let shift = matches!(op, BinaryOp::Shl | BinaryOp::Shr);
                if !shift && (literal_int(left).is_some() || matches!(&**left, Expr::UIntLit(..))) && typed_left.ty() == &Ty::Int && typed_right.ty().sized_bounds().is_some() {
                    let target = typed_right.ty().clone();
                    typed_left = self.check_expr_expecting(left, Some(&target))?;
                }
                if !shift && (literal_int(right).is_some() || matches!(&**right, Expr::UIntLit(..))) && typed_right.ty() == &Ty::Int && typed_left.ty().sized_bounds().is_some() {
                    let target = typed_left.ty().clone();
                    typed_right = self.check_expr_expecting(right, Some(&target))?;
                }
                // a literal above i64::MAX that no u64 took is an error, here (its other operand had no u64)
                if let Expr::UIntLit(n, p) = &**left {
                    if typed_left.ty() == &Ty::Int {
                        self.errors.push(TypeError::UIntOutOfRange { value: *n, target: Ty::Int, pos: p.clone() });
                    }
                }
                if let Expr::UIntLit(n, p) = &**right {
                    if typed_right.ty() == &Ty::Int {
                        self.errors.push(TypeError::UIntOutOfRange { value: *n, target: Ty::Int, pos: p.clone() });
                    }
                }
                // a float literal next to an f32 takes f32, as an int literal takes a sized int
                if literal_float(left).is_some() && typed_left.ty() == &Ty::Float && typed_right.ty() == &Ty::F32 {
                    let target = typed_right.ty().clone();
                    typed_left = self.check_expr_expecting(left, Some(&target))?;
                }
                if literal_float(right).is_some() && typed_right.ty() == &Ty::Float && typed_left.ty() == &Ty::F32 {
                    let target = typed_left.ty().clone();
                    typed_right = self.check_expr_expecting(right, Some(&target))?;
                }
                // functions have no equality, and neither has a value that holds one (a container, a struct, an enum).
                // `x == none` only asks whether x has a value: it compares nothing inside x, so it stays allowed
                if matches!(op, BinaryOp::Eq | BinaryOp::NotEq)
                    && !matches!(&**left, Expr::NoneLit(_))
                    && !matches!(&**right, Expr::NoneLit(_))
                {
                    let mut visiting = std::collections::HashSet::new();
                    for ty in [typed_left.ty(), typed_right.ty()] {
                        if self.contains_function(ty, &mut visiting) {
                            self.errors.push(TypeError::FunctionEquality { ty: ty.clone(), pos: pos.clone() });
                            return None;
                        }
                    }
                }
                let result_ty = self.binary_result_type(op, typed_left.ty(), typed_right.ty(), pos)?;
                // `==` / `!=` on two values of the same enum: the VM compares them
                // with the plain int opcodes, so both operands read as ints. cheap trick.
                // an enum with fields is compared as a whole (see EqValue): it has no int index to compare
                let has_fields = matches!(typed_left.ty(), Ty::Named(n) if self.enum_has_payload(n));
                if matches!(op, BinaryOp::Eq | BinaryOp::NotEq) && self.is_enum_ty(typed_left.ty()) && !has_fields {
                    typed_left = TypedExpr::AsInt(Box::new(typed_left));
                    typed_right = TypedExpr::AsInt(Box::new(typed_right));
                }
                Some(TypedExpr::Binary { pos: None,
                    left: Box::new(typed_left),
                    op: op.clone(),
                    right: Box::new(typed_right),
                    ty: result_ty,
                })
            }

            Expr::IncDec { target, delta, prefix, pos } => {
                if let Expr::Field { object, .. } = &**target {
                    if let Some(struct_name) = self.guarded_object(object) {
                        self.errors.push(TypeError::GuardedIncDecValue { struct_name, pos: pos.clone() });
                        return None;
                    }
                }
                let typed_target = self.check_incdec_target(target, pos)?;
                let ty = typed_target.ty().clone();
                self.check_incdec_numeric(&ty, *delta, pos)?;
                Some(TypedExpr::IncDec { target: Box::new(typed_target), delta: *delta, prefix: *prefix, ty })
            }

            Expr::Unary { op, expr, pos } => {
                let typed_expr = self.check_expr(expr)?;
                let ty = match (op, typed_expr.ty()) {
                    (UnaryOp::Neg, Ty::Int) => Ty::Int,
                    (UnaryOp::Neg, Ty::Float) => Ty::Float,
                    (UnaryOp::Neg, Ty::F32) => Ty::F32,
                    (UnaryOp::Neg, t @ (Ty::I8 | Ty::I16 | Ty::I32)) => t.clone(),
                    (UnaryOp::Not, Ty::Bool) => Ty::Bool,
                    (UnaryOp::BitNot, t) if is_integer_ty(t) => t.clone(),
                    (_, other) => {
                        self.errors.push(TypeError::InvalidOperandTypes {
                            op: format!("{:?}", op),
                            left: other.clone(),
                            right: other.clone(),
                            pos: pos.clone(),
                        });
                        return None;
                    }
                };
                Some(TypedExpr::Unary { pos: None, op: op.clone(), expr: Box::new(typed_expr), ty })
            }

            Expr::TypeApp { pos, .. } => {
                self.errors.push(TypeError::TypeArgsNotCall { pos: pos.clone() });
                None
            }
            Expr::Call { callee, args, pos } => {
                if let Expr::TypeApp { callee: inner, type_args, pos: type_pos } = callee.as_ref() {
                    let Expr::Ident(name, _) = inner.as_ref() else {
                        self.errors.push(TypeError::TypeArgsNotCall { pos: type_pos.clone() });
                        return None;
                    };
                    if !self.generic_fns.contains_key(name) {
                        self.errors.push(TypeError::TypeArgsNotGeneric { name: name.clone(), pos: type_pos.clone() });
                        return None;
                    }
                    let tys: Vec<Ty> = type_args.iter().map(resolve_type_expr).collect();
                    self.explicit_type_args.insert((pos.line, pos.col), tys);
                    let plain = Expr::Call { callee: Box::new(Expr::Ident(name.clone(), type_pos.clone())), args: args.clone(), pos: pos.clone() };
                    return self.check_expr(&plain);
                }
                // `Shape.Circle(2.0)`: a variant, built from its fields (a unit variant takes no arguments)
                if let Some((enum_name, index)) = self.variant_callee(callee) {
                    let expected = self.enum_fields.get(&enum_name).and_then(|v| v.get(index)).map_or(0, |f| f.len());
                    if expected == 0 {
                        let variant = self.enum_named(&enum_name).and_then(|v| v.get(index)).cloned().unwrap_or_default();
                        self.errors.push(TypeError::VariantArity { enum_name, variant, expected: 0, found: args.len(), pos: pos.clone() });
                        return None;
                    }
                    return self.check_variant_lit(&enum_name, index, args, pos);
                }
                // a callee that's neither a name nor a method (`makeAdder(2)(3)`,
                // a lambda called in place, `(f)(x)`) is an expression to evaluate
                if !matches!(callee.as_ref(), Expr::Ident(..) | Expr::Field { .. }) {
                    let typed_callee = self.check_expr(callee)?;
                    return self.check_value_call(typed_callee, args, pos);
                }
                // `T.from(1)` inside a generic: the literal becomes the instance's type T, exactly
                if let Expr::Field { object, field, .. } = callee.as_ref() {
                    if let Expr::Ident(tp, _) = object.as_ref() {
                        if field.as_str() == "from" && args.len() == 1 {
                            if let Some(target) = type_binding(tp) {
                                return self.check_type_from(&target, &args[0], pos);
                            }
                        }
                    }
                }
                let name = match callee.as_ref() {
                    Expr::Ident(n, _) => n.clone(),
                    // `ps.run(...)` with no `attach #ps` (with it, the lexer already made
                    // it a namespace call). tell them what's missing instead of "undefined ps"
                    Expr::Field { object, .. }
                        if matches!(object.as_ref(), Expr::Ident(ns, _)
                            if spg_lexer::is_install_namespace(ns) && self.lookup_var(ns).is_none()) =>
                    {
                        let lib = match object.as_ref() {
                            Expr::Ident(ns, _) => ns.clone(),
                            _ => unreachable!(),
                        };
                        self.errors.push(TypeError::NeedsAttach { lib, pos: pos.clone() });
                        return None;
                    }
                    // `obj.method(args)`: the only way a struct member gets called
                    Expr::Field { object, field, .. } => {
                        return self.check_method_call(object, field, args, pos);
                    }
                    _ => {
                        self.errors.push(TypeError::NotCallable { pos: pos.clone() });
                        return None;
                    }
                };

                // a sibling function inside `namespace som`: `add(a, b)` means `som.add(a, b)`
                let name = self.namespace_member(&name).unwrap_or(name);

                // `@string.greet(s)`: a user method on a value type, through its native namespace.
                // a builtin of the same name never reaches here (the clash is an error at the method)
                let name = if name.starts_with('@') && !builtin_signatures().contains_key(&name) {
                    match self.user_namespace_method(&name, args, pos) {
                        Some(internal) => internal,
                        None => {
                            // a method of that namespace that lives in another file and is not exported
                            if let Some((type_name, method)) = self.hidden_namespace_method(&name, pos) {
                                self.errors.push(TypeError::ValueMethodNotVisible { type_name, method, pos: pos.clone() });
                                return None;
                            }
                            name
                        }
                    }
                } else {
                    name
                };

                // a variable holding a function value (a local, a param, a
                // global): called through its value. a local shadows a builtin or
                // a function of the same name, like any other binding would
                if let Some(ty) = self.resolve_name(&name) {
                    let callee = TypedExpr::Ident { name: name.clone(), ty };
                    return self.check_value_call(callee, args, pos);
                }

                // `@into.int(x)` on a union variable: the same per-member conversion as `x.int()`
                if matches!(name.as_str(), "@into.int" | "@into.float" | "@into.string") && args.len() == 1 {
                    if let Expr::Ident(var, _) = &args[0] {
                        if let Some(Ty::Union(members)) = self.resolve_name(var) {
                            let target = name["@into.".len()..].to_string();
                            return self.union_conversion(&target, var, &members, pos);
                        }
                    }
                }

                // named args of a declared fn: reorder into parameter order first. builtins and
                // undefined names keep their args as they are (the arm in check_expr reports them)
                let ordered: Vec<Expr>;
                let has_named = args.iter().any(|a| matches!(a, Expr::NamedArg { .. }));
                let args: &[Expr] = if has_named && name.starts_with('@') && builtin_signatures().contains_key(&name) {
                    // a library function that names its parameters: reorder by the overload whose names match
                    ordered = self.order_lib_named(&name, args, 0, pos)?;
                    &ordered
                } else if has_named && !builtin_signatures().contains_key(&name) {
                    match self.functions.get(&name).map(|sig| sig.params.clone()) {
                        Some(params) => {
                            ordered = self.order_named_args(&name, &params, args, pos)?;
                            &ordered
                        }
                        None => args,
                    }
                } else {
                    args
                };

                // typecheck args once, up front. overload resolution
                // below matches these typed_args against every
                // candidate signature, no re-checking expressions. efficient.
                let user_params: Vec<Ty> = if builtin_signatures().contains_key(&name) {
                    Vec::new()
                } else {
                    self.functions
                        .get(&name)
                        .map(|sig| sig.params.iter().map(|p| resolve_type_expr(&p.type_ann)).collect())
                        .unwrap_or_default()
                };
                let mut typed_args = Vec::new();
                if name == "@array.push" && args.len() == 2 && self.is_pending_array(&args[0]) {
                    // `x.push(v)` on `let x = []`: the value's type is the element type, then the array is checked
                    let value = self.check_expr_expecting(&args[1], None)?;
                    if let p::Expr::Ident(var, _) = &args[0] {
                        self.fix_pending_elem(var, value.ty().clone());
                    }
                    let array = self.check_expr_expecting(&args[0], None)?;
                    typed_args = vec![array, value];
                } else if name == "@array.reduce" && args.len() == 3 && is_short_lambda(&args[1]) {
                    // `reduce(arr, x => ..., init)`: the lambda's first parameter is the type of `init`, so
                    // the array and `init` are checked first, then the lambda with `fn(A, T) -> A`
                    let array = self.check_expr_expecting(&args[0], None)?;
                    let init = self.check_expr_expecting(&args[2], None)?;
                    let elem = match array.ty() {
                        Ty::Array(inner) => (**inner).clone(),
                        _ => Ty::Any,
                    };
                    let acc = init.ty().clone();
                    let hint = Ty::Function { params: vec![acc.clone(), elem], ret: Box::new(acc), sig: None };
                    let func = self.check_expr_expecting(&args[1], Some(&hint))?;
                    typed_args = vec![array, func, init];
                } else if let Some(Stmt::FunctionDecl { type_params, params, .. }) =
                    self.generic_fns.get(&name).filter(|_| args.iter().any(is_short_lambda)).cloned()
                {
                    // a generic function called with short lambdas: the other arguments are checked first, their
                    // types fix the type parameters, and each lambda then takes the function type they give
                    // a method of a generic struct instance starts from the struct's type arguments (fixed)
                    let fixed: Vec<(String, Ty)> = self.generic_fn_fixed.get(&name).cloned().unwrap_or_default();
                    let mut names: Vec<String> = fixed.iter().map(|(n, _)| n.clone()).collect();
                    names.extend(type_params.iter().map(|tp| tp.name.clone()));
                    let mut slots: Vec<Option<TypedExpr>> = (0..args.len()).map(|_| None).collect();
                    let mut bindings: Vec<(String, Ty)> = fixed;
                    for (i, arg) in args.iter().enumerate() {
                        if !is_short_lambda(arg) {
                            let typed = self.check_expr_expecting(arg, None)?;
                            if let Some(param) = params.get(i) {
                                let _ = unify_type_param(&param.type_ann, typed.ty(), &names, &mut bindings);
                            }
                            slots[i] = Some(typed);
                        }
                    }
                    for (i, arg) in args.iter().enumerate() {
                        if is_short_lambda(arg) {
                            let hint = params.get(i).and_then(|param| generic_lambda_hint(&param.type_ann, &names, &bindings));
                            slots[i] = Some(self.check_expr_expecting(arg, hint.as_ref())?);
                        }
                    }
                    typed_args = slots.into_iter().flatten().collect();
                } else {
                    for (i, arg) in args.iter().enumerate() {
                        let hint: Option<Ty> = user_params.get(i).cloned().or_else(|| builtin_arg_hint(&name, i, &typed_args));
                        typed_args.push(self.check_expr_expecting(arg, hint.as_ref())?);
                    }
                }
                self.arg_spots = args.iter().map(|a| arg_pos(a, pos)).collect();

                // the array loops: their result type depends on the function argument,
                // so the signature table can't express them (see `check_array_fn`)
                if matches!(name.as_str(), "@array.map" | "@array.filter" | "@array.reduce") {
                    self.builtin_spots = std::mem::take(&mut self.arg_spots);
                    return self.check_array_fn(&name, typed_args, pos);
                }
                if matches!(name.as_str(), "@array.first" | "@array.last") {
                    self.builtin_spots = std::mem::take(&mut self.arg_spots);
                    return self.check_first_last(&name, typed_args, pos);
                }
                if matches!(name.as_str(), "@map.map" | "@map.filter") {
                    return self.check_map_fn(&name, typed_args, pos);
                }
                if name.starts_with("@script.") {
                    self.builtin_spots = std::mem::take(&mut self.arg_spots);
                    return self.check_script_info(&name, typed_args, pos);
                }

                // builtins have their own signature table (see `check_builtin_call`)
                if builtin_signatures().contains_key(&name) {
                    return self.check_builtin_call(name, typed_args, pos);
                }

                // a generic function: pick (or make) the instance for these argument types
                let name = if self.generic_fns.contains_key(&name) {
                    self.instantiate_call(&name, &typed_args, pos)?
                } else {
                    name
                };

                let sig = match self.functions.get(&name).cloned() {
                    Some(sig) => sig,
                    None => {
                        self.errors.push(TypeError::UndefinedFunction { name: name.clone(), pos: callee.pos().cloned().unwrap_or_else(|| pos.clone()), suggestion: self.closest_function(&name) });
                        return None;
                    }
                };
                self.note_nested_call(&name, pos);
                let expected_params: Vec<Ty> = sig.params.iter().map(|p| resolve_type_expr(&p.type_ann)).collect();
                let expected_return = sig.return_type.clone();

                let required = sig.params.iter().filter(|p| p.default.is_none()).count();
                if typed_args.len() < required || typed_args.len() > expected_params.len() {
                    self.errors.push(TypeError::ArityMismatch {
                        function_name: name.clone(),
                        expected: expected_params.len(),
                        found: typed_args.len(),
                        pos: pos.clone(),
                    });
                    return None;
                }

                for (i, (typed_arg, expected_ty)) in typed_args.iter().zip(expected_params.iter()).enumerate() {
                    if !ty_matches(expected_ty, typed_arg.ty()) {
                        self.errors.push(TypeError::ArgTypeMismatch {
                            function_name: name.clone(),
                            param_index: i,
                            expected: expected_ty.clone(),
                            found: typed_arg.ty().clone(),
                            // underline the argument itself, not the call's parenthesis
                            pos: args.get(i).map(|a| arg_pos(a, pos)).unwrap_or_else(|| pos.clone()),
                        });
                    }
                }

                // args the caller left out take the param's default value,
                // checked against the param's type, like any written arg
                let mut typed_args = typed_args;
                for i in typed_args.len()..sig.params.len() {
                    let Some(default) = sig.params[i].default.as_ref() else { break };
                    let Some(typed_default) = self.check_expr_expecting(default, Some(&expected_params[i])) else { return None };
                    if !ty_matches(&expected_params[i], typed_default.ty()) {
                        self.errors.push(TypeError::ArgTypeMismatch {
                            function_name: name.clone(),
                            param_index: i,
                            expected: expected_params[i].clone(),
                            found: typed_default.ty().clone(),
                            pos: pos.clone(),
                        });
                    }
                    typed_args.push(typed_default);
                }

                Some(TypedExpr::Call { pos: None,
                    callee: Box::new(TypedExpr::Ident { name, ty: expected_return.clone() }),
                    args: typed_args,
                    ty: expected_return,
                    builtin: None,
                })
            }

            // a named arg only reaches here where a call can't take names: a builtin, a
            // value call, or somewhere that isn't a call at all
            Expr::NamedArg { name, pos, .. } => {
                self.errors.push(TypeError::NamedArgNotAllowed { name: name.clone(), pos: pos.clone() });
                None
            }

            Expr::Index { array, index, pos } => {
                let typed_array = self.check_expr(array)?;
                let typed_index = self.check_index_expr(typed_array.ty(), index)?;

                let elem_ty = self.index_target(typed_array.ty(), typed_index.ty(), pos)?;

                Some(TypedExpr::Index { pos: None, array: Box::new(typed_array), index: Box::new(typed_index), ty: elem_ty })
            }

            Expr::StructLit { name, fields, pos } => {
                if self.generic_struct_decls.contains_key(name) {
                    return self.check_generic_literal(name, fields, pos, None);
                }
                if self.guarded_structs.contains(name) {
                    let key = (pos.line, pos.col);
                    if self.guard_literals.contains(&key) {
                        self.guard_literals.remove(&key); // the literal inside the check call
                    } else {
                        self.guard_literals.insert(key);
                        let call = Expr::Call {
                            callee: Box::new(Expr::Ident(format!("{}.__check", name), pos.clone())),
                            args: vec![expr.clone()],
                            pos: pos.clone(),
                        };
                        return self.check_expr(&call);
                    }
                }
                let struct_fields = match self.struct_defs.get(name) {
                    Some(f) => f.clone(),
                    None => {
                        // a name already reported as an unknown type (in a signature, say) is one mistake:
                        // its literal in the body is not reported a second time
                        if !UNKNOWN_NAMES.with(|u| u.borrow().iter().any(|(n, _)| n == name)) {
                            self.errors.push(TypeError::UndefinedStruct { name: name.clone(), pos: pos.clone() });
                        }
                        return None;
                    }
                };

                // typecheck every given field value up front (by the
                // name the user wrote). same "check everything, then
                // decide" shape check_call uses for builtin overloads.
                // lets us report every problem in one
                // literal instead of bailing at the first. complaints, all at once.
                let mut given: HashMap<String, TypedExpr> = HashMap::new();
                for (field_name, value_expr) in fields {
                    let hint = struct_fields.iter().find(|p| &p.name == field_name).map(|p| resolve_type_expr(&p.type_ann));
                    let typed_value = self.check_expr_expecting(value_expr, hint.as_ref())?;
                    if !struct_fields.iter().any(|p| &p.name == field_name) {
                        self.errors.push(TypeError::UnknownField {
                            struct_name: name.clone(),
                            field: field_name.clone(),
                            suggestion: crate::error::closest_in(&field_name[..], struct_fields.iter().map(|p| p.name.as_str())),
                            pos: pos.clone(),
                        });
                        continue;
                    }
                    given.insert(field_name.clone(), typed_value);
                }

                // a struct from another file takes values only for its public fields. a private
                // field is left out and filled by its default; naming one is an error
                if self.struct_in_other_file(name, pos) {
                    for field in &struct_fields {
                        if !field.public && given.contains_key(&field.name) {
                            self.errors.push(TypeError::StructFieldPrivate {
                                struct_name: name.clone(),
                                field: field.name.clone(),
                                pos: pos.clone(),
                            });
                        }
                    }
                }

                // a field left out takes its default literal. the literal is checked here,
                // at every construction, so each struct value gets its own copy
                for field in &struct_fields {
                    if given.contains_key(&field.name) {
                        continue;
                    }
                    if let Some(default) = &field.default {
                        let expected_ty = resolve_type_expr(&field.type_ann);
                        let typed_default = self.check_expr_expecting(default, Some(&expected_ty))?;
                        given.insert(field.name.clone(), typed_default);
                    }
                }

                let missing: Vec<String> =
                    struct_fields.iter().map(|p| p.name.clone()).filter(|n| !given.contains_key(n)).collect();
                if !missing.is_empty() {
                    self.errors.push(TypeError::MissingFields { struct_name: name.clone(), missing, pos: pos.clone() });
                    return None;
                }

                // reorder into declaration order and check each value's
                // type against its field's declared type. the compiler
                // relies on this order to emit MakeStruct by position
                let mut ordered_values = Vec::with_capacity(struct_fields.len());
                for field in &struct_fields {
                    let expected_ty = resolve_type_expr(&field.type_ann);
                    // `given` is guaranteed to have every struct_fields
                    // name at this point (the `missing` check above
                    // already returned early otherwise. trust the flow.
                    let typed_value = given.remove(&field.name).expect("checked above: field present");
                    if !expected_ty.accepts(typed_value.ty()) {
                        self.errors.push(TypeError::StructFieldTypeMismatch {
                            struct_name: name.clone(),
                            field: field.name.clone(),
                            expected: expected_ty,
                            found: typed_value.ty().clone(),
                            pos: pos.clone(),
                        });
                    }
                    ordered_values.push(typed_value);
                }

                Some(TypedExpr::StructLit { name: name.clone(), fields: ordered_values, ty: Ty::Named(name.clone()) })
            }

            Expr::Field { object, field, pos } => {
                // `som.calls` reads a namespace static: it is the variable `som.calls`
                if let Expr::Ident(ns, _) = object.as_ref() {
                    let full = format!("{}.{}", ns, field);
                    if self.lookup_var(ns).is_none() && self.is_type_name(ns) {
                        // a private member of a namespace declared in another file, read as a value
                        if let Some((struct_name, method)) = self.struct_static_private(&full, pos) {
                            self.errors.push(TypeError::StructMethodPrivate { struct_name, method, pos: pos.clone() });
                            return None;
                        }
                        if let Some((namespace, member)) = self.namespace_private(&full, pos) {
                            self.errors.push(TypeError::NamespaceMemberPrivate { namespace, member, pos: pos.clone() });
                            return None;
                        }
                        // a static, or a namespace function used as a value (`let f = som.add`)
                        if self.lookup_var(&full).is_some() || self.functions.contains_key(&full) {
                            return self.check_expr(&Expr::Ident(full, pos.clone()));
                        }
                    }
                }
                // `Color.Green`: the enum's name (not a variable) before the dot
                if let Expr::Ident(n, _) = object.as_ref() {
                    if let Some(variants) = self.enum_named(n) {
                        let variants = variants.clone();
                        return match variants.iter().position(|v| v == field) {
                            Some(index) if self.enum_fields.get(n).and_then(|v| v.get(index)).is_some_and(|f| !f.is_empty()) => {
                                let expected = self.enum_fields.get(n).and_then(|v| v.get(index)).map_or(0, |f| f.len());
                                self.errors.push(TypeError::VariantArity {
                                    enum_name: n.clone(),
                                    variant: field.clone(),
                                    expected,
                                    found: 0,
                                    pos: pos.clone(),
                                });
                                None
                            }
                            Some(index) => {
                                Some(TypedExpr::EnumLit { name: n.clone(), index, ty: Ty::Named(n.clone()) })
                            }
                            None => {
                                self.errors.push(TypeError::NoSuchVariant {
                                    enum_name: n.clone(),
                                    variant: field.clone(),
                                    variants,
                                    pos: pos.clone(),
                                });
                                None
                            }
                        };
                    }
                }
                let typed_object = self.check_expr(object)?;
                // `t.N` and `t.-k` on a variadic tuple (see tuple_var_read)
                if let Ty::TupleVar(elems) = typed_object.ty().clone() {
                    return self.tuple_var_read(typed_object, &elems, field, pos);
                }
                // `t.0`: a tuple position, read like an array element
                if let Ty::Tuple(items) = typed_object.ty().clone() {
                    let index = self.tuple_position(typed_object.ty(), &items, field, pos)?;
                    return Some(TypedExpr::Index {
                        pos: None,
                        array: Box::new(typed_object),
                        index: Box::new(TypedExpr::IntLit(index as i64)),
                        ty: items[index].clone(),
                    });
                }
                // `c.value`: the value an enum variant was declared with
                if field == "value" && self.is_enum_ty(typed_object.ty()) {
                    if let Ty::Named(enum_name) = typed_object.ty().clone() {
                        let ty = self.enum_value_tys.get(&enum_name).cloned().unwrap_or(Ty::Int);
                        return Some(TypedExpr::EnumValue { operand: Box::new(typed_object), enum_name, ty });
                    }
                }
                if let Some((module, object)) = self.native_object_of(typed_object.ty()) {
                    return self.native_field_read(module, object, typed_object, field, pos);
                }
                let (_struct_name, field_ty) = self.resolve_field(typed_object.ty(), field, pos)?;
                // a field a condition proved isn't `none` (`if (n.next != none)`) has its inner type here
                let field_ty = field_path_of(object)
                    .and_then(|p| self.narrowed_path_ty(&format!("{p}.{field}")))
                    .unwrap_or(field_ty);
                Some(TypedExpr::Field { object: Box::new(typed_object), field: field.clone(), ty: field_ty })
            }

            Expr::Lambda { params, return_type, body, pos } => {
                // no `->`: the return type comes from the returns, as for a named function
                let ret = match return_type {
                    Some(rt) => resolve_type_expr(rt),
                    None => self.infer_return_type("<lambda>", params, body, pos),
                };
                let base = self.scopes.len();
                self.lambdas.push(LambdaFrame { base, captures: Vec::new() });
                self.push_scope();
                for p in params {
                    self.declare(&p.name, resolve_type_expr(&p.type_ann), true, pos);
                }

                let saved_loop_depth = self.loop_depth;
                self.loop_depth = 0;
                // `-> task<T>`: the body returns a plain T, the task wrapping happens at call time
                let body_return = match &ret {
                    Ty::Task(inner) => inner.as_ref().clone(),
                    other => other.clone(),
                };
                let saved_return = self.current_return.replace(body_return.clone());
                let typed_body = self.check_block(body);
                self.current_return = saved_return;
                self.check_all_paths_return(&body.stmts, &body_return, "<lambda>", pos);
                self.loop_depth = saved_loop_depth;

                self.pop_scope();
                let frame = self.lambdas.pop().expect("the lambda frame pushed above");

                let ty = Ty::Function {
                    params: params.iter().map(|p| resolve_type_expr(&p.type_ann)).collect(),
                    ret: Box::new(ret.clone()),
                    sig: Some(params.clone()),
                };
                Some(TypedExpr::Lambda {
                    params: params.clone(),
                    return_type: ret,
                    body: typed_body,
                    captures: frame.captures,
                    ty,
                })
            }

            Expr::IfExpr { cond, then_branch, else_branch, pos } => {
                let typed_cond = self.check_expr(cond)?;
                if typed_cond.ty() != &Ty::Bool {
                    self.errors.push(TypeError::NonBoolCondition { found: typed_cond.ty().clone(), pos: pos.clone() });
                }

                let (when_true, when_false) = narrowing(cond);
                let (type_true, type_false) = type_facts(cond);

                self.push_scope();
                self.narrow(&when_true);
                self.narrow_types(&type_true);
                let typed_then = self.check_block(then_branch);
                self.pop_scope();

                self.push_scope();
                self.narrow(&when_false);
                self.narrow_types(&type_false);
                let typed_else = self.check_block(else_branch);
                self.pop_scope();

                let (mut typed_then, mut typed_else) = (typed_then, typed_else);
                let (then_ty, else_ty) = (typed_then.ty.clone(), typed_else.ty.clone());
                adapt_block_tail(&mut typed_else, &then_ty);
                adapt_block_tail(&mut typed_then, &else_ty);
                if typed_then.ty != typed_else.ty {
                    self.errors.push(TypeError::IfExprBranchMismatch {
                        then_ty: typed_then.ty.clone(),
                        else_ty: typed_else.ty.clone(),
                        pos: pos.clone(),
                    });
                    return None;
                }

                let ty = typed_then.ty.clone();
                Some(TypedExpr::IfExpr {
                    cond: Box::new(typed_cond),
                    then_branch: Box::new(typed_then),
                    else_branch: Box::new(typed_else),
                    ty,
                })
            }
        }
    }

    /// the native object `ty` is, if it is one of the installed libraries' objects
    fn native_object_of(&self, ty: &Ty) -> Option<(&'static str, &'static spg_libs::NativeObject)> {
        match ty {
            Ty::Named(name) => self.native_objects.get(name).copied(),
            _ => None,
        }
    }

    /// `module.function(args)` as a checked builtin call: the same path a plain library call takes
    fn lib_call(&mut self, module: &str, function: &str, args: Vec<TypedExpr>, pos: &p::Pos) -> Option<TypedExpr> {
        self.check_builtin_call(format!("@{}.{}", module, function), args, pos)
    }

    /// `obj.field` on a native object: the getter's call. `obj` is typed already
    fn native_field_read(
        &mut self,
        module: &str,
        object: &spg_libs::NativeObject,
        typed_object: TypedExpr,
        field: &str,
        pos: &p::Pos,
    ) -> Option<TypedExpr> {
        let Some(def) = object.fields.iter().find(|f| f.name == field) else {
            self.errors.push(TypeError::NoSuchField {
                struct_name: object.name.to_string(),
                field: field.to_string(),
                suggestion: crate::error::closest_in(field, object.fields.iter().map(|f| f.name)),
                pos: pos.clone(),
            });
            return None;
        };
        self.lib_call(module, def.get, vec![typed_object], pos)
    }

    /// resolves `ty.field` to `(struct_name, field_type)`, or pushes the
    /// right error and returns `None`. shared by `Expr::Field` (read),
    /// `Stmt::FieldAssign`, and `Stmt::FieldCompoundAssign` (write), so
    /// all three reject the same non-struct types and unknown fields
    /// the same way. consistent, like a good tax form.
    ///
    /// `Ty::Named` isn't only "a declared struct". `catch (e)`
    /// without an explicit type gives `Ty::Named("Error")` with no
    /// matching `struct_defs` entry (spg has no user-facing way to
    /// declare Error's shape yet). it's treated like "no
    /// fields" here instead of panicking: `catch (e) { print(e.msg) }`
    /// is a real program you can actually run. not a checker bug. (phew.)
    fn resolve_field(&mut self, ty: &Ty, field: &str, pos: &p::Pos) -> Option<(String, Ty)> {
        if self.is_enum_ty(ty) {
            self.errors.push(TypeError::NotAStruct { found: ty.clone(), pos: pos.clone() });
            return None;
        }
        let struct_name = match ty {
            Ty::Named(n) => n.clone(),
            // an error value has no fields to report on: its own error was already reported
            Ty::Any => return None,
            other => {
                self.errors.push(TypeError::NotAStruct { found: other.clone(), pos: pos.clone() });
                return None;
            }
        };

        let struct_fields = match self.struct_defs.get(&struct_name) {
            Some(f) => f.clone(),
            None => {
                self.errors.push(TypeError::NoSuchField {
                    struct_name: struct_name.clone(),
                    field: field.to_string(),
                    suggestion: None,
                    pos: pos.clone(),
                });
                return None;
            }
        };

        if !struct_fields.iter().any(|p| p.name == field)
            && self.functions.contains_key(&format!("{}.{}", struct_name, field))
        {
            self.errors.push(TypeError::MethodNotCalled {
                struct_name,
                method: field.to_string(),
                pos: pos.clone(),
            });
            return None;
        }

        match struct_fields.iter().find(|p| p.name == field) {
            Some(p) if !p.public && self.struct_in_other_file(&struct_name, pos) => {
                self.errors.push(TypeError::StructFieldPrivate {
                    struct_name,
                    field: field.to_string(),
                    pos: pos.clone(),
                });
                None
            }
            Some(p) => {
                let field_ty = resolve_type_expr(&p.type_ann);
                Some((struct_name, field_ty))
            }
            None => {
                self.errors.push(TypeError::NoSuchField {
                    suggestion: crate::error::closest_in(field, struct_fields.iter().map(|p| p.name.as_str())),
                    struct_name,
                    field: field.to_string(),
                    pos: pos.clone(),
                });
                None
            }
        }
    }

    fn binary_result_type(&mut self, op: &BinaryOp, left: &Ty, right: &Ty, pos: &p::Pos) -> Option<Ty> {
        // an operand whose own error was already reported: say nothing more about this operator
        if matches!(left, Ty::Any) || matches!(right, Ty::Any) {
            return None;
        }
        use BinaryOp::*;
        let ty = match (op, left, right) {
            (Add | Sub | Mul | Div | Mod | Pow, Ty::Int, Ty::Int) => Ty::Int,
            (Add | Sub | Mul | Div | Mod | Pow, Ty::Float, Ty::Float) => Ty::Float,
            (Add | Sub | Mul | Div | Mod | Pow, Ty::F32, Ty::F32) => Ty::F32,
            // arithmetic between two values of the same sized type: the result has that type, and the
            // compiler wraps it (or errors, for u64 / strict). mixed sized types and `int` stay errors
            (Add | Sub | Mul | Div | Mod | Pow, a, b) if a == b && a.sized_bounds().is_some() => a.clone(),
            (Add, Ty::String, Ty::String) => Ty::String, // string concatenation

            // bitwise and/or/xor: both sides the same integer type (int or a sized int), result that type
            (BitAnd | BitOr | BitXor, a, b) if a == b && is_integer_ty(a) => a.clone(),
            // shifts: the left side's type; the count is any integer (its value is taken modulo the width)
            (Shl | Shr, a, b) if is_integer_ty(a) && is_integer_ty(b) => a.clone(),

            // `x == none`, `x != none`, and an optional against a plain value (`x == 3`)
            (Eq | NotEq, Ty::Optional(i), other) | (Eq | NotEq, other, Ty::Optional(i))
                if matches!(other, Ty::NoneLit) || **i == *other || matches!(other, Ty::Optional(j) if j == i) =>
            {
                Ty::Bool
            }
            (Eq | NotEq, Ty::NoneLit, Ty::NoneLit) => Ty::Bool,
            // a union against one of its members (`x == 30` where x is `string or int`)
            (Eq | NotEq, Ty::Union(members), other) | (Eq | NotEq, other, Ty::Union(members))
                if !matches!(other, Ty::Union(_)) && members.iter().any(|m| m.accepts(other)) =>
            {
                Ty::Bool
            }
            (Eq | NotEq, a, b) if a == b => Ty::Bool,
            (Lt | Gt | LtEq | GtEq, Ty::Int, Ty::Int) => Ty::Bool,
            // ordering between two values of the same sized type (`i8`, `u8`, `u64`): the values are
            // always inside their range, so the int comparison is already the right one
            (Lt | Gt | LtEq | GtEq, a, b) if a == b && a.sized_bounds().is_some() => Ty::Bool,
            (Lt | Gt | LtEq | GtEq, Ty::Float, Ty::Float) => Ty::Bool,
            (Lt | Gt | LtEq | GtEq, Ty::F32, Ty::F32) => Ty::Bool,

            (And | Or, Ty::Bool, Ty::Bool) => Ty::Bool,

            _ => {
                self.errors.push(TypeError::InvalidOperandTypes {
                    op: format!("{:?}", op),
                    left: left.clone(),
                    right: right.clone(),
                    pos: pos.clone(),
                });
                return None;
            }
        };
        Some(ty)
    }
}

/// an integer type, for the bitwise operators: `int` or any sized int (`i8`..`u64`)
pub(crate) fn is_integer_ty(t: &Ty) -> bool {
    matches!(t, Ty::Int) || t.sized_bounds().is_some()
}

/// figures out a builtin's return type when it's a wildcard
/// (`Ty::AnyArray` or `Ty::Any`) and turns it into the real type at the call site
/// using the arg that matched the first
/// wildcard param. builtins without a wildcard return type
/// (the overwhelming majority) pass through untouched. good.
///
/// in practice there are only two cases: `AnyArray -> AnyArray`
/// (slice/reverse/sort: the input array's own type, e.g.
/// `array<int>`, becomes the return type) and `AnyArray -> Any` (pop: the
/// input array's *element* type becomes the return type, e.g.
/// `array<int>` in, `int` out. simple math.
fn resolve_wildcard_return(declared_return: &Ty, params: &[Ty], arg_types: &[&Ty]) -> Ty {
    match declared_return {
        Ty::AnyArray => {
            // find the first AnyArray param and hand back the
            // concrete array type the caller actually passed there
            for (p, a) in params.iter().zip(arg_types.iter()) {
                if matches!(p, Ty::AnyArray) {
                    return (*a).clone();
                }
            }
            declared_return.clone()
        }
        Ty::Any => {
            // `pop`'s case: an AnyArray param's *element* type is the
            // real return type, not the array type. the one with the twist.
            for (p, a) in params.iter().zip(arg_types.iter()) {
                if matches!(p, Ty::AnyArray) {
                    if let Ty::Array(elem) = a {
                        return (**elem).clone();
                    }
                }
            }
            declared_return.clone()
        }
        other => other.clone(),
    }
}

/// type compatibility check for call args. `Any` (builtins only)
/// matches every type. `AnyArray` (builtins only) matches `array<T>` for
/// any T. every other pair must match exactly. no implicit numeric
/// coercion in v1.0. int is not float, get over it.
pub(crate) fn ty_matches(expected: &Ty, found: &Ty) -> bool {
    match expected {
        Ty::Any => true,
        Ty::AnyArray => matches!(found, Ty::Array(_)),
        Ty::AnyMap => matches!(found, Ty::Map(..)),
        _ => expected.accepts(found),
    }
}

/// true if this list of statements is guaranteed to hit a `return` on
/// every possible path, no matter the runtime values. used to
/// spot functions that fall off the end without returning. gotcha.
fn always_returns(stmts: &[Stmt], exh: &std::collections::HashSet<(Option<String>, usize, usize)>) -> bool {
    stmts.iter().any(|s| stmt_always_returns(s, exh))
}

/// the value of an integer literal, `-` included (`3`, `-3`). `None` for
/// anything that has to be computed. used to classify a range `step`.
/// the value of an integer literal, `-` included (`3`, `-3`). `None` for
/// anything that has to be computed. used to classify a range `step`.
/// a float literal (`-` included), as the value it names
fn literal_float(e: &Expr) -> Option<f64> {
    match e {
        Expr::FloatLit(f, _) => Some(*f),
        Expr::Unary { op: UnaryOp::Neg, expr, .. } => match &**expr {
            Expr::FloatLit(f, _) => Some(-*f),
            _ => None,
        },
        _ => None,
    }
}

/// `f32` value of a float literal, or an error when it is beyond f32's range
fn f32_literal(value: f64) -> Option<f32> {
    let r = value as f32;
    if r.is_infinite() && value.is_finite() { None } else { Some(r) }
}

/// an f32 value as text for print and @into.string: the shortest text that reads back as the same f32
fn f32_as_text(a: TypedExpr) -> TypedExpr {
    // a u64 is printed unsigned: its bits are the number, as the static type says
    let builtin = match a.ty() {
        Ty::F32 => BuiltinId::F32ToString,
        Ty::U64 => BuiltinId::U64ToString,
        // an array, map or optional holding u64 or f32: its text with the shape of its numbers
        other => match type_shape(other) {
            Some(shape) => {
                return TypedExpr::Call { pos: None,
                    callee: Box::new(TypedExpr::Ident { name: "@into.string".to_string(), ty: Ty::String }),
                    args: vec![a, TypedExpr::StringLit(shape), TypedExpr::StringLit("print".to_string())],
                    ty: Ty::String,
                    builtin: Some(BuiltinId::AnyToString),
                };
            }
            None => return a,
        },
    };
    TypedExpr::Call { pos: None,
        callee: Box::new(TypedExpr::Ident { name: "@into.string".to_string(), ty: Ty::String }),
        args: vec![a],
        ty: Ty::String,
        builtin: Some(builtin),
    }
}

/// an f32 value as a float: exact, the same number in f64 (`@into.float`)
fn f32_to_float(a: TypedExpr) -> TypedExpr {
    if a.ty() != &Ty::F32 {
        return a;
    }
    TypedExpr::Call { pos: None,
        callee: Box::new(TypedExpr::Ident { name: "@into.float".to_string(), ty: Ty::Float }),
        args: vec![a],
        ty: Ty::Float,
        builtin: Some(BuiltinId::F32ToFloat),
    }
}

/// a float rounded to f32 (`@into.f32`): the one rounding of an f32 result
fn float_to_f32(a: TypedExpr) -> TypedExpr {
    TypedExpr::Call { pos: None,
        callee: Box::new(TypedExpr::Ident { name: "@into.f32".to_string(), ty: Ty::F32 }),
        args: vec![a],
        ty: Ty::F32,
        builtin: Some(BuiltinId::FloatToF32),
    }
}

/// the sized type of a non-wrapping `@into.T` name (`@into.i8` -> i8). the `w` names return None
/// `@into.i8`, `@into.u16w`, ... (any sized name, wrapping or not)
fn into_sized_name(name: &str) -> bool {
    matches!(
        name,
        "@into.i8" | "@into.i16" | "@into.i32" | "@into.u8" | "@into.u16" | "@into.u32" | "@into.u64"
            | "@into.i8w" | "@into.i16w" | "@into.i32w" | "@into.u8w" | "@into.u16w" | "@into.u32w" | "@into.u64w"
    )
}

fn into_checked_target(name: &str) -> Option<Ty> {
    match name {
        "@into.i8" => Some(Ty::I8),
        "@into.i16" => Some(Ty::I16),
        "@into.i32" => Some(Ty::I32),
        "@into.u8" => Some(Ty::U8),
        "@into.u16" => Some(Ty::U16),
        "@into.u32" => Some(Ty::U32),
        "@into.u64" => Some(Ty::U64),
        _ => None,
    }
}

/// the types a number literal can take on its own, for a variadic tuple: an int literal is `int` and each sized
/// int whose range holds its value; a float literal is `float` and `f32`. None for any other expression
fn literal_candidates(e: &Expr) -> Option<Vec<Ty>> {
    if let Some(v) = literal_int(e) {
        let mut out = vec![Ty::Int];
        for t in [Ty::I8, Ty::I16, Ty::I32, Ty::U8, Ty::U16, Ty::U32, Ty::U64] {
            if let Some((lo, hi)) = t.sized_bounds() {
                if v >= lo && v <= hi {
                    out.push(t);
                }
            }
        }
        return Some(out);
    }
    match e {
        Expr::UIntLit(..) => Some(vec![Ty::U64]),
        _ if is_float_lit(e) => Some(vec![Ty::Float, Ty::F32]),
        _ => None,
    }
}

fn is_float_lit(e: &Expr) -> bool {
    match e {
        Expr::FloatLit(..) => true,
        Expr::Unary { op: UnaryOp::Neg, expr, .. } => matches!(&**expr, Expr::FloatLit(..)),
        _ => false,
    }
}

fn literal_int(e: &Expr) -> Option<i64> {
    match e {
        Expr::IntLit(n, _) => Some(*n),
        Expr::Unary { op: UnaryOp::Neg, expr, .. } => match &**expr {
            Expr::IntLit(n, _) => n.checked_neg(),
            _ => None,
        },
        _ => None,
    }
}

fn stmt_always_returns(stmt: &Stmt, exh: &std::collections::HashSet<(Option<String>, usize, usize)>) -> bool {
    match stmt {
        Stmt::Return { .. } => true,
        // a `throw` never falls through either. dramatic exit.
        Stmt::Throw { .. } => true,

        // both branches must guarantee a return. a missing else means the
        // "skip the if entirely" path never returns. oops.
        Stmt::IfStmt { then_branch, else_branch, .. } => {
            let then_ok = always_returns(&then_branch.stmts, exh);
            let else_ok = else_branch.as_ref().map_or(false, |b| always_returns(&b.stmts, exh));
            then_ok && else_ok
        }

        // a match returns only when every arm and the `else` do (conservative. an
        // enum match covering all variants without `else` still counts as one here)
        // an enum match with no `else` is fine when it names every variant
        // (the checker writes those down in `exh`)
        Stmt::Match { arms, else_branch, pos, .. } => {
            let no_else_but_exhaustive =
                else_branch.is_none() && exh.contains(&(pos.file.clone(), pos.line, pos.col));
            (no_else_but_exhaustive || else_branch.as_ref().map_or(false, |b| always_returns(&b.stmts, exh)))
                && arms.iter().all(|a| always_returns(&a.body.stmts, exh))
        }

        // loops never guarantee a return. the body might run zero times. shrug.
        Stmt::While { .. } => false,
        Stmt::ForIn { .. } => false,
        Stmt::ForRange { .. } => false,

        // both the try body and the catch body must guarantee a return
        Stmt::Try { try_block, catch_block, .. } => {
            always_returns(&try_block.stmts, exh) && always_returns(&catch_block.stmts, exh)
        }

        _ => false,
    }
}

/// a place a tuple can be changed through: a variable, a field or an element of one of those,
/// with plain indexes. anything with a call or a literal in it is a value, not a place
fn is_simple_place(e: &Expr) -> bool {
    match e {
        Expr::Ident(..) => true,
        Expr::Field { object, .. } | Expr::Element { object, .. } => is_simple_place(object),
        Expr::Index { array, index, .. } => {
            is_simple_place(array) && matches!(**index, Expr::IntLit(..) | Expr::Ident(..))
        }
        _ => false,
    }
}

pub fn resolve_type_expr(t: &TypeExpr) -> Ty {
    match t {
        // a lambda parameter without a written type: the checker reports it where the lambda is checked
        TypeExpr::Infer => Ty::Any,
        TypeExpr::Int => Ty::Int,
        TypeExpr::I8 => Ty::I8,
        TypeExpr::I16 => Ty::I16,
        TypeExpr::I32 => Ty::I32,
        TypeExpr::U8 => Ty::U8,
        TypeExpr::U16 => Ty::U16,
        TypeExpr::U32 => Ty::U32,
        TypeExpr::U64 => Ty::U64,
        TypeExpr::Float => Ty::Float,
        TypeExpr::F32 => Ty::F32,
        TypeExpr::Bool => Ty::Bool,
        TypeExpr::String => Ty::String,
        TypeExpr::Void => Ty::Void,
        TypeExpr::Array(inner) => Ty::Array(Box::new(resolve_type_expr(inner))),
        TypeExpr::Map(k, v) => Ty::Map(Box::new(resolve_type_expr(k)), Box::new(resolve_type_expr(v))),
        TypeExpr::Tuple(items) => Ty::Tuple(items.iter().map(resolve_type_expr).collect()),
        TypeExpr::TupleVar(items) => Ty::TupleVar(
            items
                .iter()
                .map(|e| {
                    let repeat = match e.repeat {
                        spg_parser::ast::VarRepeat::Once => crate::variadic::Repeat::Once,
                        spg_parser::ast::VarRepeat::ZeroOrMore => crate::variadic::Repeat::ZeroOrMore,
                        spg_parser::ast::VarRepeat::OneOrMore => crate::variadic::Repeat::OneOrMore,
                    };
                    (resolve_type_expr(&e.ty), repeat)
                })
                .collect(),
        ),
        TypeExpr::Generic(base, args) => {
            let arg_tys: Vec<Ty> = args.iter().map(resolve_type_expr).collect();
            let instance = instance_name(base, &arg_tys);
            GENERIC_REQUESTS.with(|r| r.borrow_mut().push(GenericRequest::Instance { base: base.clone(), args: arg_tys }));
            // an instance that could not be made is already reported: it stands for `any`
            if GENERIC_FAILED.with(|f| f.borrow().contains(&instance)) {
                return Ty::Any;
            }
            Ty::Named(instance)
        }
        TypeExpr::Named(name) if type_binding(name).is_some() => type_binding(name).unwrap_or(Ty::Any),
        // an instance that could not be made (its error is reported): its name, when a type comes back
        // with it substituted, stands for `any`
        TypeExpr::Named(name) if name.contains('<') && GENERIC_FAILED.with(|f| f.borrow().contains(name)) => Ty::Any,
        TypeExpr::Named(name) if GENERIC_BASES.with(|b| b.borrow().contains(name)) => {
            GENERIC_REQUESTS.with(|r| r.borrow_mut().push(GenericRequest::Bare { name: name.clone() }));
            Ty::Any
        }
        TypeExpr::Named(name) => match type_binding(name) {
            Some(t) => t,
            None => {
                // reported once, where it is written; its value is then `any`, so the uses of it
                // do not report the same mistake again
                let unknown = is_unknown_type_name(name);
                note_unknown_type(name);
                if unknown { Ty::Any } else { Ty::Named(name.clone()) }
            }
        },
        TypeExpr::Function { params, ret, sig } => Ty::Function {
            params: params.iter().map(resolve_type_expr).collect(),
            ret: Box::new(resolve_type_expr(ret)),
            sig: sig.as_ref().map(|names| {
                names
                    .iter()
                    .map(|f| spg_parser::ast::Param { name: f.name.clone(), type_ann: TypeExpr::Infer, default: f.default.clone(), public: false })
                    .collect()
            }),
        },
        TypeExpr::Optional(inner) => Ty::Optional(Box::new(resolve_type_expr(inner))),
        TypeExpr::Union(members) => {
            // nested unions are flattened and repeated members dropped: `int or int` is just `int`
            let mut flat: Vec<Ty> = Vec::new();
            for m in members {
                match resolve_type_expr(m) {
                    Ty::Union(inner) => inner.into_iter().for_each(|t| push_unique(&mut flat, t)),
                    t => push_unique(&mut flat, t),
                }
            }
            if flat.len() == 1 {
                flat.remove(0)
            } else {
                Ty::Union(flat)
            }
        }
        TypeExpr::Task(inner) => Ty::Task(Box::new(resolve_type_expr(inner))),
    }
}

/// the source location of a statement. one without its own position
/// (none today, but cheap insurance) keeps the previous one's location
impl Checker {
    /// every generic whose parameters all have a finite bound: check each combination of the
    /// types it allows. nothing is emitted for these; they only report errors
    fn check_bounded_generics(&mut self) {
        let mut seen = std::collections::HashSet::new();
        let mut names: Vec<String> = self.generic_fns.keys().cloned().collect();
        names.sort();
        for name in names {
            if self.generic_fn_fixed.contains_key(&name) || self.nested_generics.contains(&name) {
                continue;
            }
            let Some(Stmt::FunctionDecl { type_params, params, return_type, body, pos, .. }) =
                self.generic_fns.get(&name).cloned()
            else {
                continue;
            };
            let mut combos: Vec<Vec<(String, Ty)>> = vec![Vec::new()];
            let mut finite = true;
            for tp in &type_params {
                let Some(bound) = &tp.bound else {
                    finite = false;
                    break;
                };
                if self.unknown_name_in(bound).is_some() {
                    finite = false;
                    break;
                }
                let allowed = match bound {
                    TypeExpr::Named(n) if n == "Numeric" => numeric_tys(),
                    _ => match resolve_type_expr(bound) {
                        Ty::Union(members) => members,
                        single => vec![single],
                    },
                };
                combos = combos
                    .iter()
                    .flat_map(|combo| {
                        allowed.iter().map(move |t| {
                            let mut c = combo.clone();
                            c.push((tp.name.clone(), t.clone()));
                            c
                        })
                    })
                    .collect();
                if combos.len() > MAX_CHECKED_COMBINATIONS {
                    finite = false;
                    break;
                }
            }
            if !finite {
                continue;
            }
            for combo in combos {
                // one generic body fails at the same spot, with the same kind of error, for each
                // type it is checked with: a spot is reported once (the same key may be a different
                // file's error elsewhere, so only errors from these checks are compared)
                let before = self.errors.len();
                let _ = self.make_instance(&name, params.clone(), return_type.clone(), body.clone(), pos.clone(), combo, &pos.clone(), false);
                let fresh: Vec<TypeError> = self.errors.drain(before..).collect();
                for e in fresh {
                    let key = (e.code(), e.pos().line, e.pos().col, e.to_string());
                    if seen.insert(key) {
                        self.errors.push(e);
                    }
                }
            }
        }
    }

    /// the first name in a bound that is neither `Numeric` nor a declared struct or enum
    fn unknown_name_in(&self, t: &TypeExpr) -> Option<String> {
        match t {
            TypeExpr::Named(n) if n != "Numeric" && !self.struct_defs.contains_key(n) && !self.enum_defs.contains_key(n) => {
                Some(n.clone())
            }
            TypeExpr::Union(ms) => ms.iter().find_map(|m| self.unknown_name_in(m)),
            TypeExpr::Array(i) | TypeExpr::Optional(i) | TypeExpr::Task(i) => self.unknown_name_in(i),
            TypeExpr::Map(k, v) => self.unknown_name_in(k).or_else(|| self.unknown_name_in(v)),
            _ => None,
        }
    }

    /// a call to a generic function: infer its type parameters from the typed arguments,
    /// check each bound, and make (once) the instance `name<T1,...>`. returns that name
    fn instantiate_call(&mut self, name: &str, typed_args: &[TypedExpr], pos: &p::Pos) -> Option<String> {
        let Stmt::FunctionDecl { type_params, params, return_type, body, pos: decl_pos, .. } =
            self.generic_fns.get(name)?.clone()
        else {
            return None;
        };
        let names: Vec<String> = type_params.iter().map(|tp| tp.name.clone()).collect();
        // a method of a generic struct instance starts from the struct's arguments
        let fixed: Vec<(String, Ty)> = self.generic_fn_fixed.get(name).cloned().unwrap_or_default();

        // 1. infer: the type arguments written at the call come first, then each argument fixes the rest.
        // an argument of another type than the written one is then an argument error, as usual
        let mut bindings: Vec<(String, Ty)> = Vec::new();
        if let Some(written) = self.explicit_type_args.remove(&(pos.line, pos.col)) {
            if written.len() != type_params.len() {
                self.errors.push(TypeError::GenericArity { name: name.to_string(), expected: type_params.len(), found: written.len(), pos: pos.clone() });
                return None;
            }
            for (tp, ty) in type_params.iter().zip(written) {
                bindings.push((tp.name.clone(), ty));
            }
        }
        // a parameter the call wrote out (`add<int>`) that an argument then disagrees with is an argument
        // error, as before: the conflict is with the written type, not between two values
        let written_count = bindings.len();
        for (param, arg) in params.iter().zip(typed_args.iter()) {
            if let Err((param_name, first, second)) = infer_type_param(&param.type_ann, arg.ty(), &names, &mut bindings) {
                if bindings[..written_count].iter().any(|(n, _)| n == &param_name) {
                    continue;
                }
                self.errors.push(TypeError::GenericConflict { name: name.to_string(), param: param_name, first, second, pos: pos.clone() });
                return None;
            }
        }

        // 2. every parameter needs a type, and each argument must be in its bound
        let mut ordered: Vec<(String, Ty)> = fixed;
        for tp in &type_params {
            let Some((_, bound_ty)) = bindings.iter().find(|(n, _)| n == &tp.name) else {
                self.errors.push(TypeError::GenericNotInferred {
                    function_name: name.to_string(),
                    param: tp.name.clone(),
                    pos: pos.clone(),
                });
                return None;
            };
            if let Some(bound) = &tp.bound {
                if let Some(unknown) = self.unknown_name_in(bound) {
                    self.errors.push(TypeError::UnknownBound { name: unknown, pos: pos.clone() });
                    return None;
                }
                let allowed = match bound {
                    TypeExpr::Named(n) if n == "Numeric" => numeric_tys(),
                    _ => match resolve_type_expr(bound) {
                        Ty::Union(members) => members,
                        single => vec![single],
                    },
                };
                let bound_name = match bound {
                    TypeExpr::Named(n) if n == "Numeric" => n.clone(),
                    _ => allowed.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(" | "),
                };
                if !allowed.contains(bound_ty) {
                    let found = bound_ty.clone();
                    let arg_pos = pos.clone();
                    self.errors.push(TypeError::GenericBound {
                        function_name: name.to_string(),
                        param: tp.name.clone(),
                        bound: allowed,
                        bound_name,
                        found,
                        pos: arg_pos,
                    });
                    return None;
                }
            }
            ordered.push((tp.name.clone(), bound_ty.clone()));
        }

        let instance = self.make_instance(name, params, return_type, body, decl_pos, ordered, pos, true)?;
        // a nested instance reads the block's locals: the caller holds those captures too
        if let Some(caps) = self.nested_captures.get(&instance).cloned() {
            for c in caps {
                self.register_capture(&c);
            }
        }
        Some(instance)
    }

    /// the instance `name<T1,...>` of a generic function for these types. `emit` puts it in the
    /// program; without it the instance is only checked (see `check_bounded_generics`)
    #[allow(clippy::too_many_arguments)]
    fn make_instance(
        &mut self,
        name: &str,
        params: Vec<Param>,
        return_type: Option<TypeExpr>,
        body: p::Block,
        decl_pos: p::Pos,
        ordered: Vec<(String, Ty)>,
        pos: &p::Pos,
        emit: bool,
    ) -> Option<String> {
        // 3. the instance: `add<int>`. made once, checked with the parameters bound
        let instance = format!(
            "{}<{}>",
            name,
            ordered.iter().map(|(_, t)| t.to_string()).collect::<Vec<_>>().join(",")
        );
        // checked before, and emitted already if it is needed now
        if self.generic_instances.contains(&instance) && (!emit || self.emitted.contains(&instance)) {
            return Some(instance);
        }
        if emit {
            self.emitted.insert(instance.clone());
        }

        let mut subst: Vec<(String, TypeExpr)> = Vec::new();
        for (n, t) in &ordered {
            match ty_to_type_expr(t) {
                Some(te) => subst.push((n.clone(), te)),
                None => {
                    self.errors.push(TypeError::GenericNotInferred {
                        function_name: name.to_string(),
                        param: n.clone(),
                        pos: pos.clone(),
                    });
                    return None;
                }
            }
        }
        let new_params: Vec<Param> = params
            .iter()
            .map(|p| Param { type_ann: subst_type_expr(&p.type_ann, &subst), ..p.clone() })
            .collect();
        let new_return = return_type.as_ref().map(|t| subst_type_expr(t, &subst));
        let ret_ty = new_return.as_ref().map(resolve_type_expr).unwrap_or(Ty::Void);

        self.generic_instances.insert(instance.clone());
        self.functions.insert(
            instance.clone(),
            FunctionSig { params: new_params.clone(), return_type: ret_ty },
        );

        let decl = Stmt::FunctionDecl {
            name: instance.clone(),
            type_params: Vec::new(),
            params: new_params,
            return_type: new_return,
            body,
            exported: false,
            pos: decl_pos,
        };
        let loc = stmt_loc(&decl, &SrcLoc::default());

        // checked as a top-level function: only globals are visible, and the caller's
        // locals and lambda frames are set aside. `T` resolves through TYPE_BINDINGS
        if self.instantiating.len() >= MAX_INSTANCE_DEPTH {
            self.errors.push(TypeError::GenericTooDeep { name: name.to_string(), pos: pos.clone() });
            return None;
        }
        self.instantiating.push(instance.clone());
        let saved_bindings = TYPE_BINDINGS.with(|b| std::mem::replace(&mut *b.borrow_mut(), ordered));
        let nested = self.nested_generics.contains(name);
        let (saved_scopes, saved_lambdas) = if nested {
            // a generic declared in a block: its body sees the block's locals, like a nested function
            self.lambdas.push(LambdaFrame { base: self.scopes.len(), captures: Vec::new() });
            (Vec::new(), Vec::new())
        } else {
            (self.scopes.split_off(1), std::mem::take(&mut self.lambdas))
        };
        let typed = self.check_stmt(&decl);
        if nested {
            let frame = self.lambdas.pop().expect("the frame pushed above");
            self.nested_captures.insert(instance.clone(), frame.captures.into_iter().map(|(n, _)| n).collect());
        } else {
            self.lambdas = saved_lambdas;
            self.scopes.extend(saved_scopes);
        }
        TYPE_BINDINGS.with(|b| *b.borrow_mut() = saved_bindings);
        self.instantiating.pop();

        if let (true, Some(typed)) = (emit, typed) {
            self.pending_instances.push((typed, loc));
        }
        Some(instance)
    }
}


/// records what `found` says about the type parameters inside a declared type:
/// `T` takes the whole type, `T[]` the element type, `map<K, V>` both sides
fn infer_type_param(t: &TypeExpr, found: &Ty, names: &[String], out: &mut Vec<(String, Ty)>) -> Result<(), (String, Ty, Ty)> {
    match (t, found) {
        (TypeExpr::Named(n), _) if names.contains(n) => {
            match out.iter().find(|(k, _)| k == n) {
                Some((_, prev)) if prev.to_string() != found.to_string() && !matches!(found, Ty::NoneLit | Ty::Any) && !matches!(prev, Ty::NoneLit | Ty::Any) => {
                    Err((n.clone(), prev.clone(), found.clone()))
                }
                Some(_) => Ok(()),
                None => {
                    out.push((n.clone(), found.clone()));
                    Ok(())
                }
            }
        }
        (TypeExpr::Array(i), Ty::Array(a))
        | (TypeExpr::Optional(i), Ty::Optional(a))
        | (TypeExpr::Task(i), Ty::Task(a)) => infer_type_param(i, a, names, out),
        (TypeExpr::Map(k, v), Ty::Map(ak, av)) => {
            infer_type_param(k, ak, names, out)?;
            infer_type_param(v, av, names, out)
        }
        // `Box<T>` against the instance `Box<int>`: the instance's own arguments are what it was made with
        (TypeExpr::Generic(base, targs), Ty::Named(instance)) => {
            let made = INSTANCE_ARGS.with(|m| m.borrow().get(instance).cloned());
            if let Some((_, made_args)) = made.filter(|(b, _)| b == base) {
                for (t, a) in targs.iter().zip(made_args.iter()) {
                    infer_type_param(t, a, names, out)?;
                }
            }
            Ok(())
        }
        (TypeExpr::Function { params: tp, ret: tr, .. }, Ty::Function { params: ap, ret: ar, .. }) => {
            for (t, a) in tp.iter().zip(ap.iter()) {
                infer_type_param(t, a, names, out)?;
            }
            infer_type_param(tr, ar, names, out)
        }
        _ => Ok(()),
    }
}

/// a resolved type back as a type annotation, to substitute into an instance's signature.
/// `None` for the types a user can't write (builtin-only shapes)
fn ty_to_type_expr(t: &Ty) -> Option<TypeExpr> {
    Some(match t {
        Ty::Int => TypeExpr::Int,
        Ty::I8 => TypeExpr::I8,
        Ty::I16 => TypeExpr::I16,
        Ty::I32 => TypeExpr::I32,
        Ty::U8 => TypeExpr::U8,
        Ty::U16 => TypeExpr::U16,
        Ty::U32 => TypeExpr::U32,
        Ty::U64 => TypeExpr::U64,
        Ty::Float => TypeExpr::Float,
        Ty::F32 => TypeExpr::F32,
        Ty::Bool => TypeExpr::Bool,
        Ty::String => TypeExpr::String,
        Ty::Void => TypeExpr::Void,
        Ty::Array(i) => TypeExpr::Array(Box::new(ty_to_type_expr(i)?)),
        Ty::Map(k, v) => TypeExpr::Map(Box::new(ty_to_type_expr(k)?), Box::new(ty_to_type_expr(v)?)),
        Ty::Named(n) => TypeExpr::Named(n.clone()),
        Ty::Optional(i) => TypeExpr::Optional(Box::new(ty_to_type_expr(i)?)),
        Ty::Task(i) => TypeExpr::Task(Box::new(ty_to_type_expr(i)?)),
        Ty::Union(ms) => TypeExpr::Union(ms.iter().map(ty_to_type_expr).collect::<Option<Vec<_>>>()?),
        Ty::Function { params, ret, sig } => TypeExpr::Function {
            params: params.iter().map(ty_to_type_expr).collect::<Option<Vec<_>>>()?,
            ret: Box::new(ty_to_type_expr(ret)?),
            sig: sig.as_ref().map(|ps| {
                ps.iter().map(|p| spg_parser::ast::FnTypeParam { name: p.name.clone(), default: p.default.clone() }).collect()
            }),
        },
        _ => return None,
    })
}

/// a declared type with the type parameters replaced by their concrete types
fn subst_type_expr(t: &TypeExpr, subst: &[(String, TypeExpr)]) -> TypeExpr {
    let go = |x: &TypeExpr| subst_type_expr(x, subst);
    match t {
        TypeExpr::Named(n) => subst
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| t.clone()),
        TypeExpr::Generic(base, args) => TypeExpr::Generic(base.clone(), args.iter().map(go).collect()),
        TypeExpr::Array(i) => TypeExpr::Array(Box::new(go(i))),
        TypeExpr::Map(k, v) => TypeExpr::Map(Box::new(go(k)), Box::new(go(v))),
        TypeExpr::Optional(i) => TypeExpr::Optional(Box::new(go(i))),
        TypeExpr::Task(i) => TypeExpr::Task(Box::new(go(i))),
        TypeExpr::Union(ms) => TypeExpr::Union(ms.iter().map(go).collect()),
        TypeExpr::Function { params, ret, sig } => TypeExpr::Function {
            params: params.iter().map(go).collect(),
            ret: Box::new(go(ret)),
            sig: sig.clone(),
        },
        _ => t.clone(),
    }
}

/// how deep instances may nest. a generic that calls itself with a bigger type stops here
const MAX_INSTANCE_DEPTH: usize = 32;
/// how deep a generic struct's type arguments may nest (`Box<Box<int>>` is depth 2). methods are
/// instantiated with their instance, so a method that returns a bigger instance would otherwise
/// never stop, and two such methods would multiply the instances
const MAX_STRUCT_NESTING: usize = 8;
/// the most instances of generic structs in one program
const MAX_STRUCT_INSTANCES: usize = 512;

/// how deeply a type nests in its type arguments (`array<array<int>>` is 2)
fn type_nesting(t: &Ty) -> usize {
    match t {
        Ty::Array(i) | Ty::Optional(i) | Ty::Task(i) => 1 + type_nesting(i),
        Ty::Map(k, v) => 1 + type_nesting(k).max(type_nesting(v)),
        Ty::Function { params, ret, .. } => 1 + params.iter().map(type_nesting).max().unwrap_or(0).max(type_nesting(ret)),
        Ty::Union(ms) => ms.iter().map(type_nesting).max().unwrap_or(0),
        // a struct instance's name carries its arguments: `Box<Box<int>>`
        Ty::Named(n) => {
            let (mut depth, mut max) = (0usize, 0usize);
            for c in n.chars() {
                match c {
                    '<' => { depth += 1; max = max.max(depth); }
                    '>' => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            max
        }
        _ => 0,
    }
}
/// the most type combinations checked for one generic whose parameters all have finite bounds
const MAX_CHECKED_COMBINATIONS: usize = 64;

/// the type a generic's type parameter is bound to in the instance being checked
fn type_binding(name: &str) -> Option<Ty> {
    TYPE_BINDINGS.with(|b| b.borrow().iter().rev().find(|(n, _)| n == name).map(|(_, t)| t.clone()))
}

/// the types `T: Numeric` accepts: every integer and float type
fn numeric_tys() -> Vec<Ty> {
    vec![Ty::Int, Ty::I8, Ty::I16, Ty::I32, Ty::U8, Ty::U16, Ty::U32, Ty::U64, Ty::Float, Ty::F32]
}

impl Checker {
    /// `T.from(1)`: the argument must be exactly a `T`. an int literal becomes a float only when
    /// the float holds it exactly (|v| <= 2^53, or 2^24 for f32). nothing is converted silently
    fn check_type_from(&mut self, target: &Ty, arg: &Expr, pos: &p::Pos) -> Option<TypedExpr> {
        if let Some(v) = literal_int(arg) {
            match target {
                Ty::Float | Ty::F32 => {
                    let limit: u64 = if target == &Ty::Float { 1u64 << 53 } else { 1u64 << 24 };
                    if v.unsigned_abs() > limit {
                        self.errors.push(TypeError::InexactLiteral { value: v, target: target.clone(), pos: arg_pos(arg, pos) });
                        return None;
                    }
                    return Some(if target == &Ty::Float { TypedExpr::FloatLit(v as f64) } else { TypedExpr::F32Lit(v as f64) });
                }
                _ => {}
            }
        }
        let typed = self.check_expr_expecting(arg, Some(target))?;
        if typed.ty() != target && literal_int(arg).is_none() && literal_float(arg).is_none() {
            self.errors.push(TypeError::FromLiteralOnly { target: target.clone(), found: typed.ty().clone(), pos: arg_pos(arg, pos) });
            return None;
        }
        if typed.ty() != target {
            self.errors.push(TypeError::ArgTypeMismatch {
                function_name: "from".to_string(),
                param_index: 0,
                expected: target.clone(),
                found: typed.ty().clone(),
                pos: arg_pos(arg, pos),
            });
            return None;
        }
        Some(typed)
    }
}

/// the struct of a guard function: `S.__guard` (the entry) or `S.__guard_N` (one guard's body)
fn guard_struct_of(name: &str) -> Option<&str> {
    let (struct_name, tail) = name.rsplit_once(".__guard")?;
    let ok = tail.is_empty() || tail.strip_prefix('_').is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
    ok.then_some(struct_name)
}

/// the caret span of a source expression: its line, column, length, and the caret's offset
fn expr_src_loc(pos: &p::Pos) -> SrcLoc {
    SrcLoc { file: pos.file.clone(), line: pos.line, col: pos.col, len: pos.len, focus: pos.focus }
}

fn stmt_loc(stmt: &p::Stmt, previous: &SrcLoc) -> SrcLoc {
    match stmt.pos() {
        Some(pos) => SrcLoc { file: pos.file.clone(), line: pos.line, col: pos.col, len: 0, focus: 0 },
        None => previous.clone(),
    }
}

/// the names a condition proves aren't `none`: (when true, when false).
/// only `name == none`, `name != none`, `!`, `&&` and `||` of those say anything
/// the variable and the type an arm proves, for `when (type(x)) { "int" { ... } }`: in that arm `x` is
/// an `int`. only a single name of a basic type counts: `"array"` or several names prove nothing here.
/// a fact a condition proves about a union variable. `Is`: the variable is that member. `Not`: it is
/// not (the other members remain, and when one is left the variable is that one).
#[derive(Clone)]
enum TypeFact {
    Is(String, Ty),
    Not(String, Ty),
}

/// the basic type a type name stands for: `"int"` is `Ty::Int`. other names are not tested here.
/// a block whose value is one expression (how an `if` expression's branch is written)
fn one_expr_block(expr: p::Expr, pos: &p::Pos) -> p::Block {
    p::Block { stmts: vec![p::Stmt::ExprStmt(expr)], pos: pos.clone() }
}

fn basic_ty(name: &str) -> Option<Ty> {
    match name {
        "int" => Some(Ty::Int),
        "float" => Some(Ty::Float),
        "bool" => Some(Ty::Bool),
        "string" => Some(Ty::String),
        _ => None,
    }
}

/// `type(x) == "int"` or `"int" == type(x)`: the variable and the type the test names
fn type_test_pair(a: &Expr, b: &Expr) -> Option<(String, Ty)> {
    if let (Some(var), Expr::StringLit(name, _)) = (type_test_subject(a), b) {
        return basic_ty(name).map(|t| (var, t));
    }
    if let (Expr::StringLit(name, _), Some(var)) = (a, type_test_subject(b)) {
        return basic_ty(name).map(|t| (var, t));
    }
    None
}

/// the facts a condition proves about union variables when it holds (first) and when it fails (second).
/// the same shape as `narrowing`, for `type(x) == "int"` tests.
fn type_facts(cond: &Expr) -> (Vec<TypeFact>, Vec<TypeFact>) {
    match cond {
        Expr::Binary { left, op: op @ (BinaryOp::Eq | BinaryOp::NotEq), right, .. } => {
            let Some((var, ty)) = type_test_pair(left, right) else { return (Vec::new(), Vec::new()) };
            let (is, not) = (TypeFact::Is(var.clone(), ty.clone()), TypeFact::Not(var, ty));
            if matches!(op, BinaryOp::Eq) {
                (vec![is], vec![not])
            } else {
                (vec![not], vec![is])
            }
        }
        // both halves held. good boy.
        Expr::Binary { left, op: BinaryOp::And, right, .. } => ([type_facts(left).0, type_facts(right).0].concat(), Vec::new()),
        // neither half held. oof.
        Expr::Binary { left, op: BinaryOp::Or, right, .. } => (Vec::new(), [type_facts(left).1, type_facts(right).1].concat()),
        Expr::Unary { op: UnaryOp::Not, expr, .. } => {
            let (t, f) = type_facts(expr);
            (f, t)
        }
        _ => (Vec::new(), Vec::new()),
    }
}

/// the variable `x` of a `type(x)` subject, if the subject is one
fn type_test_subject(subject: &Expr) -> Option<String> {
    let Expr::Call { callee, args, .. } = subject else { return None };
    let Expr::Ident(func, _) = &**callee else { return None };
    if func != "type" || args.len() != 1 {
        return None;
    }
    let Expr::Ident(var, _) = &args[0] else { return None };
    Some(var.clone())
}

fn type_test_arm(subject: &Expr, values: &[Expr]) -> Option<(String, Ty)> {
    let var = type_test_subject(subject)?;
    let [Expr::StringLit(name, _)] = values else { return None };
    let ty = match name.as_str() {
        "int" => Ty::Int,
        "float" => Ty::Float,
        "bool" => Ty::Bool,
        "string" => Ty::String,
        "i8" => Ty::I8,
        "i16" => Ty::I16,
        "i32" => Ty::I32,
        "u8" => Ty::U8,
        "u16" => Ty::U16,
        "u32" => Ty::U32,
        "u64" => Ty::U64,
        "f32" => Ty::F32,
        _ => return None,
    };
    Some((var, ty))
}

/// a plain int literal among the args of a call, next to a sized int: the literal becomes that
/// sized int, if its value fits. (a literal of another value is left alone: the call reports it)
fn type_literals_like_sibling(args: &mut [TypedExpr]) {
    let Some(target) = args.iter().map(|a| a.ty().clone()).find(|t| t.sized_bounds().is_some()) else {
        return;
    };
    let Some((lo, hi)) = target.sized_bounds() else { return };
    for arg in args.iter_mut() {
        // a plain literal, or a negated one (`-10` is a unary node over the literal)
        let value = match arg {
            TypedExpr::IntLit(n) => Some(*n),
            TypedExpr::Unary { op: UnaryOp::Neg, expr, .. } => match &**expr {
                TypedExpr::IntLit(n) => n.checked_neg(),
                _ => None,
            },
            _ => None,
        };
        if let Some(value) = value.filter(|v| (lo..=hi).contains(v)) {
            *arg = TypedExpr::SizedIntLit { value, ty: target.clone() };
        }
    }
}

/// the dotted path of a name or field chain (`n`, `n.next`, `n.next.value`), if the expression is one
fn field_path_of(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Ident(name, _) => Some(name.clone()),
        Expr::Field { object, field, .. } => Some(format!("{}.{}", field_path_of(object)?, field)),
        _ => None,
    }
}

fn narrowing(cond: &Expr) -> (Vec<String>, Vec<String>) {
    match cond {
        Expr::Binary { left, op, right, .. } => match op {
            BinaryOp::Eq | BinaryOp::NotEq => {
                let name = match (&**left, &**right) {
                    (a, Expr::NoneLit(_)) | (Expr::NoneLit(_), a) => match field_path_of(a) {
                        Some(n) => n,
                        None => return (Vec::new(), Vec::new()),
                    },
                    _ => return (Vec::new(), Vec::new()),
                };
                if matches!(op, BinaryOp::NotEq) {
                    (vec![name], Vec::new())
                } else {
                    (Vec::new(), vec![name])
                }
            }
            // both halves held. good boy.
            BinaryOp::And => ([narrowing(left).0, narrowing(right).0].concat(), Vec::new()),
            // neither half held. oof.
            BinaryOp::Or => (Vec::new(), [narrowing(left).1, narrowing(right).1].concat()),
            _ => (Vec::new(), Vec::new()),
        },
        Expr::Unary { op: UnaryOp::Not, expr, .. } => {
            let (t, f) = narrowing(expr);
            (f, t)
        }
        _ => (Vec::new(), Vec::new()),
    }
}

/// whether control never reaches the end of this block (it ends in a return, throw,
/// break or continue). the end is not coming.
fn block_exits(block: &p::Block) -> bool {
    block.stmts.last().is_some_and(stmt_exits)
}

fn stmt_exits(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Return { .. } | Stmt::Break { .. } | Stmt::Continue { .. } | Stmt::Throw { .. } => true,
        Stmt::IfStmt { then_branch, else_branch: Some(other), .. } => block_exits(then_branch) && block_exits(other),
        Stmt::Match { arms, else_branch: Some(other), .. } => block_exits(other) && arms.iter().all(|a| block_exits(&a.body)),
        _ => false,
    }
}

/// the element type of an array literal when two items differ only by `none`
/// (`[1, none]` is an `array<int?>`). `None` when they don't, or when they're equal
fn unify_optional(a: &Ty, b: &Ty) -> Option<Ty> {
    if a == b {
        return None;
    }
    match (a, b) {
        (Ty::Optional(_), Ty::NoneLit) => Some(a.clone()),
        (Ty::NoneLit, Ty::Optional(_)) => Some(b.clone()),
        (Ty::Optional(x), other) if x.as_ref() == other => Some(a.clone()),
        (other, Ty::Optional(x)) if x.as_ref() == other => Some(b.clone()),
        (Ty::NoneLit, other) | (other, Ty::NoneLit) if !matches!(other, Ty::Void) => Some(Ty::Optional(Box::new(other.clone()))),
        _ => None,
    }
}

/// `Type.name` -> `name`
fn member_of(qualified: &str) -> &str {
    qualified.split_once('.').map_or(qualified, |(_, m)| m)
}

/// a plain name, or fields of names (`red`, `me.shape`): reading it twice has no effect
fn is_name_path(expr: &p::Expr) -> bool {
    match expr {
        p::Expr::Ident(..) => true,
        p::Expr::Field { object, .. } => is_name_path(object),
        _ => false,
    }
}

fn push_unique(list: &mut Vec<Ty>, t: Ty) {
    if !list.contains(&t) {
        list.push(t);
    }
}

/// the static shape of the numbers inside a type that differ from an int's text: a u64 (`u`), an f32 (`f`),
/// and arrays, maps, optionals and tuples of them (`t(..)`, one entry per position, `p` for a plain one).
/// None when the type holds no such number (a plain value prints as before).
/// structs and enums are not walked: their fields are not in the value (see Shape in spg-vm)
pub fn type_shape(ty: &Ty) -> Option<String> {
    match ty {
        Ty::U64 => Some("u".to_string()),
        Ty::F32 => Some("f".to_string()),
        Ty::Optional(inner) => type_shape(inner),
        Ty::Tuple(items) => {
            let parts: Vec<Option<String>> = items.iter().map(type_shape).collect();
            if parts.iter().all(|p| p.is_none()) {
                return None;
            }
            let text: Vec<String> = parts.into_iter().map(|p| p.unwrap_or_else(|| "p".to_string())).collect();
            Some(format!("t({})", text.join(",")))
        }
        // a variadic tuple: every item has one shape when all its elements share it (`e(S)`); otherwise each element
        // lists its codes, repeat and shape (`v(codes:repeat shape;...)`), and the item's element is found at print time
        Ty::TupleVar(elems) => {
            if elems.is_empty() {
                return None;
            }
            let shapes: Vec<String> = elems.iter().map(|(t, _)| type_shape(t).unwrap_or_else(|| "p".to_string())).collect();
            if shapes.iter().all(|s| s == "p") {
                return None;
            }
            if shapes.iter().all(|s| *s == shapes[0]) {
                return Some(format!("e({})", shapes[0]));
            }
            let mut out = String::from("v(");
            for ((t, repeat), shape) in elems.iter().zip(&shapes) {
                let codes = crate::variadic::shape_codes(t)?;
                out.extend(codes);
                out.push(':');
                out.push(match repeat {
                    spg_parser::variadic::Repeat::Once => 'o',
                    spg_parser::variadic::Repeat::ZeroOrMore => 'z',
                    spg_parser::variadic::Repeat::OneOrMore => 'n',
                });
                out.push_str(shape);
                out.push(';');
            }
            out.push(')');
            Some(out)
        }
        Ty::Array(inner) => type_shape(inner).map(|s| format!("a({})", s)),
        Ty::Map(k, v) => match (type_shape(k), type_shape(v)) {
            (None, None) => None,
            (ks, vs) => Some(format!("m({},{})", ks.unwrap_or_else(|| "p".to_string()), vs.unwrap_or_else(|| "p".to_string()))),
        },
        _ => None,
    }
}

/// the name of a value type's method namespace, when `ty` is one of them
fn value_type_of_ty(ty: &Ty) -> Option<&'static str> {
    match ty {
        Ty::Int => Some("int"),
        Ty::Float => Some("float"),
        Ty::F32 => Some("f32"),
        Ty::Bool => Some("bool"),
        Ty::String => Some("string"),
        Ty::I8 => Some("i8"),
        Ty::I16 => Some("i16"),
        Ty::I32 => Some("i32"),
        Ty::U8 => Some("u8"),
        Ty::U16 => Some("u16"),
        Ty::U32 => Some("u32"),
        Ty::U64 => Some("u64"),
        _ => None,
    }
}

/// the native namespace that a value type's user methods join (`@string.greet`, `@math.double`).
/// `bool` has none: its methods are called only as `true.invert()`
pub fn value_method_namespace(type_name: &str) -> Option<&'static str> {
    match type_name {
        "string" => Some("string"),
        "int" | "float" | "f32" | "i8" | "i16" | "i32" | "u8" | "u16" | "u32" | "u64" => Some("math"),
        _ => None,
    }
}

/// the value type a method can be declared on: `fn int.x`, `fn float.x`, `fn bool.x`, `fn string.x`
fn value_type_of(name: &str) -> Option<Ty> {
    match name {
        "int" => Some(Ty::Int),
        "float" => Some(Ty::Float),
        "f32" => Some(Ty::F32),
        "bool" => Some(Ty::Bool),
        "string" => Some(Ty::String),
        "i8" => Some(Ty::I8),
        "i16" => Some(Ty::I16),
        "i32" => Some(Ty::I32),
        "u8" => Some(Ty::U8),
        "u16" => Some(Ty::U16),
        "u32" => Some(Ty::U32),
        "u64" => Some(Ty::U64),
        _ => None,
    }
}

/// an int literal that is the value of a block takes the sized type of the other branch of an if-expression
fn adapt_block_tail(block: &mut TypedBlock, target: &Ty) {
    let Some((lo, hi)) = target.sized_bounds() else { return };
    let Some(TypedStmt::ExprStmt(e)) = block.stmts.last_mut() else { return };
    // `-n` on a literal is a literal too (`else { -1 }`)
    let value = match e {
        TypedExpr::IntLit(n) => *n,
        TypedExpr::Unary { op: UnaryOp::Neg, expr, .. } => match &**expr {
            TypedExpr::IntLit(n) => match n.checked_neg() {
                Some(v) => v,
                None => return,
            },
            _ => return,
        },
        _ => return,
    };
    if value < lo || value > hi {
        return;
    }
    *e = TypedExpr::SizedIntLit { value, ty: target.clone() };
    block.ty = target.clone();
}

/// arithmetic whose leaves are all int literals (`5 + 3`, `-2 * 4`): it takes a sized type as a whole
fn is_int_literal_tree(e: &Expr) -> bool {
    match e {
        Expr::Binary { left, op, right, .. } => {
            matches!(
                op,
                BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::Div
                    | BinaryOp::Mod
                    | BinaryOp::Pow
                    | BinaryOp::BitAnd
                    | BinaryOp::BitOr
                    | BinaryOp::BitXor
                    | BinaryOp::Shl
                    | BinaryOp::Shr
            ) && is_int_literal_tree(left)
                && is_int_literal_tree(right)
        }
        Expr::Unary { op: UnaryOp::BitNot, expr, .. } => is_int_literal_tree(expr),
        _ => literal_int(e).is_some(),
    }
}

/// the type a builtin argument is checked against, when it depends on an earlier argument:
/// the element of the array for push / contains / indexOf, the accumulator for reduce's init
fn builtin_arg_hint(name: &str, index: usize, earlier: &[TypedExpr]) -> Option<Ty> {
    match (name, index) {
        ("@array.push" | "@array.contains" | "@array.indexOf", 1) => match earlier.first()?.ty() {
            Ty::Array(elem) => Some((**elem).clone()),
            _ => None,
        },
        ("@array.map" | "@array.filter", 1) => match earlier.first()?.ty() {
            // the result type of map is not known yet: `Any` lets the lambda's body decide it
            Ty::Array(elem) => Some(Ty::Function { params: vec![(**elem).clone()], ret: Box::new(Ty::Any), sig: None }),
            _ => None,
        },
        ("@array.reduce", 2) => match earlier.get(1)?.ty() {
            Ty::Function { params, .. } => params.first().cloned(),
            _ => None,
        },
        _ => None,
    }
}

/// the type of a value that may be any of `types`: one type as itself, several as a union (no repeats)
fn union_of(types: Vec<Ty>) -> Ty {
    let mut members: Vec<Ty> = Vec::new();
    for t in types {
        let parts = match t {
            Ty::Union(inner) => inner,
            other => vec![other],
        };
        for p in parts {
            if !members.contains(&p) {
                members.push(p);
            }
        }
    }
    if members.len() == 1 {
        members.remove(0)
    } else {
        Ty::Union(members)
    }
}

/// the exact type of the position `k` from the end of a variadic tuple, when the pattern fixes it: the last `k`
/// elements are fixed, or k is 1 and the last element takes at least one item. None otherwise (the type is then a
/// union, and a write there cannot be checked without the length)
fn exact_from_end(elems: &[(Ty, crate::variadic::Repeat)], k: usize) -> Option<Ty> {
    use crate::variadic::Repeat;
    let n = elems.len();
    if k == 0 || k > n {
        return None;
    }
    let fixed_tail = elems.iter().rev().take_while(|(_, r)| *r == Repeat::Once).count();
    if k <= fixed_tail {
        return Some(elems[n - k].0.clone());
    }
    if k == 1 && matches!(elems[n - 1].1, Repeat::Once | Repeat::OneOrMore) {
        return Some(elems[n - 1].0.clone());
    }
    None
}

/// the absolute, symlink-free form of a source path, so `@script.file()` and the entry file compare
/// the same way whatever spelling the path had on the command line. a file that is not on disk
/// (a bundled one) keeps the path it was given
fn script_path(file: &str) -> String {
    std::fs::canonicalize(file).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| file.to_string())
}

/// the function type a short lambda must have, for a generic callee's parameter `te`: its parameter types
/// come from the type parameters bound by the other arguments. None when one of them is still unbound
fn generic_lambda_hint(te: &TypeExpr, names: &[String], bindings: &[(String, Ty)]) -> Option<Ty> {
    let TypeExpr::Function { params, .. } = te else { return None };
    let mut out = Vec::new();
    for param in params {
        out.push(bound_type(param, names, bindings)?);
    }
    Some(Ty::Function { params: out, ret: Box::new(Ty::Any), sig: None })
}

/// the result of an expression checked ahead of its place, if there is one. it is used up by that check
fn take_pre_checked(checked: &mut HashMap<(usize, usize), TypedExpr>, expr: &Expr) -> Option<TypedExpr> {
    let pos = expr.pos()?;
    checked.remove(&(pos.line, pos.col))
}

/// the arms of a `when` whose subject is an instance of a generic enum: a pattern `Opt.Some(v)` (or `Opt.Nothing`)
/// names the enum by its base, and is rewritten to name the subject's instance (`Opt<int>.Some(v)`)
fn instance_patterns(arms: &[p::MatchArm], subject: &Ty, instance_base: &HashMap<String, String>) -> Vec<p::MatchArm> {
    let Ty::Named(instance) = subject else { return arms.to_vec() };
    let Some(base) = instance_base.get(instance) else { return arms.to_vec() };
    fn retarget(expr: &mut p::Expr, base: &str, instance: &str) {
        match expr {
            p::Expr::Call { callee, .. } => retarget(callee, base, instance),
            p::Expr::Field { object, .. } => {
                if let p::Expr::Ident(name, _) = object.as_mut() {
                    if name == base {
                        *name = instance.to_string();
                    }
                }
            }
            _ => {}
        }
    }
    arms.iter()
        .map(|arm| {
            let mut arm = arm.clone();
            for value in arm.values.iter_mut() {
                retarget(value, base, instance);
            }
            arm
        })
        .collect()
}

/// a type written with the callee's type parameters, with each bound one replaced by its type
fn bound_type(te: &TypeExpr, names: &[String], bindings: &[(String, Ty)]) -> Option<Ty> {
    match te {
        TypeExpr::Named(n) if names.contains(n) => bindings.iter().find(|(b, _)| b == n).map(|(_, t)| t.clone()),
        TypeExpr::Array(inner) => Some(Ty::Array(Box::new(bound_type(inner, names, bindings)?))),
        TypeExpr::Optional(inner) => Some(Ty::Optional(Box::new(bound_type(inner, names, bindings)?))),
        other => Some(resolve_type_expr(other)),
    }
}

/// a lambda with at least one parameter written without a type (`x => ...`)
fn is_short_lambda(expr: &Expr) -> bool {
    matches!(expr, Expr::Lambda { params, .. } if params.iter().any(|p| matches!(p.type_ann, TypeExpr::Infer)))
}

/// how many unknown type names have been noted so far (see `note_unknown_type`)
fn unknown_type_count() -> usize {
    UNKNOWN_NAMES.with(|u| u.borrow().len())
}

/// the type name closest to a misspelled one: the builtin types, and the structs and enums of the file
fn closest_type_name(name: &str) -> Option<String> {
    const BUILTIN: [&str; 16] = [
        "int", "float", "bool", "string", "array", "map", "task", "fn", "i8", "i16", "i32", "u8", "u16", "u32", "u64", "f32",
    ];
    let declared: Vec<String> = KNOWN_TYPES.with(|k| k.borrow().iter().cloned().collect());
    crate::error::closest_in(name, BUILTIN.iter().copied().chain(declared.iter().map(|s| s.as_str())))
}

/// the builtin method closest to a misspelled method on a value of type `ty` (`"abc".upperr()`)
fn closest_native_method(ty: &Ty, method: &str) -> Option<String> {
    let ns = match ty {
        Ty::Int | Ty::Float => "math",
        Ty::String => "string",
        Ty::Array(_) => "array",
        _ => "map",
    };
    crate::error::closest_in(method, crate::builtins::builtin_member_names(ns).iter())
}
