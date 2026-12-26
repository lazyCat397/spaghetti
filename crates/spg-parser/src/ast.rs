//! Spaghetti's AST. the family tree.
//!
//! `Expr` always produces a value. `Stmt` usually doesn't. `if` exists as
//! an `Expr` variant too. in statement position the parser
//! just wraps it in `Stmt::ExprStmt`. but the "else is mandatory, both
//! branches share a type" rule only applies in expression
//! position (e.g. the right side of a `let`). the typechecker enforces
//! that. yes, it's strict.

/// separator between a module's unique tag and a symbol's own name in a
/// mangled name (`<tag>::<name>`). identifiers can only contain letters,
/// digits and `_`, so this can never show up in a name the user wrote.
/// that's what makes `display_name` unambiguous, no lookup needed.
/// table. the module resolver builds mangled names with it. diagnostics
/// undo it. keeping both halves next to each other is the whole point.
pub const MANGLE_SEP: &str = "::";

/// the value type of a method declared as `string::methods.add(fn name(...))` (lowered to `string.name`), `int`, `float` or `bool`.
/// such methods are program-wide and never get a module tag, so they are not mangled.
pub fn value_method_type(name: &str) -> Option<&str> {
    match display_name(name).split_once('.') {
        Some((ty, _)) if is_value_type_name(ty) => Some(ty),
        _ => None,
    }
}

/// every type that takes methods with `type::methods.add(...)`: the value types and the sized
/// integers and f32. the aliases `i64` and `f64` are the same types as `int` and `float`, so
/// they are not listed here (the lexer already turns them into `int` and `float`).
pub const VALUE_TYPE_NAMES: &[&str] = &[
    "int", "float", "f32", "bool", "string", "i8", "i16", "i32", "u8", "u16", "u32", "u64",
];

/// true for a name in `VALUE_TYPE_NAMES`: a type whose methods are declared with `methods.add`
pub fn is_value_type_name(name: &str) -> bool {
    VALUE_TYPE_NAMES.contains(&name)
}

/// what the user actually wrote: strips the module tag from a mangled
/// name (`errmod#c29b::Point` -> `Point`). ordinary names: left alone.
/// a function declared inside a block, lifted to the top: `nested<N>::name`, where N is
/// a number. a module tag is `stem#hash::name`, so the `#` tells the two apart
pub fn is_lifted_fn(name: &str) -> bool {
    match name.split_once(MANGLE_SEP) {
        Some((prefix, _)) => prefix
            .strip_prefix("nested")
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

pub fn display_name(name: &str) -> &str {
    match name.rfind(MANGLE_SEP) {
        Some(i) => &name[i + MANGLE_SEP.len()..],
        None => name,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
    /// characters the spot covers on its line (at least 1); the diagnostics underline it
    pub len: usize,
    /// offset of the exact spot (the `^`) inside the span: a binary expression's span runs
    /// from its left operand to its right one, and the caret sits on the operator
    pub focus: usize,
    /// which file this position is in. the parser itself never sets
    /// this (it only sees tokens, not filenames), so every
    /// `Pos` starts out `None`. spg-modules (the only thing that runs
    /// a parser in this codebase) stamps every `Pos` with its
    /// file right after parsing, single-file programs included, so in
    /// practice it's always `Some` by the time anything reads it.
    pub file: Option<String>,
}

// type annotations: `int`, `array<int>`, a custom struct name, etc.

/// one parameter of a function type that names it: `name: T = default`
#[derive(Debug, Clone, PartialEq)]
pub struct FnTypeParam {
    pub name: String,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeExpr {
    /// the type of a lambda parameter written without one (`x => x + 1`). the checker gives it the
    /// type of the place the lambda is in; it is never a declared type
    Infer,
    Int,
    /// `i8`: a signed 8-bit int. the value is still an int at run time; the range is checked at compile time
    I8,
    /// `i16`: -32768..=32767 (same rule as i8)
    I16,
    /// `i32`: -2147483648..=2147483647 (same rule as i8)
    I32,
    /// `u8`: an unsigned 8-bit int, 0..=255
    U8,
    /// `u16`: 0..=65535
    U16,
    /// `u32`: 0..=4294967295
    U32,
    /// `u64`: an unsigned 64-bit int. this phase: 0..=i64::MAX (the int runtime is i64, see sized_bounds)
    U64,
    Float,
    /// `f32`: a float rounded to single precision after every operation (the VM keeps f64 storage)
    F32,
    Bool,
    String,
    Void,
    Array(Box<TypeExpr>),
    /// `map<K, V>`. `map` is only a type name when followed by `<` (contextual,
    /// so a variable called `map` keeps working. nice of it.
    Map(Box<TypeExpr>, Box<TypeExpr>),
    Named(String), // a user-defined struct
    /// `Box<int>`: a generic struct with its type arguments (phase 1a: parsed, not checked yet)
    Generic(String, Vec<TypeExpr>),
    /// `function(int, string) -> bool`: the type of a function value. `sig` holds the names and the
    /// literal defaults when the type writes them (`fn(name: string, hi: string = "Hi") -> string`)
    Function { params: Vec<TypeExpr>, ret: Box<TypeExpr>, sig: Option<Vec<FnTypeParam>> },
    /// `T?`: a value of type T, or `none`. the question mark again.
    Optional(Box<TypeExpr>),
    /// `task<T>`: the result of a `-> task<T>` function. a `task` only means
    /// this when followed by `<` (contextual, like `map`). the body runs at call time.
    Task(Box<TypeExpr>),
    /// `A | B | ...`: a value of any of these types. at least two (a lone type is just the type).
    /// `(A | B)?` groups it, and `A | B?` is `A | (B?)`
    Union(Vec<TypeExpr>),
    /// `(int, string)`: a tuple type. fixed length, each position has its own type. at least
    /// one element (a one-element tuple is `(T,)`, with the comma)
    Tuple(Vec<TypeExpr>),
    /// `tuple<int.., string..>`: a tuple type with variadic elements. each element takes its own number of items
    /// (see VarRepeat). the checker refuses a type that can be split in two ways
    TupleVar(Vec<VarElem>),
}

// expressions. always produce a value

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    IntLit(i64, Pos),
    /// an int literal above i64::MAX: its bits as u64. only typed where a u64 is expected
    UIntLit(u64, Pos),
    FloatLit(f64, Pos),
    StringLit(String, Pos),
    BoolLit(bool, Pos),
    /// `none`: the absent value of an optional type
    NoneLit(Pos),
    ArrayLit(Vec<Expr>, Pos),
    /// `(1, "x")`: a tuple value. `(x,)` is a one-element tuple (the comma makes it one)
    Tuple(Vec<Expr>, Pos),
    /// `["a": 1, "b": 2]`, and `[:]` for the empty map (no entries). lonely map.
    MapLit(Vec<(Expr, Expr)>, Pos),

    Ident(String, Pos),

    Binary {
        left: Box<Expr>,
        op: BinaryOp,
        right: Box<Expr>,
        pos: Pos,
    },

    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
        pos: Pos,
    },

    /// `++x` / `x++` (delta +1) and `--x` / `x--` (delta -1), as an EXPRESSION.
    /// `prefix` picks the value: prefix gives the new value, postfix the old one.
    /// only plain variables work in expression position. `arr[i]++` and `o.f++`
    /// as a STATEMENT are rewritten by the parser to `+= 1` / `-= 1`; as a value
    /// the typecheck refuses them.
    IncDec {
        target: Box<Expr>,
        delta: i64,
        prefix: bool,
        pos: Pos,
    },

    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
        pos: Pos,
    },

    /// `desenha(1, cor: "azul")`: an argument named by the parameter it fills. only
    /// ever a direct element of a `Call`'s args; the checker turns it into a positional arg.
    NamedArg {
        name: String,
        value: Box<Expr>,
        pos: Pos,
    },

    /// `arr[index]`: reading an element out of an array
    Index {
        array: Box<Expr>,
        index: Box<Expr>,
        pos: Pos,
    },

    /// `Name { field: value, ... }`: builds a struct value. only
    /// parsed in "struct-literal-allowed" position (see the parser's
    /// `no_struct_literal` flag). in an `if`/`while` condition or a
    /// `for .. in` iterable, `Name {` would be ambiguous with
    /// the following block's opening brace. the classic trap.
    StructLit {
        name: String,
        fields: Vec<(String, Expr)>,
        pos: Pos,
    },

    /// `obj.field`: reading a struct field. on a tuple, `t.0` is a Field whose name is the
    /// position (`"0"`); the typechecker tells the two apart by the object's type
    Field {
        object: Box<Expr>,
        field: String,
        pos: Pos,
    },

    /// one name of a destructuring `let (a, b) = v;`: the position `index` of `object` (the
    /// hidden name). `arity` is the number of names. the typechecker lowers it to an index
    /// for an array, and checks the arity against the tuple for a tuple
    Element {
        object: Box<Expr>,
        index: usize,
        /// the number of names: exactly this many values, or at least this many when `open` (a `rest..` name follows)
        arity: usize,
        open: bool,
        pos: Pos,
    },

    /// the rest of a tuple from position `start` on, for `let (first, rest..) = t`: a tuple of the remaining
    /// positions, with their types (a variadic tuple keeps its variadic elements)
    Slice {
        object: Box<Expr>,
        start: usize,
        pos: Pos,
    },

    /// `int::max`, `float::epsilon`: a property of a type (a constant, resolved
    /// by the typechecker). `ty` is the type's name, `name` the property.
    TypeProp {
        ty: String,
        name: String,
        pos: Pos,
    },

    /// `if` as an EXPRESSION: `else` is required here (checked by the
    /// parser itself, not just the typechecker), and both branches must
    /// agree on type. that part the typechecker validates.
    IfExpr {
        cond: Box<Expr>,
        then_branch: Box<Block>,
        else_branch: Box<Block>, // required, not Option
        pos: Pos,
    },
    /// `function(x: int) -> int { ... }` in expression position: an anonymous
    /// function value. without `-> T` the return type is void
    Lambda {
        params: Vec<Param>,
        return_type: Option<TypeExpr>,
        body: Block,
        pos: Pos,
    },
    /// `add<int>` written before a call: the type arguments of a generic function. only valid as the callee
    /// of a call (`add<int>(3)`), where the checker makes them the bindings of the call
    TypeApp {
        callee: Box<Expr>,
        type_args: Vec<TypeExpr>,
        pos: Pos,
    },
    /// `{a, b}`: a curly. it is expanded before the checker (see `curly.rs`) into one copy of the
    /// statement per element, so it never exists as a value at runtime
    Curly(Vec<Expr>, Pos),
}

#[derive(Debug, Clone, PartialEq)]
pub enum BinaryOp {
    /// `x in list` / `k in map`: membership. the checker turns it into a builtin call
    In,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    /// `a & b`, `a | b`, `a ^ b`: bitwise on int or a sized int (both sides the same type)
    BitAnd,
    BitOr,
    BitXor,
    /// `a << n`, `a >> n`: shifts. the count is any integer; the result has the left side's type
    Shl,
    Shr,
    Eq,
    NotEq,
    Lt,
    Gt,
    LtEq,
    GtEq,
    And,
    Or,
    /// `a ?? b`: `a` unless it's `none`, else `b` (the checker makes it its own node)
    Coalesce,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UnaryOp {
    Neg,
    Not,
    /// `~a`: bitwise not, in the width of the type (`~0u8` is 255)
    BitNot,
}

// statements. control flow and declarations, no value produced

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub pos: Pos,
}

/// the value of an enum variant (`enum Status { Ok = 200 }`): a literal of one
/// of the four plain types. every variant of one enum has the same kind.
#[derive(Debug, Clone, PartialEq)]
pub enum EnumValue {
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
}

impl EnumValue {
    /// the name of the value's type, as written in the language
    pub fn type_name(&self) -> &'static str {
        match self {
            EnumValue::Int(_) => "int",
            EnumValue::Float(_) => "float",
            EnumValue::Str(_) => "string",
            EnumValue::Bool(_) => "bool",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    /// `let x = 10` or `let x: int = 10`. type_ann is None when inferred
    Let {
        name: String,
        type_ann: Option<TypeExpr>,
        value: Expr,
        exported: bool, // true if preceded by `public`
        pos: Pos,
    },

    /// `const name: string = "spaghetti"`. the immovable one.
    Const {
        name: String,
        type_ann: Option<TypeExpr>,
        value: Expr,
        exported: bool, // true if preceded by `public`
        pos: Pos,
    },

    /// `when (subject) { 1, 2 { } 3 { } else { } }`: a match on an int, a string
    /// or an enum. lowered by the checker to an if/elif chain on a hidden local.
    Match {
        subject: Expr,
        arms: Vec<MatchArm>,
        else_branch: Option<Block>,
        pos: Pos,
    },

    /// `if` as a plain STATEMENT. else is optional here, unlike IfExpr
    IfStmt {
        cond: Expr,
        then_branch: Block,
        else_branch: Option<Block>,
        pos: Pos,
    },

    While {
        cond: Expr,
        body: Block,
        pos: Pos,
    },

    /// `do { body } while (cond)`: the body runs before the first check
    DoWhile {
        body: Block,
        cond: Expr,
        pos: Pos,
    },

    ForIn {
        var_name: String,
        /// `for i, v in arr`: `i` gets the position, `var_name` (`v`) the element
        index_var: Option<String>,
        iterable: Expr,
        body: Block,
        pos: Pos,
    },

    /// `for i in 1..4 { }` / `for i in 0..10 step 2 { }`. counts without
    /// building an array. end is EXCLUSIVE (like Python's `range`). a
    /// negative step counts down. `step` is a contextual word, not a
    /// keyword. it's only read right after the end expression.
    ForRange {
        var_name: String,
        start: Expr,
        end: Expr,
        step: Option<Expr>,
        body: Block,
        pos: Pos,
    },

    Return {
        value: Option<Expr>,
        pos: Pos,
    },

    /// `break`: exits the nearest enclosing while/for-in loop.
    /// rejected by the typechecker outside of a loop.
    Break { pos: Pos },
    /// `attach {}`: nothing to attach. the curly expansion drops it before the checker
    Empty { pos: Pos },

    /// `continue`: skips to the next iteration of the nearest
    /// enclosing loop. rejected outside a loop, same as `break`.
    Continue { pos: Pos },

    /// `throw "message"`: raises an exception carrying a string. the nearest
    /// enclosing `try`/`catch` (this function or any caller) catches it.
    Throw { value: Expr, pos: Pos },

    Try {
        try_block: Block,
        catch_var: String,
        catch_type: Option<TypeExpr>, // `catch (e: Error)`
        catch_block: Block,
        pos: Pos,
    },

    FunctionDecl {
        name: String,
        /// `fn add<T: int or float>(...)`: empty for an ordinary function. a generic one is
        /// checked once per instance (see the typechecker)
        type_params: Vec<TypeParam>,
        params: Vec<Param>,
        /// `None` when the trailing `-> Type` was omitted. the
        /// typechecker infers it from the body's return statements
        /// instead of demanding it up front. chill.
        return_type: Option<TypeExpr>,
        body: Block,
        exported: bool, // true if preceded by `public`
        pos: Pos,
    },

    StructDecl {
        name: String,
        /// `struct Box<T: Numeric>`: the type parameters (phase 1a: parsed, not checked yet)
        type_params: Vec<TypeParam>,
        fields: Vec<Param>, // reuses Param: name + type
        exported: bool,
        /// true for `namespace name { }`: no instances, its members are `name.member`
        namespace: bool,
        /// true when the body has `guard` blocks. the parser already turned them
        /// into `Name.__guard` / `Name.__check`; the checker rewrites every write
        /// to such a struct so the guards run after it (and roll it back on throw).
        guarded: bool,
        /// the fields a guard can change (its bodies name them, or pass `me` on). `None` = every field
        snapshot: Option<Vec<String>>,
        pos: Pos,
    },

    /// `enum Color { Red, Green, Blue }`: a closed set of named options.
    /// a distinct type (not an `int`). only `==` / `!=` apply to it. each
    /// variant carries its own position, so a duplicate can be reported
    /// where it was written. shame.
    EnumDecl {
        name: String,
        /// `enum Opt<T> { Some(T), Nothing }`: empty for an ordinary enum
        type_params: Vec<TypeParam>,
        variants: Vec<String>,
        /// one resolved value per variant, same order as `variants`. the parser
        /// fills in the automatic numbering (0, 1, 2...), so everything after it
        /// sees a value for every variant. all of them share one type.
        values: Vec<EnumValue>,
        /// the fields of each variant (`Circle(float)`), same order as `variants`. empty for a
        /// variant without fields (`Dot`, and every variant of an enum with no fields at all)
        fields: Vec<Vec<TypeExpr>>,
        exported: bool,
        pos: Pos,
    },

    Use {
        names: Vec<String>,
        from: String,
        /// `... as file`: the names come in under `file.` (`file.x`), not into this
        /// file's scope. `None` brings them in as they are
        alias: Option<String>,
        pos: Pos,
    },

    /// `attach "./file.spg"`: brings in EVERY exported name of that file,
    /// without listing them. consumed by spg-modules, like `Import`.
    Attach {
        from: String,
        pos: Pos,
        /// `attach #name`: `from` is a standard module name
        /// (looked up in the standard library folder), not a path
        std: bool,
        /// `attach "./file.spg" as file`: every export under `file.` (`file.x`).
        /// always `None` for `attach #name`
        alias: Option<String>,
    },

    /// `public (a, b) from "./y.spg"`: makes names that live in
    /// another module importable FROM THIS ONE, without declaring
    /// anything here. deliberately not the same as `Import`: an import
    /// only brings a name into this file's own scope, never makes it
    /// importable onward. consumed by spg-modules (like `Import`), so it
    /// never reaches the typechecker or compiler. go away, typechecker.
    ReExport {
        names: Vec<String>,
        from: String,
        /// `public (a) from "./y.spg" as m`: the names are exported as `m.a`, so a file that attaches
        /// this one uses them as `m.a`. not in this file's own scope, like any re-export
        alias: Option<String>,
        pos: Pos,
    },


    /// `x = value`: reassigns an already-declared `let`. distinct from
    /// `Let`/`Const`: nothing new is declared, just an existing slot
    /// updated. checking that the target isn't `const` is the
    /// typechecker's job. the parser doesn't track mutability.
    Assign {
        name: String,
        value: Expr,
        pos: Pos,
    },

    /// `arr[index] = value`: mutates an existing array element in
    /// place. kept distinct from `Assign` (whole-variable rebind)
    /// rather than generalizing `Assign`'s target, since the two compile
    /// to totally different opcodes (SetLocal vs IndexSet), and only
    /// array element assignment needs an index expression at all.
    IndexAssign {
        array: Expr,
        index: Expr,
        value: Expr,
        pos: Pos,
    },

    /// `arr[index] OP= rhs` (+=, -=, *=, /=). kept as its own node
    /// instead of desugaring to `arr[index] = arr[index] OP rhs` in the
    /// parser. that desugaring would duplicate the `array`/`index`
    /// subexpressions, so anything with a side effect in the index
    /// (e.g. `arr[next()] += 1`) would run twice. this node carries
    /// `array`/`index` exactly once. spg-compiler evaluates each one
    /// a single time and reuses them for the read and the write. efficient.
    IndexCompoundAssign {
        array: Expr,
        index: Expr,
        op: BinaryOp,
        value: Expr,
        pos: Pos,
    },

    /// `obj.field = value`: mutates an existing struct field in place.
    /// same shape and reasoning as `IndexAssign`, field name instead
    /// of an index expression (so nothing to duplicate or evaluate-once
    /// worry about. a field name isn't an expression.
    FieldAssign {
        object: Expr,
        field: String,
        value: Expr,
        pos: Pos,
    },

    /// `obj.field OP= rhs`: same relationship to FieldAssign that
    /// IndexCompoundAssign has to IndexAssign, minus the "evaluate once"
    /// concern (a field name has nothing to re-evaluate). kept as its
    /// own node anyway, so spg-compiler's dispatch mirrors the index case
    /// exactly, and object still gets compiled only once.
    FieldCompoundAssign {
        object: Expr,
        field: String,
        op: BinaryOp,
        value: Expr,
        pos: Pos,
    },

    /// an expression used as a statement (a bare function call, or an
    /// if-expression whose value gets thrown away)
    ExprStmt(Expr),
}

/// `T: int or float` in `fn add<T: int or float>(...)`. the bound is a union of the
/// types the parameter accepts; `None` means any type
#[derive(Debug, Clone, PartialEq)]
pub struct TypeParam {
    pub name: String,
    pub bound: Option<TypeExpr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub type_ann: TypeExpr, // always required in a signature/field
    /// `n: int = 10`: a literal used when the caller leaves this arg out.
    /// only literals (`10`, `-1.5`, `"x"`, `true`), so the value needs no scope
    /// of its own. only named functions and methods may have one.
    pub default: Option<Expr>,
    /// `public` in front of a struct field: visible from other files. always false for parameters
    pub public: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub stmts: Vec<Stmt>,
    /// native libraries enabled by `attach #...` (e.g. "powershell")
    pub natives: Vec<String>,
    /// canonical path of the file that was run (`@script.isEntry()` compares with it). none when unknown
    pub entry: Option<String>,
}

impl Expr {
    /// where the expression starts, when the variant carries a position
    pub fn pos(&self) -> Option<&Pos> {
        match self {
            Expr::Curly(_, p)
            | Expr::IntLit(_, p)
            | Expr::UIntLit(_, p)
            | Expr::FloatLit(_, p)
            | Expr::StringLit(_, p)
            | Expr::BoolLit(_, p)
            | Expr::NoneLit(p)
            | Expr::ArrayLit(_, p)
            | Expr::Tuple(_, p)
            | Expr::MapLit(_, p)
            | Expr::Ident(_, p) => Some(p),
            Expr::Binary { pos, .. }
            | Expr::Unary { pos, .. }
            | Expr::IncDec { pos, .. }
            | Expr::Call { pos, .. }
            | Expr::NamedArg { pos, .. }
            | Expr::Index { pos, .. }
            | Expr::StructLit { pos, .. }
            | Expr::Field { pos, .. }
            | Expr::Element { pos, .. }
            | Expr::Slice { pos, .. }
            | Expr::TypeProp { pos, .. }
            | Expr::IfExpr { pos, .. }
            | Expr::Lambda { pos, .. }
            | Expr::TypeApp { pos, .. } => Some(pos),
        }
    }
}

/// one `values { body }` arm of a `when` match: `"up", "w" { ... }`
#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub values: Vec<Expr>,
    pub body: Block,
    pub pos: Pos,
}

impl Stmt {
    /// where the statement starts (an expression statement takes its expression's position)
    pub fn pos(&self) -> Option<&Pos> {
        match self {
            Stmt::Empty { pos }
            | Stmt::Let { pos, .. }
            | Stmt::Const { pos, .. }
            | Stmt::IfStmt { pos, .. }
            | Stmt::Match { pos, .. }
            | Stmt::While { pos, .. }
            | Stmt::DoWhile { pos, .. }
            | Stmt::ForIn { pos, .. }
            | Stmt::ForRange { pos, .. }
            | Stmt::Return { pos, .. }
            | Stmt::Break { pos }
            | Stmt::Continue { pos }
            | Stmt::Throw { pos, .. }
            | Stmt::Try { pos, .. }
            | Stmt::FunctionDecl { pos, .. }
            | Stmt::StructDecl { pos, .. }
            | Stmt::EnumDecl { pos, .. }
            | Stmt::Use { pos, .. }
            | Stmt::Attach { pos, .. }
            | Stmt::ReExport { pos, .. }
            | Stmt::Assign { pos, .. }
            | Stmt::IndexAssign { pos, .. }
            | Stmt::IndexCompoundAssign { pos, .. }
            | Stmt::FieldAssign { pos, .. }
            | Stmt::FieldCompoundAssign { pos, .. } => Some(pos),
            Stmt::ExprStmt(e) => e.pos(),
        }
    }
}

/// one `guard` block of a struct body. `target` lists the fields of
/// `guard (me.a as x, me.b)`, each with its optional alias; it is empty for the global `guard { }`.
#[derive(Debug, Clone, PartialEq)]
pub struct GuardSpec {
    /// the fields named in `guard (me.a as x, me.b as y)`, with their aliases. empty for `guard { }`
    pub target: Vec<(String, Option<String>)>,
    pub body: Block,
    pub pos: Pos,
}

/// one element of a variadic tuple type: its type (a union `(int | string)` is one type) and how many items it takes
#[derive(Debug, Clone, PartialEq)]
pub struct VarElem {
    pub ty: TypeExpr,
    pub repeat: VarRepeat,
}

/// `T`: exactly one item; `T..`: zero or more; `T+`: one or more
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VarRepeat {
    Once,
    ZeroOrMore,
    OneOrMore,
}
