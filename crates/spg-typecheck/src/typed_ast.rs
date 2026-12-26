//! Resolved types and the typed AST the typechecker spits out.
//!
//! `Ty` is the checker's internal, comparable type. not the same as
//! `TypeExpr` (spg_parser::ast), which is only the syntax the
//! user typed. every expression in `TypedProgram` carries a `Ty`
//! the checker resolved, so `spg-compiler` never has to guess types again.

use spg_parser::ast::{BinaryOp, Param, UnaryOp};

use crate::builtins::BuiltinId;

#[derive(Debug, Clone)]
pub enum Ty {
    Int,
    /// `f32`: a float rounded to single precision (see ast TypeExpr::F32)
    F32,
    /// `i8`: a sized int, -128..=127. a separate type from `int`: no implicit mix, no implicit widening
    I8,
    /// `i16`: -32768..=32767
    I16,
    /// `i32`: -2147483648..=2147483647
    I32,
    /// `u8`: 0..=255
    U8,
    /// `u16`: 0..=65535
    U16,
    /// `u32`: 0..=4294967295
    U32,
    /// `u64`: this phase 0..=i64::MAX
    U64,
    Float,
    Bool,
    String,
    Void,
    Array(Box<Ty>),
    /// `map<K, V>`. `Map(Void, Void)` is the type of `[:]` (see `is_empty_map`). empty on purpose.
    Map(Box<Ty>, Box<Ty>),
    Named(String), // struct
    /// accepts any type as a parameter. reserved for
    /// builtins (e.g. print). users can't declare it, so it
    /// doesn't turn into sneaky dynamic typing everywhere. nope.
    Any,
    /// accepts `array<T>` for any element type T, as a builtin
    /// parameter. lets array builtins (len, push, reverse, ...) work on
    /// any element type without becoming user-facing
    /// generics. users can't declare it. same vibe as `Any`.
    AnyArray,
    /// accepts `map<K, V>` for any K and V, as a builtin parameter
    /// (`@map.*`). users can't declare it. same spirit as `AnyArray`.
    AnyMap,
    /// `function(P1, P2) -> R`: the type of a function value (a named function,
    /// a lambda, or a variable holding one of those)
    /// `sig`: the parameter names and defaults, when the function has them (a named function, a lambda,
    /// or a function type that writes them). it is not part of the type: two functions with the same
    /// parameter and return types are the same type, whatever their names and defaults
    Function { params: Vec<Ty>, ret: Box<Ty>, sig: Option<Vec<Param>> },
    /// `T?`: a value of type T, or `none`. the question mark is doing a lot of work.
    Optional(Box<Ty>),
    /// the type of the literal `none` on its own. fits every optional type. easygoing.
    NoneLit,
    /// `task<T>`: the handle a `-> task<T>` call gives back. `.wait()` gets the T out.
    Task(Box<Ty>),
    /// `A or B or ...`: any of these types. at least two, flat, no repeats. the order does not matter
    Union(Vec<Ty>),
    /// `(int, string)`: a tuple. fixed length; each position has its own type. read and
    /// written by position (`t.0`), never by `[]`
    Tuple(Vec<Ty>),
    /// `tuple<int.., string..>`: a variadic tuple type, each element with how many items it takes
    TupleVar(Vec<(Ty, crate::variadic::Repeat)>),
}

impl Ty {
    /// can a value of type `found` go where `self` is expected?
    /// the same type, or (for `T?`) a `T`, a `T?`, or `none`. never the other
    /// way round: a `T?` does NOT fit a `T`. obviously.
    pub fn accepts(&self, found: &Ty) -> bool {
        // `Any` is the type of a value whose own error was already reported: it fits everywhere
        if self == found || matches!(found, Ty::Any) {
            return true;
        }
        match self {
            Ty::Optional(inner) => {
                matches!(found, Ty::NoneLit)
                    || inner.accepts(found)
                    || matches!(found, Ty::Optional(other) if inner.accepts(other))
            }
            // a union takes a value of any member; a union value fits when each of its members does
            Ty::Union(members) => match found {
                Ty::Union(found_members) => found_members.iter().all(|f| members.iter().any(|m| m.accepts(f))),
                other => members.iter().any(|m| m.accepts(other)),
            },
            // a fixed tuple fits a variadic one when its item types are a sequence the pattern accepts
            Ty::TupleVar(elems) => match found {
                Ty::Tuple(items) => crate::variadic::accepts(&crate::variadic::elements_of(elems), items),
                _ => false,
            },
            _ => false,
        }
    }

    /// the type of `[:]`: a map with no known key/value types. it is
    /// `Map(Void, Void)` (users can't write `map<void, void>`, nice try).
    pub fn is_empty_array(&self) -> bool {
        matches!(self, Ty::Array(inner) if matches!(**inner, Ty::Void))
    }

    pub fn is_empty_map(&self) -> bool {
        matches!(self, Ty::Map(k, v) if matches!(**k, Ty::Void) && matches!(**v, Ty::Void))
    }
}

/// structural equality, with TWO deliberate exceptions: the type of `[]`
/// (`array<void>`, see `is_empty_array`) equals every `array<T>`, and the
/// type of `[:]` (`is_empty_map`) equals every `map<K, V>`. that's how an empty map
/// literal gets accepted wherever a map is expected (annotation,
/// argument, return, assignment, struct field) without dragging an
/// "expected type" through the whole checker. `let m = [:]` with no
/// annotation is rejected (`EmptyMapNeedsType`). `let a = []`
/// with no annotation stays `array<void>`, like it always did.
impl Ty {
    /// the inclusive range of a sized int type, as i64 bounds. `None` for everything else.
    /// `u64` stops at i64::MAX on purpose: the int runtime is i64, so a bigger value could
    /// not be stored or printed right yet. one table, used by the literal check and its message.
    pub fn sized_bounds(&self) -> Option<(i64, i64)> {
        match self {
            Ty::I8 => Some((i8::MIN as i64, i8::MAX as i64)),
            Ty::I16 => Some((i16::MIN as i64, i16::MAX as i64)),
            Ty::I32 => Some((i32::MIN as i64, i32::MAX as i64)),
            Ty::U8 => Some((0, u8::MAX as i64)),
            Ty::U16 => Some((0, u16::MAX as i64)),
            Ty::U32 => Some((0, u32::MAX as i64)),
            Ty::U64 => Some((0, i64::MAX)),
            _ => None,
        }
    }
}

impl PartialEq for Ty {
    fn eq(&self, other: &Ty) -> bool {
        match (self, other) {
            (Ty::Int, Ty::Int)
            | (Ty::I8, Ty::I8)
            | (Ty::I16, Ty::I16)
            | (Ty::I32, Ty::I32)
            | (Ty::U8, Ty::U8)
            | (Ty::U16, Ty::U16)
            | (Ty::U32, Ty::U32)
            | (Ty::U64, Ty::U64)
            | (Ty::Float, Ty::Float)
            | (Ty::F32, Ty::F32)
            | (Ty::Bool, Ty::Bool)
            | (Ty::String, Ty::String)
            | (Ty::Void, Ty::Void)
            | (Ty::Any, Ty::Any)
            | (Ty::AnyArray, Ty::AnyArray)
            | (Ty::AnyMap, Ty::AnyMap) => true,
            (Ty::Array(a), Ty::Array(b)) => self.is_empty_array() || other.is_empty_array() || a == b,
            (Ty::Named(a), Ty::Named(b)) => a == b,
            (Ty::Function { params: p1, ret: r1, .. }, Ty::Function { params: p2, ret: r2, .. }) => p1 == p2 && r1 == r2,
            (Ty::Optional(a), Ty::Optional(b)) => a == b,
            (Ty::Union(a), Ty::Union(b)) => a.len() == b.len() && a.iter().all(|x| b.contains(x)),
            (Ty::Task(a), Ty::Task(b)) => a == b,
            (Ty::NoneLit, Ty::NoneLit) => true,
            (Ty::Tuple(a), Ty::Tuple(b)) => a == b,
            (Ty::TupleVar(a), Ty::TupleVar(b)) => a == b,
            (Ty::Map(k1, v1), Ty::Map(k2, v2)) => {
                self.is_empty_map() || other.is_empty_map() || (k1 == k2 && v1 == v2)
            }
            _ => false,
        }
    }
}

/// a type as the USER writes it (`int`, `array<Point>`, `Point`), not
/// Rust's Debug mess (`Array(Named("Point"))`). struct names go through
/// `display_name`, so a struct imported from another module reads as
/// `Point`, not its mangled internal name. tidy.
impl std::fmt::Display for Ty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Ty::Int => write!(f, "int"),
            Ty::I8 => write!(f, "i8"),
            Ty::I16 => write!(f, "i16"),
            Ty::I32 => write!(f, "i32"),
            Ty::U8 => write!(f, "u8"),
            Ty::U16 => write!(f, "u16"),
            Ty::U32 => write!(f, "u32"),
            Ty::U64 => write!(f, "u64"),
            Ty::Float => write!(f, "float"),
            Ty::F32 => write!(f, "f32"),
            Ty::Bool => write!(f, "bool"),
            Ty::String => write!(f, "string"),
            Ty::Void => write!(f, "void"),
            Ty::Array(inner) => write!(f, "array<{}>", inner),
            Ty::Map(..) if self.is_empty_map() => write!(f, "map<?, ?>"),
            Ty::Map(k, v) => write!(f, "map<{}, {}>", k, v),
            Ty::Named(n) => write!(f, "{}", spg_parser::ast::display_name(n)),
            // builtin-only types. never user-declarable, but a builtin
            // signature mismatch can still mention them. sneaky.
            Ty::Any => write!(f, "any"),
            Ty::AnyArray => write!(f, "array<any>"),
            Ty::AnyMap => write!(f, "map<any, any>"),
            Ty::Optional(inner) if matches!(**inner, Ty::Union(_)) => write!(f, "({})?", inner),
            Ty::Optional(inner) => write!(f, "{}?", inner),
            Ty::Union(members) => {
                let text: Vec<String> = members.iter().map(|m| m.to_string()).collect();
                write!(f, "{}", text.join(" | "))
            }
            Ty::Task(inner) => write!(f, "task<{}>", inner),
            Ty::NoneLit => write!(f, "none"),
            // the type is written the way it is declared: tuple<int, string>, tuple<int>, tuple<>
            Ty::Tuple(items) => {
                let list: Vec<String> = items.iter().map(|t| t.to_string()).collect();
                write!(f, "tuple<{}>", list.join(", "))
            }
            // `tuple<int.., string..>`: a union element is parenthesized, `(int | string)..`
            Ty::TupleVar(elems) => {
                let parts: Vec<String> = elems
                    .iter()
                    .map(|(t, r)| {
                        let base = match t {
                            Ty::Union(_) => format!("({})", t),
                            _ => t.to_string(),
                        };
                        match r {
                            crate::variadic::Repeat::Once => base,
                            crate::variadic::Repeat::ZeroOrMore => format!("{}..", base),
                            crate::variadic::Repeat::OneOrMore => format!("{}+", base),
                        }
                    })
                    .collect();
                write!(f, "tuple<{}>", parts.join(", "))
            }
            Ty::Function { params, ret, .. } => {
                let list: Vec<String> = params.iter().map(|p| p.to_string()).collect();
                write!(f, "fn({}) -> {}", list.join(", "), ret)
            }
        }
    }
}

/// where a typed statement starts in its source file. the line a runtime
/// error (and its stack trace) points at. the blame line.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SrcLoc {
    pub file: Option<String>,
    pub line: usize,
    /// column where the statement starts (1-based; 0 when unknown)
    pub col: usize,
    /// characters the caret's span covers (0 = to the end of the line: statements)
    pub len: usize,
    /// offset of the caret inside that span
    pub focus: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypedBlock {
    pub stmts: Vec<TypedStmt>,
    /// one location per entry of `stmts`, same order. again. don't shuffle.
    pub locs: Vec<SrcLoc>,
    /// type of the block as a whole. only means something when the block is
    /// the then/else branch of an if-expression. void otherwise.
    pub ty: Ty,
}

/// which of the two map loops a `MapFn` is
#[derive(Debug, Clone, PartialEq)]
pub enum MapFnKind {
    Map,
    Filter,
}

/// which of the three array loops an `ArrayFn` is
#[derive(Debug, Clone, PartialEq)]
pub enum ArrayFnKind {
    Map,
    Filter,
    Reduce,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypedExpr {
    IntLit(i64),
    /// `(a, b)`: a tuple value, its items in order
    Tuple { items: Vec<TypedExpr>, ty: Ty },
    /// a value whose static type does not prove it fits the variadic `ty`: checked when the program runs
    /// (see variadic::runtime_pattern for `codes`)
    CheckPattern { value: Box<TypedExpr>, ty: Ty, codes: String },
    /// `t.-k` on a variadic tuple: the item `k` positions from its end. the run time checks it has that many items
    TupleFromEnd { value: Box<TypedExpr>, k: usize, ty: Ty },
    /// `let (first, rest..) = t`: the tuple of the positions of `value` from `start` on
    Slice { value: Box<TypedExpr>, start: usize, ty: Ty },
    /// an int literal the checker has already range-checked for a sized type (`i8`). runs as an int
    SizedIntLit { value: i64, ty: Ty },
    FloatLit(f64),
    /// a float literal checked for f32: the value is already rounded to single precision
    F32Lit(f64),
    StringLit(String),
    BoolLit(bool),
    ArrayLit { items: Vec<TypedExpr>, ty: Ty },
    /// `["a": 1]` / `[:]`. an empty one has type `Map(Void, Void)`
    MapLit { entries: Vec<(TypedExpr, TypedExpr)>, ty: Ty },

    Ident { name: String, ty: Ty },

    /// the literal `none` (its type is `Ty::NoneLit`). lonely.
    NoneLit { ty: Ty },

    /// `left ?? right`: `left` (an optional) unless it's `none`, else `right`.
    /// `right` only runs when `left` is `none`. lazy, on purpose.
    Coalesce { left: Box<TypedExpr>, right: Box<TypedExpr>, ty: Ty },

    /// `function(x: int) -> int { ... }`. `captures` are the enclosing function's
    /// locals the body uses, by name. values get copied when the
    /// lambda is made (see `Checker::resolve_name`). the body sees them as
    /// regular locals, before the parameters.
    Lambda { params: Vec<Param>, return_type: Ty, body: TypedBlock, captures: Vec<(String, Ty)>, ty: Ty },

    /// a call through a function VALUE (a variable, a parameter, a call result).
    /// named-function calls stay `Call`. no change there.
    CallValue { callee: Box<TypedExpr>, args: Vec<TypedExpr>, ty: Ty, pos: Option<SrcLoc> },

    Binary {
        left: Box<TypedExpr>,
        op: BinaryOp,
        right: Box<TypedExpr>,
        ty: Ty,
        /// where the caret goes when this op fails at run time (division by zero): the whole
        /// expression, the caret on the operator. `None` for ones the checker made up.
        pos: Option<SrcLoc>,
    },

    Unary {
        op: UnaryOp,
        expr: Box<TypedExpr>,
        ty: Ty,
        /// where a run-time failure of this op points (`-x` overflowing an int). `None` if made up.
        pos: Option<SrcLoc>,
    },

    /// `@array.map` / `@array.filter` / `@array.reduce`: a loop over `array` that
    /// calls `func` on each element. built by the compiler (a native builtin can't
    /// call a user function back), and typed here, since there are no generics.
    ArrayFn {
        kind: ArrayFnKind,
        array: Box<TypedExpr>,
        func: Box<TypedExpr>,
        init: Option<Box<TypedExpr>>,
        ty: Ty,
    },

    /// `@map.map(m, f)` / `@map.filter(m, f)`: a loop over the keys, in insertion order,
    /// calling `func(key, value)`. built by the compiler, typed here (no generics)
    MapFn {
        kind: MapFnKind,
        map: Box<TypedExpr>,
        func: Box<TypedExpr>,
        ty: Ty,
    },

    /// `++x`, `x--`, `a[i]++`, `o.f++` as a value. `target` is an Ident, Index
    /// or Field node; `delta` is +1 or -1; `prefix` says which value comes out
    /// (new when true, old when false). `ty` is the target's type (int or float).
    IncDec {
        target: Box<TypedExpr>,
        delta: i64,
        prefix: bool,
        ty: Ty,
    },

    Call {
        callee: Box<TypedExpr>,
        args: Vec<TypedExpr>,
        ty: Ty, // return type of the called function
        /// `Some(id)` when `callee` resolved to a builtin. the checker
        /// already picked the overload, so the compiler just reads
        /// this instead of re-matching name+arity+types itself. lazy compiler.
        builtin: Option<BuiltinId>,
        /// where a run-time failure of this call points (the whole call). `None` if made up.
        pos: Option<SrcLoc>,
    },

    /// `arr[index]`: reading an element. `ty` is the
    /// array's element type, resolved by the checker so the compiler
    /// never has to figure it out again. (it's the same answer, promise.)
    Index {
        array: Box<TypedExpr>,
        index: Box<TypedExpr>,
        ty: Ty,
        /// where an out-of-bounds or missing-key failure points (the whole `arr[i]`). `None` if made up.
        pos: Option<SrcLoc>,
    },

    /// `Name { field: value, ... }`. the checker already validated
    /// every field is there, no unknown field sneaked in, and each
    /// value's type matches its field. `fields` gets
    /// reordered (if needed) to the declaration order, so the
    /// compiler can emit them by position without looking at
    /// `struct_defs`. fewer lookups, happier compiler.
    StructLit {
        name: String,
        fields: Vec<TypedExpr>,
        ty: Ty,
    },

    /// `obj.field`: reading a struct field. `ty` is that field's
    /// declared type. shocking.
    Field {
        object: Box<TypedExpr>,
        field: String,
        ty: Ty,
    },

    IfExpr {
        cond: Box<TypedExpr>,
        then_branch: Box<TypedBlock>,
        else_branch: Box<TypedBlock>,
        ty: Ty, // shared type of both branches
    },

    /// `Color.Green`: variant number `index` of enum `name`. compiles to a
    /// constant `Value::Enum`. `ty` is `Ty::Named(name)`.
    EnumLit { name: String, index: usize, ty: Ty },
    /// `c.value` on an enum: the literal the variant was declared with
    /// (`ty` is that literal's type). `enum_name` finds the value table.
    EnumValue { operand: Box<TypedExpr>, enum_name: String, ty: Ty },
    /// `Shape.Circle(2.0)`: a variant with fields, built from its field values in order
    VariantLit { name: String, index: usize, args: Vec<TypedExpr>, ty: Ty },
    /// `operand` is the variant `index` of its enum (a bool). used by `when` over an enum with fields
    VariantIs { operand: Box<TypedExpr>, index: usize },
    /// field `index` of a value of a variant with fields (a `when` arm reads it into its name)
    VariantField { operand: Box<TypedExpr>, index: usize, ty: Ty },

    /// an enum expression read as a plain `int`, which is what the VM compares. only
    /// the checker builds it (around the operands of `==` / `!=` on enums),
    /// so the existing int compare opcodes handle enums too. emits nothing. free.
    AsInt(Box<TypedExpr>),
}

impl TypedExpr {
    pub fn ty(&self) -> &Ty {
        match self {
            TypedExpr::IntLit(_) => &Ty::Int,
            TypedExpr::SizedIntLit { ty, .. } => ty,
            TypedExpr::FloatLit(_) => &Ty::Float,
            TypedExpr::F32Lit(_) => &Ty::F32,
            TypedExpr::StringLit(_) => &Ty::String,
            TypedExpr::BoolLit(_) => &Ty::Bool,
            TypedExpr::ArrayLit { ty, .. } => ty,
            TypedExpr::Tuple { ty, .. } => ty,
            TypedExpr::CheckPattern { ty, .. } => ty,
            TypedExpr::TupleFromEnd { ty, .. } => ty,
            TypedExpr::Slice { ty, .. } => ty,
            TypedExpr::MapLit { ty, .. } => ty,
            TypedExpr::Ident { ty, .. } => ty,
            TypedExpr::Binary { ty, .. } => ty,
            TypedExpr::Unary { ty, .. } => ty,
            TypedExpr::IncDec { ty, .. } => ty,
            TypedExpr::ArrayFn { ty, .. } => ty,
            TypedExpr::MapFn { ty, .. } => ty,
            TypedExpr::Call { ty, .. } => ty,
            TypedExpr::Lambda { ty, .. } => ty,
            TypedExpr::NoneLit { ty } => ty,
            TypedExpr::Coalesce { ty, .. } => ty,
            TypedExpr::CallValue { ty, .. } => ty,
            TypedExpr::Index { ty, .. } => ty,
            TypedExpr::StructLit { ty, .. } => ty,
            TypedExpr::Field { ty, .. } => ty,
            TypedExpr::IfExpr { ty, .. } => ty,
            TypedExpr::EnumLit { ty, .. } => ty,
            TypedExpr::VariantLit { ty, .. } => ty,
            TypedExpr::VariantIs { .. } => &Ty::Bool,
            TypedExpr::VariantField { ty, .. } => ty,
            TypedExpr::EnumValue { ty, .. } => ty,
            TypedExpr::AsInt(_) => &Ty::Int,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypedStmt {
    Let { name: String, ty: Ty, value: TypedExpr, exported: bool },
    Const { name: String, ty: Ty, value: TypedExpr, exported: bool },

    /// reassignment to an existing `let`. the checker already
    /// confirmed the target exists, isn't const, and the type matches,
    /// so the compiler treats it exactly like a Let's
    /// SetLocal, no extra checks. trust the checker.
    Assign { name: String, value: TypedExpr },

    /// `arr[index] = value`. the checker already confirmed `array`
    /// is an array, `index` is Int, and `value`'s type matches the
    /// array's element type. yes, again.
    IndexAssign { array: TypedExpr, index: TypedExpr, value: TypedExpr },

    /// `t.-k = value` on a variadic tuple whose position k from the end has an exact type (see exact_from_end)
    TupleSetFromEnd { target: TypedExpr, k: usize, value: TypedExpr },

    /// `arr[index] OP= value`. the checker already confirmed
    /// `elem_type OP value_type` typechecks and gives back
    /// `elem_type`. kept separate from IndexAssign (not
    /// desugared into it) so the compiler evaluates `array`/`index`
    /// exactly once. see `Stmt::IndexCompoundAssign`'s doc in
    /// spg-parser for why this matters. (it matters a lot.)
    IndexCompoundAssign { array: TypedExpr, index: TypedExpr, op: BinaryOp, value: TypedExpr },

    /// `obj.field = value`. the checker already confirmed `object`
    /// is a struct with `field`, and `value`'s type matches that
    /// field's declared type. same as always.
    FieldAssign { object: TypedExpr, field: String, value: TypedExpr },

    /// `obj.field OP= value`. same deal with FieldAssign as
    /// IndexCompoundAssign has with IndexAssign
    FieldCompoundAssign { object: TypedExpr, field: String, op: BinaryOp, value: TypedExpr },

    IfStmt {
        cond: TypedExpr,
        then_branch: TypedBlock,
        else_branch: Option<TypedBlock>,
    },

    /// a `{ }` scope of its own. the checker wraps a lowered `when` match in one
    /// so its hidden subject local dies at the end. good riddance.
    Block { body: TypedBlock },

    While { cond: TypedExpr, body: TypedBlock },

    DoWhile { body: TypedBlock, cond: TypedExpr },

    /// `map_source` is set for `for k, v in map`: `iterable` is then the map's keys,
    /// `index_var` is `k`, `var_name` is `v`, and the value is read from the map
    ForIn { var_name: String, index_var: Option<String>, elem_ty: Ty, iterable: TypedExpr, body: TypedBlock, map_source: Option<Box<TypedExpr>> },

    /// `for i in start..end [step s]` (end exclusive, always)
    ForRange {
        var_name: String,
        start: TypedExpr,
        end: TypedExpr,
        step: RangeStep,
        /// true when the body contains `var_name = ...` (resolved to this very
        /// variable). then the compiler gives the body its own COPY of the
        /// counter. when false, the counter IS the variable. faster. sneaky.
        var_assigned: bool,
        body: TypedBlock,
    },

    Return { value: Option<TypedExpr> },

    Break,
    Continue,

    /// `throw value`: always a string (`ThrowNotString` otherwise). no numbers, sorry.
    Throw { value: TypedExpr },
    Try {
        try_block: TypedBlock,
        catch_var: String,
        catch_ty: Ty,
        catch_block: TypedBlock,
    },

    FunctionDecl {
        name: String,
        params: Vec<Param>, // params keep their original (always-explicit) annotation
        return_type: Ty,
        body: TypedBlock,
        exported: bool,
        /// outer locals this function reads or writes (a function declared inside a block).
        /// they arrive as cells before the params, like a lambda's captures
        captures: Vec<String>,
        /// the function that owns the variables of this body: itself, or for a function declared inside
        /// another one (lifted out of it), the one it sits in. a captured variable is told apart by this and its
        /// name (see `TypedProgram::captured`)
        owner: String,
    },

    StructDecl { name: String, fields: Vec<Param>, exported: bool },

    /// `variants` in declaration order. a variant's position is its identity
    /// `field_shapes[variant][field]`: the shape text of each field (see `type_shape`), `p` for a plain one
    EnumDecl { name: String, variants: Vec<String>, values: Vec<spg_parser::ast::EnumValue>, exported: bool, field_shapes: Vec<Vec<String>> },

    Use { names: Vec<String>, from: String },

    ExprStmt(TypedExpr),
}

/// the step of a `for .. in a..b step s`, classified once by the
/// typechecker so the compiler picks the cheapest loop shape
#[derive(Debug, Clone, PartialEq)]
pub enum RangeStep {
    /// no `step`: +1. the default. boring, fast.
    One,
    /// a non-zero integer literal (sign known at compile time)
    Const(i64),
    /// any other int expression (sign and zero checked at runtime)
    Dynamic(Box<TypedExpr>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypedProgram {
    pub stmts: Vec<TypedStmt>,
    /// one location per entry of `stmts`, same order. again. don't shuffle.
    pub locs: Vec<SrcLoc>,
    /// names of the locals that some lambda captures (see `Checker::captured_names`)
    pub captured: std::collections::HashSet<(String, String)>,
}
