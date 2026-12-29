//! turns tokens into an AST. the big translator.
//!
//! classic recursive descent, with operator precedence handled by a
//! chain of functions (parse_or -> parse_and -> parse_equality -> ... ->
//! parse_primary). the staircase.
//!
//! special rule: `if` is parsed as `Expr::IfExpr` when it shows up in
//! expression position (e.g. the right side of a `let`). there, `else`
//! is REQUIRED, and its absence is a parse error, not something left for
//! the typechecker to catch later. no homework for the checker.

use crate::ast::*;
use spg_lexer::{Token, TokenKind};
use std::fmt;

#[derive(Debug)]
pub enum ParseError {
    Unexpected {
        expected: String,
        found: TokenKind,
        line: usize,
        col: usize,
    },
    MissingElseInIfExpr { line: usize, col: usize },
    /// a curly used where it can't expand (in a `let`, with another curly inside it, or with
    /// curlies of different sizes in one statement)
    CurlyError { message: String, line: usize, col: usize },
    UnexpectedEof { expected: String },
    /// a namespace (`@math`, `@time`, ...) in a place that needs a plain
    /// name: variable, function, param, struct, field, type or import
    ReservedName { name: String, line: usize, col: usize },
    /// a namespace used without `.member` (e.g. `let x = math`). no.
    NamespaceWithoutMember { name: String, line: usize, col: usize },
    /// `a..b` anywhere but a `for .. in` header (`let r = 1..4`)
    RangeOutsideFor { line: usize, col: usize },
    /// `f(x: 1, 2)`: a positional argument after a named one
    PositionalAfterNamed { line: usize, col: usize },
    /// a struct with a field AND a method of the same name (`p.x` would be ambiguous)
    FieldMethodClash { struct_name: String, name: String, line: usize, col: usize },
    /// a `guard` rule the parser can see is broken (write to `me`, `return`, unknown field...)
    GuardError { struct_name: String, reason: String, line: usize, col: usize },
    /// `enum E { A, A }`. twice is too much.
    DuplicateVariant { enum_name: String, name: String, line: usize, col: usize },
    /// a variadic tuple type that can be split into its elements in more than one way (see variadic.rs)
    AmbiguousTuple { line: usize, col: usize },
    /// `enum E { }`: an enum needs at least one variant. nothing is not an enum.
    EmptyEnum { name: String, line: usize, col: usize },
    /// `enum E { A = 1, B = "x" }`: the variants of one enum share one value type
    EnumValueType { enum_name: String, name: String, found: &'static str, expected: &'static str, line: usize, col: usize },
    /// a variant with no `= value` where no number can be invented for it
    EnumValueNeeded { enum_name: String, name: String, line: usize, col: usize },
    /// `Circle()` (empty parentheses) or `Circle(float) = 1` (an explicit value on a variant with
    /// fields): `reason` is "empty" or "explicit"
    EnumFields { enum_name: String, name: String, reason: &'static str, line: usize, col: usize },
    /// `fn` inside a block that can't be lifted: a struct method (`Box.g`), `public`, or
    /// a name already declared in the same block. `problem` completes "function 'g' inside a block ..."
    FunctionInBlock { name: String, problem: &'static str, line: usize, col: usize },
    /// `type Value = ...` twice with the same name
    TypeAliasDuplicate { name: String, line: usize, col: usize },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Unexpected { expected, found, line, col } => write!(
                f,
                "expected {}, found {:?} at line {}, column {}",
                expected, found, line, col
            ),
            ParseError::CurlyError { message, line, col } => write!(f, "{} (line {}, column {})", message, line, col),
            ParseError::MissingElseInIfExpr { line, col } => write!(
                f,
                "'if' used as an expression requires a mandatory 'else' (line {}, column {})",
                line, col
            ),
            ParseError::UnexpectedEof { expected } => {
                write!(f, "unexpected end of file, expected {}", expected)
            }
            ParseError::TypeAliasDuplicate { name, line, col } => write!(
                f,
                "type '{}' is already declared in this file (line {}, column {})",
                name, line, col
            ),
            ParseError::FunctionInBlock { name, problem, line, col } => write!(
                f,
                "function '{}' inside a block {} (line {}, column {})",
                name, problem, line, col
            ),
            ParseError::ReservedName { name, line, col } => write!(
                f,
                "'@{}' is a reserved namespace and cannot be used as a name (line {}, column {})",
                name, line, col
            ),
            ParseError::PositionalAfterNamed { line, col } => write!(
                f,
                "a positional argument cannot follow a named one; put it before the named arguments (line {}, column {})",
                line, col
            ),
            ParseError::GuardError { struct_name, reason, line, col } => write!(
                f,
                "guard of struct '{}': {} (line {}, column {})",
                struct_name, reason, line, col
            ),
            ParseError::FieldMethodClash { struct_name, name, line, col } => write!(
                f,
                "struct '{}' has both a field and a method named '{}' (line {}, column {})",
                struct_name, name, line, col
            ),
            ParseError::AmbiguousTuple { line, col } => write!(
                f,
                "{}:{}: this variadic tuple type can be split into its elements in more than one way",
                line, col
            ),
            ParseError::DuplicateVariant { enum_name, name, line, col } => write!(
                f,
                "enum '{}' already has a variant named '{}' (line {}, column {})",
                enum_name, name, line, col
            ),
            ParseError::EnumValueType { enum_name, name, found, expected, line, col } => write!(
                f,
                "enum '{}': variant '{}' has a {} value but the earlier variants are {} (all variants of one enum share one type; a variant without '=' counts as an int) (line {}, column {})",
                enum_name, name, found, expected, line, col
            ),
            ParseError::EnumValueNeeded { enum_name, name, line, col } => write!(
                f,
                "enum '{}': variant '{}' needs a value ('{} = ...'); only int enums are numbered automatically (line {}, column {})",
                enum_name, name, name, line, col
            ),
            ParseError::EmptyEnum { name, line, col } => write!(
                f,
                "enum '{}' needs at least one variant (line {}, column {})",
                name, line, col
            ),
            ParseError::EnumFields { enum_name, name, reason, line, col } => write!(
                f,
                "enum '{}': variant '{}' {} (line {}, column {})",
                enum_name,
                name,
                if *reason == "empty" { "has empty parentheses; list its field types or drop them" } else { "has fields, so it cannot have an explicit value" },
                line,
                col
            ),
            ParseError::RangeOutsideFor { line, col } => write!(
                f,
                "'..' only works in a for loop header ('for i in 1..4 {{ }}'); to get the numbers as an array use '@array.range(1, 4)' (line {}, column {})",
                line, col
            ),
            ParseError::NamespaceWithoutMember { name, line, col } => write!(
                f,
                "'@{}' is a namespace; use '@{}.<name>(...)' (line {}, column {})",
                name, name, line, col
            ),
        }
    }
}

impl std::error::Error for ParseError {}

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    /// (line, col) of every `or` or `||` the parser reads as a logical operator (see `logical_or_spots`)
    or_spots: Vec<(usize, usize)>,
    /// (line, col) of every `or` or `||` the parser reads as a union in a type (see `union_or_spots`)
    union_or_spots: Vec<(usize, usize)>,
    /// the names of the functions called with type arguments (`add` in `add<int>(3)`), for the formatter
    type_app_callees: Vec<String>,
    /// names that may be generic functions: declared as `fn name<` in this file, or listed in a `use (...)`
    generic_candidates: std::collections::HashSet<String>,
    /// true while parsing an `if`/`while` condition or a `for .. in`
    /// iterable. in those positions, `Ident {` is the following
    /// block's brace, not the start of a struct literal. mirrors the
    /// same ambiguity (and same fix) Rust has with struct
    /// literals in condition position. only `parse_primary`'s struct
    /// literal branch reads this. every other expression parses
    /// identically regardless. fair.
    no_struct_literal: bool,
    /// the methods of the `struct` just parsed, already lowered to plain
    /// `FunctionDecl`s (`P.f`, with `me: P` as the first param). a
    /// statement list (`parse_program`, `parse_block`) drains this right
    /// after the struct itself, so they land next to it in source order.
    pending: Vec<Stmt>,
    /// `type Name = T` declared so far in this file. the name is replaced by `T` where a type is read
    /// (parse time), so a checker and a compiler never see an alias. only names declared ABOVE the use
    type_aliases: std::collections::HashMap<String, TypeExpr>,
    /// aliases brought in by `attach` / `use` from other files (`public type` there), keyed by the
    /// name as the importer writes it (`Value`, or `g.Value` after `as g`). looked up after `type_aliases`
    imported_aliases: std::collections::HashMap<String, TypeExpr>,
    /// the `public type` aliases of this file, in source order, for the modules that import it
    public_aliases: Vec<(String, TypeExpr)>,
}

/// whether a type argument can never be an operand of a comparison. a builtin type, a nested generic or an
/// optional cannot be a variable, so `<...>` holding one is a type list. a union of plain names is not:
/// `b or g` is also a logical `or` between two variables, so it stays a comparison unless the callee is a
/// known generic function
fn cannot_be_operand(t: &TypeExpr) -> bool {
    match t {
        TypeExpr::Named(_) => false,
        TypeExpr::Union(members) => members.iter().any(cannot_be_operand),
        _ => true,
    }
}

/// the names that may be generic functions in a token list: `fn name<` declares one, and the names in a
/// `use (a, b) from ...` are candidates too (their declaration is in another file)
fn generic_candidates_of(tokens: &[Token]) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    let ident = |i: usize| match tokens.get(i).map(|t| &t.kind) {
        Some(TokenKind::Ident(n)) => Some(n.clone()),
        _ => None,
    };
    for i in 0..tokens.len() {
        match tokens[i].kind {
            TokenKind::Function => {
                if let (Some(name), Some(TokenKind::Lt)) = (ident(i + 1), tokens.get(i + 2).map(|t| &t.kind)) {
                    names.insert(name);
                }
            }
            TokenKind::Use if matches!(tokens.get(i + 1).map(|t| &t.kind), Some(TokenKind::LParen)) => {
                let mut j = i + 2;
                while let Some(name) = ident(j) {
                    names.insert(name);
                    j += 1;
                    if matches!(tokens.get(j).map(|t| &t.kind), Some(TokenKind::Comma)) {
                        j += 1;
                    } else {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    names
}

/// the names of the functions a program calls with type arguments (`add` for `add<int>(3)`). None when the
/// tokens do not parse
pub fn type_app_callees(tokens: Vec<Token>) -> Option<Vec<String>> {
    let mut parser = Parser::new(tokens);
    parser.run_module().ok()?;
    Some(parser.type_app_callees)
}

/// where the logical `or` operators of a program are: (line, col) of each `or` or `||` that the parser
/// reads as an operator. a union in a type (`int or string`) is not one, so it is not listed. None when
/// the tokens do not parse, so the caller can leave the text alone
pub fn logical_or_spots(tokens: Vec<Token>) -> Option<Vec<(usize, usize)>> {
    let mut parser = Parser::new(tokens);
    parser.run_module().ok()?;
    Some(parser.or_spots)
}

/// where the `or` (and `||`) of unions in types are: (line, col) of each one the parser reads as a union member.
/// the formatter writes them as `|`, the symbol the language prefers. None when the tokens do not parse
pub fn union_or_spots(tokens: Vec<Token>) -> Option<Vec<(usize, usize)>> {
    let mut parser = Parser::new(tokens);
    parser.run_module().ok()?;
    Some(parser.union_or_spots)
}

impl Parser {
    pub fn new(tokens: Vec<Token>) -> Self {
        let generic_candidates = generic_candidates_of(&tokens);
        Parser {
            tokens,
            pos: 0,
            generic_candidates,
            or_spots: Vec::new(),
            union_or_spots: Vec::new(),
            type_app_callees: Vec::new(),
            no_struct_literal: false,
            pending: Vec::new(),
            type_aliases: std::collections::HashMap::new(),
            imported_aliases: std::collections::HashMap::new(),
            public_aliases: Vec::new(),
        }
    }

    /// the aliases this file may use from its imports (see `imported_aliases`)
    pub fn with_imported_aliases(mut self, aliases: std::collections::HashMap<String, TypeExpr>) -> Self {
        self.imported_aliases = aliases;
        self
    }

    pub fn parse_program(self) -> Result<Program, ParseError> {
        self.parse_module().map(|(program, _)| program)
    }

    /// the program, and the `public type` aliases it exports (for the modules that import this file)
    pub fn parse_module(mut self) -> Result<(Program, Vec<(String, TypeExpr)>), ParseError> {
        self.run_module()
    }

    fn run_module(&mut self) -> Result<(Program, Vec<(String, TypeExpr)>), ParseError> {
        let mut stmts = Vec::new();
        loop {
            self.skip_semicolons();
            if self.check(&TokenKind::Eof) {
                break;
            }
            if self.check(&TokenKind::Public) && self.type_alias_at(1) {
                self.advance(); // public
                self.parse_type_alias(true)?;
                continue;
            }
            if self.check(&TokenKind::Public) && self.method_add_at(1) {
                self.advance(); // export
                stmts.push(self.parse_method_add(true)?);
                continue;
            }
            if self.at_method_add() {
                stmts.push(self.parse_method_add(false)?);
                continue;
            }
            if self.type_alias_at(0) {
                self.parse_type_alias(false)?;
                continue;
            }
            stmts.push(self.parse_stmt()?);
            stmts.append(&mut self.pending);
        }
        let stmts = crate::curly::expand_stmts(stmts)?;
        Ok((Program { stmts, natives: Vec::new(), entry: None }, std::mem::take(&mut self.public_aliases)))
    }

    // navigation helpers (lost, but found)

    /// the `>` that closes a type's brackets (`array<int>`, `tuple<int, string>`). with no space before a `=`
    /// (`let t: tuple<int>= ...`) the lexer reads `>=`: then only the `>` is taken, and the `=` stays for the
    /// declaration
    fn expect_type_close(&mut self, what: &str) -> Result<(), ParseError> {
        if self.check(&TokenKind::GtEq) {
            self.tokens[self.pos].kind = TokenKind::Eq;
            return Ok(());
        }
        self.expect(TokenKind::Gt, what).map(|_| ())
    }

    fn peek(&self) -> &Token {
        &self.tokens[self.pos]
    }

    /// whether the token after the current one is `kind` (one token of lookahead)
    fn next_is(&self, kind: &TokenKind) -> bool {
        self.tokens.get(self.pos + 1).is_some_and(|t| std::mem::discriminant(&t.kind) == std::mem::discriminant(kind))
    }

    /// whether the current token and the one after it are `first` and `second`, written with no space
    /// between them on the same line. `<<` and `>>` are two tokens (types use `>` one at a time, as in
    /// `array<array<int>>`), so a shift is recognized here by its adjacent pair
    fn adjacent_pair(&self, first: &TokenKind, second: &TokenKind) -> bool {
        let (Some(a), Some(b)) = (self.tokens.get(self.pos), self.tokens.get(self.pos + 1)) else {
            return false;
        };
        std::mem::discriminant(&a.kind) == std::mem::discriminant(first)
            && std::mem::discriminant(&b.kind) == std::mem::discriminant(second)
            && a.line == b.line
            && b.col == a.col + 1
    }

    /// whether the current token sits on a later line than the one before it.
    /// a line break alone never ends a statement, so this is only used where
    /// the next token could also start a new statement: `(`, `[`, `-`.
    fn starts_new_line(&self) -> bool {
        self.pos > 0 && self.peek().line > self.tokens[self.pos - 1].line
    }

    fn peek_pos(&self) -> Pos {
        let t = self.peek();
        Pos { line: t.line, col: t.col, len: t.len, focus: 0, file: None }
    }

    fn check(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(kind)
    }

    /// the span of a compound expression (binary, call, field access): from the start of the
    /// expression on its left (`left`) to the end of the last token consumed, with the caret on
    /// `focus` (the operator, the `(` of a call, the `.` of a field).
    fn expr_span(&self, left: &Expr, focus_pos: Pos) -> Pos {
        let op = focus_pos;
        let start = left.pos().cloned().unwrap_or_else(|| op.clone());
        let last = &self.tokens[self.pos.saturating_sub(1)];
        let len = if last.line == start.line && last.col + last.len > start.col {
            last.col + last.len - start.col
        } else {
            op.len
        };
        let focus = if op.line == start.line { op.col.saturating_sub(start.col) } else { 0 };
        Pos { line: start.line, col: start.col, len, focus, file: start.file.clone() }
    }

    fn advance(&mut self) -> Token {
        let t = self.tokens[self.pos].clone();
        if !self.check(&TokenKind::Eof) {
            self.pos += 1;
        }
        t
    }

    fn expect(&mut self, kind: TokenKind, what: &str) -> Result<Token, ParseError> {
        if self.check(&kind) {
            Ok(self.advance())
        } else {
            let t = self.peek();
            Err(ParseError::Unexpected {
                expected: what.to_string(),
                found: t.kind.clone(),
                line: t.line,
                col: t.col,
            })
        }
    }

    /// `;` is an optional statement separator (like JavaScript). any run of
    /// them, including none, may sit between statements. semicolons, optional, like life.
    fn skip_semicolons(&mut self) {
        while self.check(&TokenKind::Semicolon) {
            self.advance();
        }
    }

    fn match_kind(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    // statements (the parade)

    fn parse_stmt(&mut self) -> Result<Stmt, ParseError> {
        match &self.peek().kind {
            // `int::methods.add(...)` only at the top of the file: the list of methods
            // must be known to the checker before any code runs
            _ if self.at_method_add() => {
                let pos = self.peek_pos();
                Err(ParseError::Unexpected {
                    expected: "int::methods.add(...) only at the top level of a file (not inside a function or block)".to_string(),
                    found: self.peek().kind.clone(),
                    line: pos.line,
                    col: pos.col,
                })
            }
            TokenKind::Let => self.parse_let(false, false),
            TokenKind::Const => self.parse_let(true, false),
            TokenKind::If => self.parse_if_stmt(),
            TokenKind::When => self.parse_match_stmt(),
            TokenKind::While => self.parse_while(),
            TokenKind::Do => self.parse_do_while(),
            TokenKind::For => self.parse_for_in(),
            TokenKind::Return => self.parse_return(),
            TokenKind::Break => {
                let pos = self.peek_pos();
                self.advance();
                Ok(Stmt::Break { pos })
            }
            TokenKind::Continue => {
                let pos = self.peek_pos();
                self.advance();
                Ok(Stmt::Continue { pos })
            }
            TokenKind::Try => self.parse_try(),
            TokenKind::Throw => {
                let pos = self.peek_pos();
                self.advance(); // throw
                let value = self.parse_expr()?;
                Ok(Stmt::Throw { value, pos })
            }
            // `fn (` at statement start is an anonymous function used as an
            // expression statement (`fn() { ... }()`), not a declaration
            TokenKind::Function if !self.next_is(&TokenKind::LParen) => self.parse_function_decl(false),
            TokenKind::Struct => self.parse_struct_decl(false),
            TokenKind::NamespaceKw => self.parse_namespace(false),
            TokenKind::Enum => self.parse_enum_decl(false),
            TokenKind::Public => self.parse_public(),
            TokenKind::Use => self.parse_use(),
            TokenKind::From => self.parse_from_use(),
            TokenKind::Attach => self.parse_attach(),
            // `x = ...`, `arr[i] = ...`, and their compound forms
            // (`x += ...`, `arr[i] -= ...`) all start as an ordinary
            // expression (Ident, or Ident followed by one or more
            // postfix `[...]`/`(...)`). parse that expression once,
            // then decide from its shape plus the trailing operator
            // which statement this actually is. parsing the target
            // expression exactly once matters here: `arr[f()] += 1`
            // must call `f()` once, not once per desugared
            // occurrence of the index. sneaky side effects, banned.
            _ => {
                let expr = self.parse_expr()?;

                if self.check(&TokenKind::Eq) {
                    let pos = self.peek_pos();
                    self.advance(); // =
                    let value = self.parse_expr()?;
                    return self.assign_stmt_from_target(expr, value, pos);
                }

                // `x++;` / `arr[i]--;` as a statement: the value is thrown away, so
                // it's the prefix form (no extra read). the checker picks 1 or 1.0
                // from the target's type, so the parser can't do it
                if let Expr::IncDec { target, delta, pos, .. } = expr {
                    return Ok(Stmt::ExprStmt(Expr::IncDec { target, delta, prefix: true, pos }));
                }

                if let Some((op, width)) = self.peek_compound_op() {
                    let pos = self.peek_pos();
                    for _ in 0..width {
                        self.advance(); // +=/-=/*=//=/%=/&=/|=/^= (one token), <<= and >>= (two)
                    }
                    let rhs = self.parse_expr()?;
                    return match expr {
                        // plain `x OP= rhs` desugars to `x = x OP rhs`
                        // right here. rereading a local has no side
                        // effect, so duplicating it in the AST is free
                        Expr::Ident(name, ipos) => {
                            let value = Expr::Binary {
                                left: Box::new(Expr::Ident(name.clone(), ipos)),
                                op,
                                right: Box::new(rhs),
                                pos: pos.clone(),
                            };
                            Ok(Stmt::Assign { name, value, pos })
                        }
                        // `arr[index] OP= rhs` keeps `array`/`index` as
                        // single subexpressions via a dedicated node
                        // instead. see IndexCompoundAssign's doc comment
                        // for why desugaring here would be wrong
                        Expr::Index { array, index, .. } => {
                            Ok(Stmt::IndexCompoundAssign { array: *array, index: *index, op, value: rhs, pos })
                        }
                        // `obj.field OP= rhs`: same reasoning as the
                        // index case (object is evaluated once). see
                        // FieldCompoundAssign's doc comment
                        Expr::Field { object, field, .. } => {
                            Ok(Stmt::FieldCompoundAssign { object: *object, field, op, value: rhs, pos })
                        }
                        _other => Err(ParseError::Unexpected {
                            expected: "an assignable target ('name', 'name[index]', or 'name.field')".to_string(),
                            found: TokenKind::Eq,
                            line: pos.line,
                            col: pos.col,
                        }),
                    };
                }

                Ok(Stmt::ExprStmt(expr))
            }
        }
    }

    /// true when the current token is one of the compound-assignment
    /// operators (+=, -=, *=, /=, %=), mapped to the `BinaryOp` it desugars
    /// to.
    /// the operator and the number of tokens it takes (`<<=` and `>>=` are two)
    fn peek_compound_op(&self) -> Option<(BinaryOp, usize)> {
        if self.adjacent_pair(&TokenKind::Lt, &TokenKind::LtEq) {
            return Some((BinaryOp::Shl, 2));
        }
        if self.adjacent_pair(&TokenKind::Gt, &TokenKind::GtEq) {
            return Some((BinaryOp::Shr, 2));
        }
        let op = match &self.peek().kind {
            TokenKind::PlusEq => BinaryOp::Add,
            TokenKind::MinusEq => BinaryOp::Sub,
            TokenKind::StarEq => BinaryOp::Mul,
            TokenKind::SlashEq => BinaryOp::Div,
            TokenKind::PercentEq => BinaryOp::Mod,
            TokenKind::AmpEq => BinaryOp::BitAnd,
            TokenKind::PipeEq => BinaryOp::BitOr,
            TokenKind::CaretEq => BinaryOp::BitXor,
            _ => return None,
        };
        Some((op, 1))
    }

    /// builds the right `Stmt::Assign`/`Stmt::IndexAssign` from an
    /// already-parsed target expression. shared by plain `=` and every
    /// desugared compound-assignment operator, so both paths reject the
    /// same set of non-assignable targets the same way. consistency!
    fn assign_stmt_from_target(&self, target: Expr, value: Expr, pos: Pos) -> Result<Stmt, ParseError> {
        match target {
            Expr::Ident(name, _) => Ok(Stmt::Assign { name, value, pos }),
            Expr::Index { array, index, .. } => Ok(Stmt::IndexAssign { array: *array, index: *index, value, pos }),
            Expr::Field { object, field, .. } => Ok(Stmt::FieldAssign { object: *object, field, value, pos }),
            _other => Err(ParseError::Unexpected {
                expected: "an assignable target ('name', 'name[index]', or 'name.field')".to_string(),
                found: TokenKind::Eq,
                line: pos.line,
                col: pos.col,
            }),
        }
    }

    /// destructuring `let`, lowered right here to plain lets so the checker, the VM and the
    /// JIT never see a new form. the value is read once into a hidden name (`$let_LINE_COL`,
    /// unique per position, so two lets never clash); each binding then reads its own part:
    /// `(a, b)` reads `$let[0]`, `$let[1]`; `{ x, y }` reads `$let.x`, `$let.y`.
    /// the hidden name is never exported; the bindings are, when the `let` is.
    fn parse_destructuring_let(&mut self, exported: bool, pos: Pos) -> Result<Stmt, ParseError> {
        let is_array = self.check(&TokenKind::LParen);
        let close = if is_array { TokenKind::RParen } else { TokenKind::RBrace };
        self.advance(); // ( or {

        let mut names: Vec<(String, bool)> = Vec::new();
        while !self.check(&close) {
            let name = self.parse_binding_name()?;
            // `rest..` (tuples only, last): the values from here on, as a tuple of the same kind of positions
            let rest = is_array && self.match_kind(&TokenKind::DotDot);
            names.push((name, rest));
            if !self.match_kind(&TokenKind::Comma) {
                break;
            }
        }
        if let Some(at) = names.iter().position(|(_, r)| *r) {
            if at + 1 != names.len() {
                let found = self.peek().kind.clone();
                let (line, col) = (self.peek().line, self.peek().col);
                return Err(ParseError::Unexpected {
                    expected: "the rest name `rest..` as the last name".to_string(),
                    found,
                    line,
                    col,
                });
            }
        }
        let found = self.peek().kind.clone();
        let (line, col) = (self.peek().line, self.peek().col);
        if names.is_empty() {
            return Err(ParseError::Unexpected {
                expected: "at least one name to bind".to_string(),
                found,
                line,
                col,
            });
        }
        self.expect(close, if is_array { "')'" } else { "'}'" })?;
        self.expect(TokenKind::Eq, "'='")?;
        let value = self.parse_expr()?;

        let hidden = format!("$let_{}_{}", pos.line, pos.col);
        let arity = names.len();
        // with a rest name, the names before it are the fixed positions: at least that many values are needed
        let open = names.last().is_some_and(|(_, r)| *r);
        let before_rest = if open { arity - 1 } else { arity };
        for (i, (name, rest)) in names.into_iter().enumerate() {
            let object = Box::new(Expr::Ident(hidden.clone(), pos.clone()));
            let part = if rest {
                Expr::Slice { object, start: i, pos: pos.clone() }
            } else if is_array {
                Expr::Element {
                    object,
                    index: i,
                    arity: if open { before_rest } else { arity },
                    open,
                    pos: pos.clone(),
                }
            } else {
                Expr::Field { object, field: name.clone(), pos: pos.clone() }
            };
            self.pending.push(Stmt::Let { name, type_ann: None, value: part, exported, pos: pos.clone() });
        }
        Ok(Stmt::Let { name: hidden, type_ann: None, value, exported: false, pos })
    }

    fn parse_let(&mut self, is_const: bool, exported: bool) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // let/const

        // `let (a, b) = arr;` (array) and `let { x, y } = point;` (struct fields)
        if self.check(&TokenKind::LParen) || self.check(&TokenKind::LBrace) {
            if is_const {
                let found = self.peek().kind.clone();
                return Err(ParseError::Unexpected {
                    expected: "a name after 'const' (destructuring works with 'let' only)".to_string(),
                    found,
                    line: pos.line,
                    col: pos.col,
                });
            }
            return self.parse_destructuring_let(exported, pos);
        }

        let name = self.parse_binding_name()?;

        let type_ann = if self.match_kind(&TokenKind::Colon) {
            Some(self.parse_type_expr()?)
        } else {
            None
        };

        // `let x;` / `let x: T;` (no '=') takes the zero value of its type.
        // const always needs its value: a frozen nothing is useless.
        let value = if !is_const && !self.check(&TokenKind::Eq) {
            self.zero_value(type_ann.as_ref(), &pos)?
        } else {
            self.expect(TokenKind::Eq, "'='")?;
            self.parse_expr()?
        };

        if is_const {
            Ok(Stmt::Const { name, type_ann, value, exported, pos })
        } else {
            Ok(Stmt::Let { name, type_ann, value, exported, pos })
        }
    }

    /// the zero value a `let` without `=` starts with. no annotation means
    /// int 0. struct, enum, union and function types have no zero, so they
    /// refuse: a struct is an empty shell, nothing to default to.
    fn zero_value(&self, type_ann: Option<&TypeExpr>, pos: &Pos) -> Result<Expr, ParseError> {
        let p = pos.clone();
        let zero = match type_ann {
            None | Some(TypeExpr::Int) | Some(TypeExpr::I8) | Some(TypeExpr::I16) | Some(TypeExpr::I32) | Some(TypeExpr::U8) | Some(TypeExpr::U16) | Some(TypeExpr::U32) | Some(TypeExpr::U64) => Some(Expr::IntLit(0, p.clone())),
            Some(TypeExpr::Float) | Some(TypeExpr::F32) => Some(Expr::FloatLit(0.0, p.clone())),
            Some(TypeExpr::Bool) => Some(Expr::BoolLit(false, p.clone())),
            Some(TypeExpr::String) => Some(Expr::StringLit(String::new(), p.clone())),
            Some(TypeExpr::Optional(_)) => Some(Expr::NoneLit(p.clone())),
            Some(TypeExpr::Array(_)) => Some(Expr::ArrayLit(Vec::new(), p.clone())),
            Some(TypeExpr::Map(_, _)) => Some(Expr::MapLit(Vec::new(), p.clone())),
            Some(_) => None,
        };
        zero.ok_or_else(|| ParseError::Unexpected {
            expected: "'=' with a value (only int, float, bool, string, arrays, maps and optionals default to a zero value)".to_string(),
            found: self.peek().kind.clone(),
            line: pos.line,
            col: pos.col,
        })
    }

    /// `if (cond) { } elif (cond2) { } elif (cond3) { } else { }`. `elif`
    /// is the else-if chain keyword (`when` is now the match statement).
    /// structurally there's no new AST node. each `when` just becomes a
    /// nested `IfStmt` living inside the previous branch's `else_branch`
    /// (the same trick "else if" chains use under the hood in most
    /// languages). so spg-typecheck and spg-compiler need zero changes.
    fn parse_if_stmt(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // if

        self.expect(TokenKind::LParen, "'('")?;
        let cond = self.parse_expr_no_struct_literal()?;
        self.expect(TokenKind::RParen, "')'")?;

        let then_branch = self.parse_block()?;
        let else_branch = self.parse_when_or_else_tail()?;

        Ok(Stmt::IfStmt { cond, then_branch, else_branch, pos })
    }

    /// `when (subject) { "a", "b" { } 3 { } else { } }`: a match. each arm lists
    /// one or more values (comma separated) and a body. an optional `else`
    /// block closes it. exhaustiveness and value types get checked later.
    fn parse_match_stmt(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // when
        self.expect(TokenKind::LParen, "'('")?;
        let subject = self.parse_expr_no_struct_literal()?;
        self.expect(TokenKind::RParen, "')'")?;
        self.expect(TokenKind::LBrace, "'{'")?;

        let mut arms = Vec::new();
        let mut else_branch = None;
        while !self.check(&TokenKind::RBrace) {
            if self.match_kind(&TokenKind::Else) {
                else_branch = Some(self.parse_block()?);
                continue;
            }
            let arm_pos = self.peek_pos();
            let mut values = vec![self.parse_expr_no_struct_literal()?];
            while self.match_kind(&TokenKind::Comma) {
                values.push(self.parse_expr_no_struct_literal()?);
            }
            let body = self.parse_block()?;
            arms.push(MatchArm { values, body, pos: arm_pos });
        }
        self.expect(TokenKind::RBrace, "'}'")?;

        Ok(Stmt::Match { subject, arms, else_branch, pos })
    }

    /// parses whatever comes after an `if`'s (or a previous `elif`'s)
    /// body: another `elif (cond) { }`, which recurses, wrapping itself
    /// in a one-statement Block so it fits `else_branch: Option<Block>`
    /// unchanged and keeps the chain going. or a trailing `else { }`,
    /// or neither. the choose-your-own-adventure ending.
    fn parse_when_or_else_tail(&mut self) -> Result<Option<Block>, ParseError> {
        if self.check(&TokenKind::Elif) {
            let when_pos = self.peek_pos();
            self.advance(); // elif
            self.expect(TokenKind::LParen, "'('")?;
            let when_cond = self.parse_expr_no_struct_literal()?;
            self.expect(TokenKind::RParen, "')'")?;
            let when_body = self.parse_block()?;
            let rest = self.parse_when_or_else_tail()?;

            Ok(Some(Block {
                stmts: vec![Stmt::IfStmt { cond: when_cond, then_branch: when_body, else_branch: rest, pos: when_pos }],
                pos: self.peek_pos(),
            }))
        } else if self.match_kind(&TokenKind::Else) {
            Ok(Some(self.parse_block()?))
        } else {
            Ok(None)
        }
    }

    fn parse_do_while(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // do
        let body = self.parse_block()?;
        self.expect(TokenKind::While, "'while'")?;
        self.expect(TokenKind::LParen, "'('")?;
        let cond = self.parse_expr()?;
        self.expect(TokenKind::RParen, "')'")?;
        Ok(Stmt::DoWhile { body, cond, pos })
    }

    fn parse_while(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // while

        self.expect(TokenKind::LParen, "'('")?;
        let cond = self.parse_expr_no_struct_literal()?;
        self.expect(TokenKind::RParen, "')'")?;

        let body = self.parse_block()?;
        Ok(Stmt::While { cond, body, pos })
    }

    fn parse_for_in(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // for
        self.expect(TokenKind::LParen, "'(' after 'for'")?;

        // `for (x in arr)` or `for (i, x in arr)`: with two names, the first is the
        // position (or the key of a map) and the second the element
        let first = self.parse_binding_name()?;
        let (index_var, var_name) = if self.match_kind(&TokenKind::Comma) {
            let second = self.parse_binding_name()?;
            (Some(first), second)
        } else {
            (None, first)
        };
        self.expect(TokenKind::In, "'in'")?;
        let iterable = self.parse_expr_no_struct_literal()?;

        // `a..b` / `a..b step s`: the first expression was the START.
        // `a...b` includes the end: it is read as `a..(b + 1)`
        let range_op = if self.match_kind(&TokenKind::DotDot) {
            Some(false)
        } else if self.match_kind(&TokenKind::DotDotDot) {
            Some(true)
        } else {
            None
        };
        if let Some(inclusive) = range_op {
            if index_var.is_some() {
                return Err(ParseError::Unexpected {
                    expected: "a single loop variable for a range (`for i in a..b`); the `i, v` form is for arrays".to_string(),
                    found: self.peek().kind.clone(),
                    line: pos.line,
                    col: pos.col,
                });
            }
            let end = self.parse_expr_no_struct_literal()?;
            let step = if matches!(&self.peek().kind, TokenKind::Ident(w) if w == "step") {
                self.advance(); // step
                Some(self.parse_expr_no_struct_literal()?)
            } else {
                None
            };
            self.expect(TokenKind::RParen, "')' to close the 'for' header")?;
            let end = if inclusive {
                // the step sets the direction: a positive literal (or none) counts up
                // (end + 1), a negative literal counts down (end - 1)
                let op = match &step {
                    None | Some(Expr::IntLit(..)) => BinaryOp::Add,
                    Some(Expr::Unary { op: UnaryOp::Neg, expr, .. }) if matches!(**expr, Expr::IntLit(..)) => BinaryOp::Sub,
                    Some(_) => {
                        return Err(ParseError::Unexpected {
                            expected: "a literal step after '...' (for example `step -1`); with a variable step, use '..' and write the end yourself".to_string(),
                            found: self.peek().kind.clone(),
                            line: pos.line,
                            col: pos.col,
                        });
                    }
                };
                match (end, op) {
                    // a literal end is folded right here (`0...5` becomes `0..6`), so it still takes the type of a sized start
                    (Expr::IntLit(v, p), BinaryOp::Add) => Expr::IntLit(v + 1, p),
                    (Expr::IntLit(v, p), _) => Expr::IntLit(v - 1, p),
                    (end, op) => Expr::Binary { left: Box::new(end), op, right: Box::new(Expr::IntLit(1, pos.clone())), pos: pos.clone() },
                }
            } else {
                end
            };
            let body = self.parse_block()?;
            return Ok(Stmt::ForRange { var_name, start: iterable, end, step, body, pos });
        }

        self.expect(TokenKind::RParen, "')' to close the 'for' header")?;
        let body = self.parse_block()?;

        Ok(Stmt::ForIn { var_name, index_var, iterable, body, pos })
    }

    fn parse_return(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // return

        // no value: the next token is '}', ';' or the end of the file
        let value = if self.check(&TokenKind::RBrace)
            || self.check(&TokenKind::Semicolon)
            || self.check(&TokenKind::Eof)
            || self.starts_new_line()
        {
            None
        } else {
            Some(self.parse_expr()?)
        };

        Ok(Stmt::Return { value, pos })
    }

    fn parse_try(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // try

        let try_block = self.parse_block()?;
        self.expect(TokenKind::Catch, "'catch'")?;
        self.expect(TokenKind::LParen, "'('")?;
        let catch_var = self.parse_binding_name()?;

        let catch_type = if self.match_kind(&TokenKind::Colon) {
            Some(self.parse_type_expr()?)
        } else {
            None
        };

        self.expect(TokenKind::RParen, "')'")?;
        let catch_block = self.parse_block()?;

        Ok(Stmt::Try { try_block, catch_var, catch_type, catch_block, pos })
    }

    fn parse_public(&mut self) -> Result<Stmt, ParseError> {
        let export_pos = self.peek_pos();
        self.advance(); // export
        match &self.peek().kind {
            TokenKind::Function => self.parse_function_decl(true),
            TokenKind::Struct => self.parse_struct_decl(true),
            TokenKind::NamespaceKw => self.parse_namespace(true),
            TokenKind::Enum => self.parse_enum_decl(true),
            TokenKind::Let => self.parse_let(false, true),
            TokenKind::Const => self.parse_let(true, true),
            // `public (a, b) from "x"`
            TokenKind::LParen => self.parse_re_export(export_pos),
            _ => {
                let t = self.peek();
                Err(ParseError::Unexpected {
                    expected: "'function', 'struct', 'enum', 'let', 'const' or '(' after 'public'".to_string(),
                    found: t.kind.clone(),
                    line: t.line,
                    col: t.col,
                })
            }
        }
    }

    fn parse_use(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // import
        let (names, from) = self.parse_names_from()?;
        let alias = self.parse_file_alias()?;
        Ok(Stmt::Use { names, from, alias, pos })
    }

    /// `as file` after a path, in `use` and `attach`. `None` when there is no `as`.
    /// `as` has no token of its own: it is read as a plain identifier here.
    fn parse_file_alias(&mut self) -> Result<Option<String>, ParseError> {
        if !matches!(&self.peek().kind, TokenKind::Ident(s) if s == "as") {
            return Ok(None);
        }
        self.advance(); // as
        Ok(Some(self.parse_ident_name()?))
    }

    /// `from "./x.spg" use (a, b)`: the path comes first, then the names.
    /// same meaning as `use (a, b) from "./x.spg"`, the two forms are equivalent.
    fn parse_from_use(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // from

        let from = match self.advance().kind {
            TokenKind::Str(s) => s,
            other => {
                return Err(ParseError::Unexpected {
                    expected: "string with the module path".to_string(),
                    found: other,
                    line: pos.line,
                    col: pos.col,
                })
            }
        };

        self.expect(TokenKind::Use, "'use'")?;
        let names = self.parse_names()?;
        let alias = self.parse_file_alias()?;
        Ok(Stmt::Use { names, from, alias, pos })
    }

    /// `attach "./file.spg"` (every export of the file, no name list) or `attach #http`
    /// (a standard library: native, or from the stdlib folder)
    /// `{a, b, c}`: the `{` is already consumed. a curly holds expressions (see `curly.rs` for what
    /// it expands to). an empty curly is allowed: it expands to nothing
    fn parse_curly(&mut self, pos: Pos) -> Result<Expr, ParseError> {
        let mut items = Vec::new();
        while !self.check(&TokenKind::RBrace) {
            items.push(self.parse_expr()?);
            if !self.check(&TokenKind::RBrace) {
                self.expect(TokenKind::Comma, "',' or '}' in a curly")?;
            }
        }
        self.expect(TokenKind::RBrace, "'}'")?;
        Ok(Expr::Curly(items, pos))
    }

    fn parse_attach(&mut self) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // attach
        if self.check(&TokenKind::LBrace) {
            return self.parse_attach_curly(pos);
        }
        self.parse_attach_item(pos)
    }

    /// `attach {#ui, "otherlib.spg"}`: one attach per item, in order. the first one is returned,
    /// the rest go to `pending`, which the statement loop appends right after it
    fn parse_attach_curly(&mut self, pos: Pos) -> Result<Stmt, ParseError> {
        self.advance(); // {
        let mut items = Vec::new();
        while !self.check(&TokenKind::RBrace) {
            let item_pos = self.peek_pos();
            items.push(self.parse_attach_item(item_pos)?);
            if !self.check(&TokenKind::RBrace) {
                self.expect(TokenKind::Comma, "',' or '}' in the attach list")?;
            }
        }
        self.expect(TokenKind::RBrace, "'}'")?;
        if items.is_empty() {
            return Ok(Stmt::Empty { pos });
        }
        let first = items.remove(0);
        self.pending.extend(items);
        Ok(first)
    }

    /// one module of an attach: `#name`, or a path string, with an optional `as` for files
    fn parse_attach_item(&mut self, pos: Pos) -> Result<Stmt, ParseError> {
        let from = match self.advance().kind {
            TokenKind::StdLib(name) => {
                if matches!(&self.peek().kind, TokenKind::Ident(s) if s == "as") {
                    return Err(ParseError::Unexpected {
                        expected: "no `as` after a standard library (`as` names only a file: `attach \"./file.spg\" as file`)".to_string(),
                        found: self.peek().kind.clone(),
                        line: pos.line,
                        col: pos.col,
                    });
                }
                return Ok(Stmt::Attach { from: name, pos, std: true, alias: None });
            }
            TokenKind::Str(s) => s,
            other => {
                return Err(ParseError::Unexpected {
                    expected: "a string with the module path, or `#name` for a standard library (`attach #http`)".to_string(),
                    found: other,
                    line: pos.line,
                    col: pos.col,
                })
            }
        };
        let alias = self.parse_file_alias()?;
        Ok(Stmt::Attach { from, pos, std: false, alias })
    }

    /// `public (a, b) from "./y.spg"`. the `public` keyword is already
    /// consumed, the cursor sits on `{`.
    fn parse_re_export(&mut self, pos: Pos) -> Result<Stmt, ParseError> {
        let (names, from) = self.parse_names_from()?;
        let alias = self.parse_file_alias()?;
        Ok(Stmt::ReExport { names, from, alias, pos })
    }

    /// the names of a `use` or `public` line: always in parentheses, `(a, b)`. `()` is an
    /// empty list. one form only, so a name list reads the same everywhere.
    fn parse_names(&mut self) -> Result<Vec<String>, ParseError> {
        self.expect(TokenKind::LParen, "'(' before the names (write `use (a, b) from \"x\"`)")?;
        let mut names = Vec::new();
        if self.match_kind(&TokenKind::RParen) {
            return Ok(names);
        }
        names.push(self.parse_binding_name()?);
        while self.match_kind(&TokenKind::Comma) {
            names.push(self.parse_binding_name()?);
        }
        self.expect(TokenKind::RParen, "')'")?;
        Ok(names)
    }

    /// the `names from "path"` tail that `use` and `public` have in common
    fn parse_names_from(&mut self) -> Result<(Vec<String>, String), ParseError> {
        let names = self.parse_names()?;
        self.expect(TokenKind::From, "'from'")?;

        let pos = self.peek_pos();
        let from = match self.advance().kind {
            TokenKind::Str(s) => s,
            other => {
                return Err(ParseError::Unexpected {
                    expected: "string with the module path".to_string(),
                    found: other,
                    line: pos.line,
                    col: pos.col,
                })
            }
        };

        Ok((names, from))
    }

    /// `int::methods.add(` / `string::methods.add(` ...: the start of a method
    /// registration. `methods` is only a member of a value type here.
    fn at_method_add(&self) -> bool {
        self.method_add_at(0)
    }

    /// `type Name = T`: `type` is a contextual word, so `type(x)` (the built-in) and `type::methods` still work.
    /// it is a declaration only when a name and `=` follow
    fn type_alias_at(&self, off: usize) -> bool {
        let at = |k: usize| self.tokens.get(self.pos + off + k).map(|t| &t.kind);
        matches!(at(0), Some(TokenKind::Ident(n)) if n == "type")
            && matches!(at(1), Some(TokenKind::Ident(_)))
            && matches!(at(2), Some(TokenKind::Eq))
    }

    /// the alias a type name refers to: this file's own first, then the imported ones
    fn alias_for(&self, name: &str) -> Option<TypeExpr> {
        self.type_aliases.get(name).or_else(|| self.imported_aliases.get(name)).cloned()
    }

    /// `type Value = string | int | float`: records the alias; it declares no value, so it produces no statement.
    /// only at top level, and only plain types (`type X = 5` fails: 5 is not a type)
    fn parse_type_alias(&mut self, exported: bool) -> Result<(), ParseError> {
        let (line, col) = {
            let t = self.peek();
            (t.line, t.col)
        };
        self.advance(); // `type`
        let name = self.parse_ident_name()?;
        self.expect(TokenKind::Eq, "'=' (type Name = T)")?;
        let target = self.parse_type_expr()?;
        if self.type_aliases.contains_key(&name) {
            return Err(ParseError::TypeAliasDuplicate { name, line, col });
        }
        if exported {
            self.public_aliases.push((name.clone(), target.clone()));
        }
        self.type_aliases.insert(name, target);
        Ok(())
    }

    /// the same check, `off` tokens ahead of the current one (`public` sits in front)
    fn method_add_at(&self, off: usize) -> bool {
        let at = |k: usize| self.tokens.get(self.pos + off + k).map(|t| &t.kind);
        value_type_token(at(0)).is_some()
            && matches!(at(1), Some(TokenKind::DoubleColon))
            && matches!(at(2), Some(TokenKind::Ident(n)) if n == "methods")
            && matches!(at(3), Some(TokenKind::Dot))
    }

    /// `int::methods.add(fn dobro() -> int { return me * 2 })`, top level only.
    /// lowered to the plain function `int.dobro(me: int) -> int { .. }`, the same
    /// shape a struct method gets. so the checker, the VM and the modules see
    /// nothing new. `me` is implicit: it is always the first parameter, typed as the value.
    fn parse_method_add(&mut self, exported: bool) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        let (ty, type_ann) = match value_type_token(Some(&self.advance().kind)) {
            Some(found) => found,
            None => unreachable!("parse_method_add runs only after method_add_at matched a value type"),
        };
        self.advance(); // ::
        self.advance(); // methods
        self.advance(); // .
        match self.peek().kind.clone() {
            TokenKind::Ident(n) if n == "add" => { self.advance(); }
            _ => {
                return Err(ParseError::Unexpected {
                    expected: "'add' (int::methods.add(fn ...))".to_string(),
                    found: self.peek().kind.clone(),
                    line: pos.line,
                    col: pos.col,
                });
            }
        }
        self.expect(TokenKind::LParen, "'('")?;
        if !self.check(&TokenKind::Function) {
            return Err(ParseError::Unexpected {
                expected: "a named function: int::methods.add(fn nome(...) { ... }) (no anonymous functions here)".to_string(),
                found: self.peek().kind.clone(),
                line: pos.line,
                col: pos.col,
            });
        }
        let decl = self.parse_function_decl(exported)?;
        self.reject_method_type_params(&decl, pos.line, pos.col)?;
        self.expect(TokenKind::RParen, "')'")?;
        match decl {
            Stmt::FunctionDecl { name, type_params, mut params, return_type, body, exported, pos: fpos } => {
                params.insert(0, Param { name: "me".to_string(), type_ann, default: None, public: false });
                Ok(Stmt::FunctionDecl {
                    name: format!("{}.{}", ty, name),
                    type_params,
                    params,
                    return_type,
                    body,
                    exported,
                    pos: fpos,
                })
            }
            _ => unreachable!("parse_function_decl always returns a FunctionDecl"),
        }
    }

    /// `<T: int or float, U>`: the type parameters of a generic function. the bound
    /// is optional, and a parameter without one accepts any type
    fn parse_type_params(&mut self) -> Result<Vec<TypeParam>, ParseError> {
        self.advance(); // <
        let mut out = Vec::new();
        loop {
            let name = self.parse_binding_name()?;
            let bound = if self.match_kind(&TokenKind::Colon) { Some(self.parse_type_expr()?) } else { None };
            out.push(TypeParam { name, bound });
            if !self.match_kind(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::Gt, "'>'")?;
        Ok(out)
    }

    /// methods can't have type parameters yet: say so, instead of dropping the method silently
    fn reject_method_type_params(&self, decl: &Stmt, _line: usize, _col: usize) -> Result<(), ParseError> {
        if let Stmt::FunctionDecl { type_params, pos, .. } = decl {
            if !type_params.is_empty() {
                return Err(ParseError::Unexpected {
                    expected: "a method without type parameters (generic methods are not supported yet)".to_string(),
                    found: TokenKind::Lt,
                    line: pos.line,
                    col: pos.col,
                });
            }
        }
        Ok(())
    }

    fn parse_function_decl(&mut self, exported: bool) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // function

        // `int::methods.add(fn name(...))` is lowered to `int.name`: a method on a value type. the type
        // keyword is the name here, and the dot after it is required
        let mut name = match self.peek().kind.clone() {
            TokenKind::TypeInt => { self.advance(); "int".to_string() }
            TokenKind::TypeFloat => { self.advance(); "float".to_string() }
            TokenKind::TypeF32 => { self.advance(); "f32".to_string() }
            TokenKind::TypeBool => { self.advance(); "bool".to_string() }
            TokenKind::TypeString => { self.advance(); "string".to_string() }
            _ => self.parse_binding_name()?,
        };
        if crate::ast::is_value_type_name(&name) {
            return Err(ParseError::Unexpected {
                expected: "a method on a value type is declared as int::methods.add(fn nome(...) { ... })".to_string(),
                found: self.peek().kind.clone(),
                line: pos.line,
                col: pos.col,
            });
        }
        // `function Type.name(...)`: an associated function (no `me`). the name keeps the
        // dot, so the typechecker and the VM see it as `Type.name`, like a method
        if self.match_kind(&TokenKind::Dot) {
            let member = self.parse_binding_name()?;
            name = format!("{}.{}", name, member);
        }
        let type_params = if self.check(&TokenKind::Lt) { self.parse_type_params()? } else { Vec::new() };
        self.expect(TokenKind::LParen, "'('")?;

        let mut params = Vec::new();
        if !self.check(&TokenKind::RParen) {
            params.push(self.parse_param(true)?);
            while self.match_kind(&TokenKind::Comma) {
                params.push(self.parse_param(true)?);
            }
        }
        self.expect(TokenKind::RParen, "')'")?;
        // an associated function has no `me`. with one it would be a method declared
        // outside its struct, which is not how methods are written
        if name.contains('.') && params.first().map_or(false, |p| p.name == "me") {
            return Err(ParseError::Unexpected {
                expected: "no `me` parameter here (methods go inside the struct; associated functions have none)".to_string(),
                found: TokenKind::RParen,
                line: pos.line,
                col: pos.col,
            });
        }
        // a param with a default may only be followed by others that have one,
        // otherwise a call couldn't tell which arg was left out
        if let Some(gap) = params.iter().position(|p| p.default.is_some()) {
            if let Some(bad) = params[gap..].iter().find(|p| p.default.is_none()) {
                return Err(ParseError::Unexpected {
                    expected: format!("a default value for parameter '{}' (parameters after one with a default need one too)", bad.name),
                    found: self.peek().kind.clone(),
                    line: self.peek_pos().line,
                    col: self.peek_pos().col,
                });
            }
        }

        // trailing return type is optional: `-> Type` present keeps the
        // old explicit behavior. absent, the typechecker infers it from
        // the body's return statements instead
        let return_type = if self.match_kind(&TokenKind::Arrow) {
            Some(self.parse_type_expr()?)
        } else {
            None
        };

        let body = self.parse_block()?;

        Ok(Stmt::FunctionDecl { name, type_params, params, return_type, body, exported, pos })
    }

    /// `namespace som { let calls; fn add(...) { } }`: a struct with no instances.
    /// the members become `som.calls` and `som.add`, so the rest of the pipeline
    /// reads them the same way it already reads `fn Struct.name` and `Struct.field`.
    /// statics go in first, so the functions that read them come after.
    fn parse_namespace(&mut self, exported: bool) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // namespace

        let name = self.parse_binding_name()?;
        self.expect(TokenKind::LBrace, "'{'")?;

        let mut statics: Vec<Stmt> = Vec::new();
        let mut functions: Vec<Stmt> = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            // `public` is per member: `public namespace` exports the type, and only the members marked
            // `public` leave the file. the others are still visible to the rest of this file
            let member_exported = self.match_kind(&TokenKind::Public);
            match self.peek().kind.clone() {
                TokenKind::Function => {
                    let f = self.parse_function_decl(member_exported)?;
                    let mpos = self.peek_pos();
                    self.reject_method_type_params(&f, mpos.line, mpos.col)?;
                    functions.push(qualify_member(&name, f));
                }
                TokenKind::Let | TokenKind::Const => {
                    let let_pos = self.peek_pos();
                    let is_const = self.check(&TokenKind::Const);
                    let before = self.pending.len();
                    let s = self.parse_let(is_const, member_exported)?;
                    let plain = matches!(s, Stmt::Let { .. } | Stmt::Const { .. });
                    if self.pending.len() != before || !plain {
                        return Err(ParseError::Unexpected {
                            expected: "a single name inside a namespace (no destructuring)".to_string(),
                            found: TokenKind::Let,
                            line: let_pos.line,
                            col: let_pos.col,
                        });
                    }
                    self.match_kind(&TokenKind::Semicolon); // `let calls;` ends with a `;` like any statement
                    statics.push(qualify_member(&name, s));
                }
                _ => {
                    let t = self.peek();
                    return Err(ParseError::Unexpected {
                        expected: "'fn', 'let' or 'const' inside a namespace (optionally after 'public')".to_string(),
                        found: t.kind.clone(),
                        line: t.line,
                        col: t.col,
                    });
                }
            }
        }
        self.expect(TokenKind::RBrace, "'}'")?;

        self.pending.extend(statics);
        self.pending.extend(functions);
        // no fields and no `me`: nothing is ever built from it
        Ok(Stmt::StructDecl { name, type_params: Vec::new(), fields: Vec::new(), exported, namespace: true, guarded: false, snapshot: None, pos })
    }

    fn parse_struct_decl(&mut self, exported: bool) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // struct

        let name = self.parse_binding_name()?;
        let type_params = if self.check(&TokenKind::Lt) { self.parse_type_params()? } else { Vec::new() };
        self.expect(TokenKind::LBrace, "'{'")?;

        // the body mixes fields (`x: int`) and methods (`function f() { }`).
        // two fields need a comma between them (a trailing comma is fine).
        // a method needs no separator on either side. methods are free-spirited.
        let mut fields: Vec<Param> = Vec::new();
        let mut methods: Vec<Stmt> = Vec::new();
        let mut guards: Vec<GuardSpec> = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            // `public` in front of a field or a method makes it visible from other files
            let is_public = self.match_kind(&TokenKind::Public);
            if self.check(&TokenKind::Function) {
                methods.push(self.parse_method(&name, is_public)?);
                self.match_kind(&TokenKind::Comma);
            } else if self.check(&TokenKind::Guard) {
                if is_public {
                    let gpos = self.peek_pos();
                    return Err(ParseError::Unexpected {
                        expected: "a field or a method after 'public' (a guard is never public)".to_string(),
                        found: TokenKind::Guard,
                        line: gpos.line,
                        col: gpos.col,
                    });
                }
                guards.push(self.parse_guard()?);
                self.match_kind(&TokenKind::Comma);
            } else {
                // a field may have a literal default: `age: u8 = 0`
                let mut field = self.parse_param(true)?;
                field.public = is_public;
                fields.push(field);
                if !self.match_kind(&TokenKind::Comma)
                    && !self.check(&TokenKind::RBrace)
                    && !self.check(&TokenKind::Function)
                    && !self.check(&TokenKind::Guard)
                    && !self.check(&TokenKind::Public)
                {
                    break; // the `expect` below reports the missing ',' or '}'
                }
            }
        }
        self.expect(TokenKind::RBrace, "'}'")?;

        for m in &methods {
            if let Stmt::FunctionDecl { name: full, pos: mpos, .. } = m {
                let short = &full[name.len() + 1..];
                if fields.iter().any(|f| f.name == short) {
                    return Err(ParseError::FieldMethodClash {
                        struct_name: name.clone(),
                        name: short.to_string(),
                        line: mpos.line,
                        col: mpos.col,
                    });
                }
            }
        }
        let guarded = !guards.is_empty();
        let mut snapshot = None;
        if guarded {
            crate::guard::check_guards(&name, &fields, &guards)?;
            snapshot = crate::guard::snapshot_fields(&guards);
            let guard_fns = crate::guard::guard_functions(&name, exported, &guards, &pos);
            self.pending.extend(guard_fns.into_iter().map(|f| generic_member(f, &name, &type_params)));
        }
        for method in methods.iter() {
            if let Stmt::FunctionDecl { type_params: own, pos: mpos, .. } = method {
                if let Some(clash) = own.iter().find(|tp| type_params.iter().any(|sp| sp.name == tp.name)) {
                    return Err(ParseError::Unexpected {
                        expected: format!("a method type parameter with its own name (the struct already has '{}')", clash.name),
                        found: TokenKind::Ident(clash.name.clone()),
                        line: mpos.line,
                        col: mpos.col,
                    });
                }
            }
        }
        // a generic struct's methods are checked once per instance: they carry the type params,
        // and every parameter of the struct's own type becomes `Name<T, ...>`
        self.pending.extend(methods.into_iter().map(|m| generic_member(m, &name, &type_params)));
        Ok(Stmt::StructDecl { name, type_params, fields, exported, namespace: false, guarded, snapshot, pos })
    }

    /// `guard (me.field as alias) { ... }` or `guard { ... }`, inside a struct body.
    /// the alias is optional: `me.field` works without it.
    fn parse_guard(&mut self) -> Result<GuardSpec, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // guard

        // `guard (me.a as x, me.b)`: each entry names a field, with an optional alias
        let mut target = Vec::new();
        if self.match_kind(&TokenKind::LParen) {
            loop {
                let (line, col) = (self.peek().line, self.peek().col);
                let me = self.parse_ident_name()?;
                if me != "me" {
                    return Err(ParseError::Unexpected {
                        expected: "'me' (a field guard starts with me.field)".to_string(),
                        found: TokenKind::Ident(me),
                        line,
                        col,
                    });
                }
                self.expect(TokenKind::Dot, "'.'")?;
                let field = self.parse_ident_name()?;
                let alias = if matches!(&self.peek().kind, TokenKind::Ident(s) if s == "as") {
                    self.advance();
                    Some(self.parse_ident_name()?)
                } else {
                    None
                };
                target.push((field, alias));
                if !self.match_kind(&TokenKind::Comma) {
                    break;
                }
            }
            self.expect(TokenKind::RParen, "')'")?;
        }

        let body = self.parse_block()?;
        Ok(GuardSpec { target, body, pos })
    }

    /// `enum Color { Red, Green, Blue }`: variants are plain names separated
    /// by commas (a trailing comma is fine). a variant may carry a literal value
    /// (`Ok = 200`, `Name = "x"`, `On = true`, `Half = 0.5`, negative numbers too).
    /// without any `=` the variants are the ints 0, 1, 2...; after an int value the
    /// next variant without `=` is that value + 1. repeating a VALUE is fine,
    /// repeating a NAME is not. names are sacred.
    fn parse_enum_decl(&mut self, exported: bool) -> Result<Stmt, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // enum

        let name = self.parse_binding_name()?;
        let type_params = if self.check(&TokenKind::Lt) { self.parse_type_params()? } else { Vec::new() };
        self.expect(TokenKind::LBrace, "'{'")?;

        let mut variants: Vec<String> = Vec::new();
        let mut values: Vec<EnumValue> = Vec::new();
        let mut fields: Vec<Vec<TypeExpr>> = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.check(&TokenKind::Eof) {
            let vpos = self.peek_pos();
            let variant = self.parse_ident_name()?;
            if variants.contains(&variant) {
                return Err(ParseError::DuplicateVariant {
                    enum_name: name.clone(),
                    name: variant,
                    line: vpos.line,
                    col: vpos.col,
                });
            }
            // `Circle(float, float)`: the types of the variant's fields
            let mut variant_fields: Vec<TypeExpr> = Vec::new();
            if self.match_kind(&TokenKind::LParen) {
                if self.check(&TokenKind::RParen) {
                    return Err(ParseError::EnumFields { enum_name: name.clone(), name: variant, reason: "empty", line: vpos.line, col: vpos.col });
                }
                loop {
                    variant_fields.push(self.parse_type_expr()?);
                    if !self.match_kind(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect(TokenKind::RParen, "')'")?;
            }
            let value = if self.match_kind(&TokenKind::Eq) {
                if !variant_fields.is_empty() {
                    return Err(ParseError::EnumFields { enum_name: name.clone(), name: variant, reason: "explicit", line: vpos.line, col: vpos.col });
                }
                self.parse_enum_value()?
            } else {
                match values.last() {
                    None => EnumValue::Int(0),
                    Some(EnumValue::Int(prev)) => match prev.checked_add(1) {
                        Some(next) => EnumValue::Int(next),
                        None => {
                            return Err(ParseError::EnumValueNeeded {
                                enum_name: name.clone(),
                                name: variant,
                                line: vpos.line,
                                col: vpos.col,
                            })
                        }
                    },
                    Some(_) => {
                        return Err(ParseError::EnumValueNeeded {
                            enum_name: name.clone(),
                            name: variant,
                            line: vpos.line,
                            col: vpos.col,
                        })
                    }
                }
            };
            if let Some(first) = values.first() {
                if first.type_name() != value.type_name() {
                    return Err(ParseError::EnumValueType {
                        enum_name: name.clone(),
                        name: variant,
                        found: value.type_name(),
                        expected: first.type_name(),
                        line: vpos.line,
                        col: vpos.col,
                    });
                }
            }
            variants.push(variant);
            values.push(value);
            fields.push(variant_fields);
            if !self.match_kind(&TokenKind::Comma) && !self.check(&TokenKind::RBrace) {
                break; // the `expect` below reports the missing ',' or '}'
            }
        }
        self.expect(TokenKind::RBrace, "'}'")?;

        if variants.is_empty() {
            return Err(ParseError::EmptyEnum { name, line: pos.line, col: pos.col });
        }
        Ok(Stmt::EnumDecl { name, type_params, variants, values, fields, exported, pos })
    }

    /// the literal after `=` in an enum variant: int, float (both may start with
    /// `-`), string, `true` or `false`
    fn parse_enum_value(&mut self) -> Result<EnumValue, ParseError> {
        let negative = self.match_kind(&TokenKind::Minus);
        let t = self.advance();
        match (negative, t.kind) {
            (neg, TokenKind::Int(n)) => Ok(EnumValue::Int(if neg { n.wrapping_neg() } else { n })),
            (neg, TokenKind::Float(x)) => Ok(EnumValue::Float(if neg { -x } else { x })),
            (false, TokenKind::Str(s)) => Ok(EnumValue::Str(s)),
            (false, TokenKind::Bool(b)) => Ok(EnumValue::Bool(b)),
            (_, other) => Err(ParseError::Unexpected {
                expected: "a literal value for the variant (int, float, string, true or false)".to_string(),
                found: other,
                line: t.line,
                col: t.col,
            }),
        }
    }

    /// `function f(a: int) -> T { .. }` inside `struct P { .. }`, lowered to the
    /// plain function `P.f(me: P, a: int) -> T { .. }`. the `.` can never appear
    /// in a name the user writes, so these functions can't clash with anything,
    /// and the module renamer mangles `P` and `P.f` to `<tag>::P` / `<tag>::P.f`
    /// (the typechecker relies on exactly that to find a method from its struct).
    fn parse_method(&mut self, struct_name: &str, exported: bool) -> Result<Stmt, ParseError> {
        let decl = self.parse_function_decl(exported)?;
        match decl {
            Stmt::FunctionDecl { name, .. } if name.contains('.') => {
                let pos = self.peek_pos();
                Err(ParseError::Unexpected {
                    expected: "a method name inside the struct (associated functions go outside: fn Type.name())".to_string(),
                    found: TokenKind::Dot,
                    line: pos.line,
                    col: pos.col,
                })
            }
            Stmt::FunctionDecl { name, type_params, mut params, return_type, body, exported, pos } => {
                params.insert(0, Param { name: "me".to_string(), type_ann: TypeExpr::Named(struct_name.to_string()), default: None, public: false });
                Ok(Stmt::FunctionDecl {
                    name: format!("{}.{}", struct_name, name),
                    type_params,
                    params,
                    return_type,
                    body,
                    exported,
                    pos,
                })
            }
            _ => unreachable!("parse_function_decl always returns a FunctionDecl"),
        }
    }

    /// one parameter of a function type: `T`, or `name: T` with an optional `= literal` default.
    /// the flag says whether it is named (or has a default); a plain `T` gets a name nobody can write
    fn parse_fn_type_param(&mut self, index: usize) -> Result<(TypeExpr, FnTypeParam, bool), ParseError> {
        let named = matches!(self.peek().kind, TokenKind::Ident(_))
            && self.tokens.get(self.pos + 1).is_some_and(|t| matches!(t.kind, TokenKind::Colon));
        if !named {
            let ty = self.parse_type_expr()?;
            return Ok((ty, FnTypeParam { name: format!("#{}", index), default: None }, false));
        }
        let name = self.parse_binding_name()?;
        self.expect(TokenKind::Colon, "':' (type required in a named function type parameter)")?;
        let ty = self.parse_type_expr()?;
        let default = if self.match_kind(&TokenKind::Eq) { Some(self.parse_default_literal()?) } else { None };
        Ok((ty, FnTypeParam { name, default }, true))
    }

    /// param or struct field. since namespaces now carry an `@`, both
    /// are plain identifiers (`math`, `time`, ... are ordinary names again).
    fn parse_param(&mut self, allow_default: bool) -> Result<Param, ParseError> {
        let name = self.parse_binding_name()?;
        self.expect(TokenKind::Colon, "':' (type required in parameter/field)")?;
        let type_ann = self.parse_type_expr()?;
        let default = if self.check(&TokenKind::Eq) {
            let eq_pos = self.peek_pos();
            self.advance();
            if !allow_default {
                return Err(ParseError::Unexpected {
                    expected: "no default value here (defaults are only for named function parameters)".to_string(),
                    found: TokenKind::Eq,
                    line: eq_pos.line,
                    col: eq_pos.col,
                });
            }
            Some(self.parse_default_literal()?)
        } else {
            None
        };
        Ok(Param { name, type_ann, default, public: false })
    }

    /// the value of `n: int = <value>`: an int, float, string or bool literal,
    /// optionally with a leading `-` on a number
    fn parse_default_literal(&mut self) -> Result<Expr, ParseError> {
        let negative = self.match_kind(&TokenKind::Minus);
        let pos = self.peek_pos();
        let lit = self.parse_primary()?;
        match (negative, lit) {
            (false, lit @ (Expr::IntLit(..) | Expr::FloatLit(..) | Expr::StringLit(..) | Expr::BoolLit(..))) => Ok(lit),
            (true, Expr::IntLit(n, p)) => Ok(Expr::IntLit(-n, p)),
            (true, Expr::FloatLit(f, p)) => Ok(Expr::FloatLit(-f, p)),
            _ => Err(ParseError::Unexpected {
                expected: "a literal default value (a number, string or bool, like `= 10`)".to_string(),
                found: self.peek().kind.clone(),
                line: pos.line,
                col: pos.col,
            }),
        }
    }

    fn parse_block(&mut self) -> Result<Block, ParseError> {
        let pos = self.peek_pos();
        self.expect(TokenKind::LBrace, "'{'")?;

        let mut stmts = Vec::new();
        loop {
            self.skip_semicolons();
            if self.check(&TokenKind::RBrace) || self.check(&TokenKind::Eof) {
                break;
            }
            stmts.push(self.parse_stmt()?);
            stmts.append(&mut self.pending);
        }

        self.expect(TokenKind::RBrace, "'}'")?;
        self.check_block_functions(&stmts)?;
        Ok(Block { stmts, pos })
    }

    /// a function declared inside a block (`fn` inside `fn`, inside `if`, ...) is lifted to the
    /// top of the program later. three things can't survive that: a struct method (`Box.g`),
    /// `public` (nothing outside the block can see it), and a name declared twice in one block
    fn check_block_functions(&self, stmts: &[Stmt]) -> Result<(), ParseError> {
        let mut seen: Vec<&str> = Vec::new();
        for stmt in stmts {
            let Stmt::FunctionDecl { name, exported, pos, .. } = stmt else { continue };
            let blocked = |problem: &'static str| ParseError::FunctionInBlock {
                name: name.clone(),
                problem,
                line: pos.line,
                col: pos.col,
            };
            if name.contains('.') {
                return Err(blocked("can't belong to a struct"));
            }
            if *exported {
                return Err(blocked("can't be 'public' (only top-level functions can)"));
            }
            if seen.contains(&name.as_str()) {
                return Err(blocked("is declared twice in the same block"));
            }
            seen.push(name);
        }
        Ok(())
    }

    /// the name-introducing places (let/const, function, struct, params,
    /// for/catch variables, imports) all go through here. a `@namespace` in
    /// such a spot is rejected by `parse_ident_name` as a reserved name. no.
    fn parse_binding_name(&mut self) -> Result<String, ParseError> {
        self.parse_ident_name()
    }

    fn parse_ident_name(&mut self) -> Result<String, ParseError> {
        let (line, col) = {
            let t = self.peek();
            (t.line, t.col)
        };
        match self.advance().kind {
            TokenKind::Ident(s) => Ok(s),
            TokenKind::Namespace(name) => Err(ParseError::ReservedName { name, line, col }),
            other => {
                let t = self.peek();
                Err(ParseError::Unexpected {
                    expected: "identifier".to_string(),
                    found: other,
                    line: t.line,
                    col: t.col,
                })
            }
        }
    }

    /// the `member` in `@ns.member`. besides plain identifiers it accepts the
    /// primitive-type keywords, because `@into.int`, `@into.float` and
    /// `@into.string` are spelled exactly like them. the sneaky exception.
    fn parse_member_name(&mut self) -> Result<String, ParseError> {
        let t = self.peek().clone();
        let name = match &t.kind {
            TokenKind::Ident(s) => s.clone(),
            TokenKind::TypeInt => "int".to_string(),
            TokenKind::TypeI8 => "i8".to_string(),
            TokenKind::TypeI16 => "i16".to_string(),
            TokenKind::TypeI32 => "i32".to_string(),
            TokenKind::TypeU8 => "u8".to_string(),
            TokenKind::TypeU16 => "u16".to_string(),
            TokenKind::TypeU32 => "u32".to_string(),
            TokenKind::TypeU64 => "u64".to_string(),
            TokenKind::TypeFloat => "float".to_string(),
            TokenKind::TypeF32 => "f32".to_string(),
            TokenKind::TypeBool => "bool".to_string(),
            TokenKind::TypeString => "string".to_string(),
            TokenKind::TypeVoid => "void".to_string(),
            TokenKind::TypeArray => "array".to_string(),
            TokenKind::From => "from".to_string(),
            other => {
                return Err(ParseError::Unexpected {
                    expected: "a namespace member name".to_string(),
                    found: other.clone(),
                    line: t.line,
                    col: t.col,
                })
            }
        };
        self.advance();
        Ok(name)
    }

    // types

    /// a type, with an optional `?` after it: `int?`, `array<int>?`, `Point?`
    /// a type, or several joined by `|` or `or`: `string | float`, `string or float`. in type position
    /// both spell the union; in an expression `|` is bitwise or and `or` is the logical one
    fn parse_type_expr(&mut self) -> Result<TypeExpr, ParseError> {
        let mut members = vec![self.parse_type_member()?];
        while self.check(&TokenKind::Pipe) || self.check(&TokenKind::OrOr) {
            if self.check(&TokenKind::OrOr) {
                let pos = self.peek_pos();
                self.union_or_spots.push((pos.line, pos.col));
            }
            self.advance();
            members.push(self.parse_type_member()?);
        }
        if members.len() == 1 {
            Ok(members.remove(0))
        } else {
            Ok(TypeExpr::Union(members))
        }
    }

    /// one member of a union: a type, with its own `?` if it has one
    fn parse_type_member(&mut self) -> Result<TypeExpr, ParseError> {
        let base = self.parse_type_base()?;
        if self.check(&TokenKind::Question) {
            let t = self.peek();
            let (line, col) = (t.line, t.col);
            if matches!(base, TypeExpr::Void) {
                return Err(ParseError::Unexpected {
                    expected: "a type that can hold a value (void? makes no sense)".to_string(),
                    found: TokenKind::Question,
                    line,
                    col,
                });
            }
            self.advance();
            return Ok(TypeExpr::Optional(Box::new(base)));
        }
        Ok(base)
    }

    fn parse_type_base(&mut self) -> Result<TypeExpr, ParseError> {
        let (tline, tcol) = {
            let t = self.peek();
            (t.line, t.col)
        };
        match self.advance().kind {
            TokenKind::Namespace(name) => Err(ParseError::ReservedName { name, line: tline, col: tcol }),
            TokenKind::TypeInt => Ok(TypeExpr::Int),
            TokenKind::TypeI8 => Ok(TypeExpr::I8),
            TokenKind::TypeI16 => Ok(TypeExpr::I16),
            TokenKind::TypeI32 => Ok(TypeExpr::I32),
            TokenKind::TypeU8 => Ok(TypeExpr::U8),
            TokenKind::TypeU16 => Ok(TypeExpr::U16),
            TokenKind::TypeU32 => Ok(TypeExpr::U32),
            TokenKind::TypeU64 => Ok(TypeExpr::U64),
            TokenKind::TypeFloat => Ok(TypeExpr::Float),
            TokenKind::TypeF32 => Ok(TypeExpr::F32),
            TokenKind::TypeBool => Ok(TypeExpr::Bool),
            TokenKind::TypeString => Ok(TypeExpr::String),
            TokenKind::TypeVoid => Ok(TypeExpr::Void),
            // `(A or B)`: a group, so `(A or B)?` is an optional union
            // `(int, string)`: a tuple type, when a comma follows the first type
            TokenKind::LParen => {
                let first = self.parse_type_expr()?;
                if self.match_kind(&TokenKind::Comma) {
                    let mut items = vec![first];
                    while !self.check(&TokenKind::RParen) {
                        items.push(self.parse_type_expr()?);
                        if !self.match_kind(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(TokenKind::RParen, "')' (closes the tuple type)")?;
                    return Ok(TypeExpr::Tuple(items));
                }
                self.expect(TokenKind::RParen, "')' (closes the type group)")?;
                Ok(first)
            }
            TokenKind::Function => {
                self.expect(TokenKind::LParen, "'(' (fn(T, ...) -> R)")?;
                let mut params = Vec::new();
                let mut sig = Vec::new();
                let mut named_flags = Vec::new();
                if !self.check(&TokenKind::RParen) {
                    loop {
                        let (ty, entry, is_named) = self.parse_fn_type_param(sig.len())?;
                        named_flags.push(is_named);
                        params.push(ty);
                        sig.push(entry);
                        if !self.match_kind(&TokenKind::Comma) {
                            break;
                        }
                    }
                }
                let named = named_flags.iter().any(|&n| n);
                if named && !named_flags.iter().all(|&n| n) {
                    let close = self.peek_pos();
                    return Err(ParseError::Unexpected {
                        expected: "a name on every parameter of this function type (`fn(name: T, other: U)`), or on none".to_string(),
                        found: TokenKind::RParen,
                        line: close.line,
                        col: close.col,
                    });
                }
                self.expect(TokenKind::RParen, "')' (fn(T, ...) -> R)")?;
                self.expect(TokenKind::Arrow, "'->' (fn(T, ...) -> R)")?;
                let ret = self.parse_type_expr()?;
                Ok(TypeExpr::Function { params, ret: Box::new(ret), sig: named.then_some(sig) })
            }
            TokenKind::TypeArray => {
                self.expect(TokenKind::Lt, "'<' (array<T>)")?;
                let inner = self.parse_type_expr()?;
                self.expect_type_close("'>' (array<T>)")?;
                Ok(TypeExpr::Array(Box::new(inner)))
            }
            TokenKind::Ident(name) if name == "map" && self.check(&TokenKind::Lt) => {
                self.advance(); // '<'
                let key = self.parse_type_expr()?;
                self.expect(TokenKind::Comma, "',' (map<K, V>)")?;
                let value = self.parse_type_expr()?;
                self.expect_type_close("'>' (map<K, V>)")?;
                Ok(TypeExpr::Map(Box::new(key), Box::new(value)))
            }
            // `tuple<int, string>`: a tuple type, the explicit form of `(int, string)`. `tuple<>` is the empty
            // tuple and `tuple<int>` a one-item one (no comma needed: the brackets say where it ends)
            TokenKind::Ident(name) if name == "tuple" && self.check(&TokenKind::Lt) => {
                self.advance(); // '<'
                let mut items: Vec<VarElem> = Vec::new();
                while !self.check(&TokenKind::Gt) && !self.check(&TokenKind::GtEq) {
                    let ty = self.parse_type_expr()?;
                    // `T..` (zero or more) and `T+` (one or more) make the element variadic
                    let repeat = if self.match_kind(&TokenKind::DotDot) {
                        VarRepeat::ZeroOrMore
                    } else if self.match_kind(&TokenKind::Plus) {
                        VarRepeat::OneOrMore
                    } else {
                        VarRepeat::Once
                    };
                    items.push(VarElem { ty, repeat });
                    if !self.match_kind(&TokenKind::Comma) {
                        break;
                    }
                }
                self.expect_type_close("',' or '>' (tuple<A, B>)")?;
                if items.iter().all(|e| e.repeat == VarRepeat::Once) {
                    return Ok(TypeExpr::Tuple(items.into_iter().map(|e| e.ty).collect()));
                }
                // a variadic tuple type with two ways to split one sequence is refused here, wherever it is written
                let elements: Vec<crate::variadic::Element<TypeExpr>> = items
                    .iter()
                    .map(|e| crate::variadic::Element {
                        accepts: match &e.ty {
                            TypeExpr::Union(members) => members.clone(),
                            other => vec![other.clone()],
                        },
                        repeat: match e.repeat {
                            VarRepeat::Once => crate::variadic::Repeat::Once,
                            VarRepeat::ZeroOrMore => crate::variadic::Repeat::ZeroOrMore,
                            VarRepeat::OneOrMore => crate::variadic::Repeat::OneOrMore,
                        },
                    })
                    .collect();
                if crate::variadic::is_ambiguous(&elements) {
                    return Err(ParseError::AmbiguousTuple { line: tline, col: tcol });
                }
                Ok(TypeExpr::TupleVar(items))
            }
            TokenKind::Ident(name) if name == "task" && self.check(&TokenKind::Lt) => {
                self.advance(); // '<'
                let inner = self.parse_type_expr()?;
                self.expect_type_close("'>' (task<T>)")?;
                Ok(TypeExpr::Task(Box::new(inner)))
            }
            // `Box<int>`: a generic struct with its type arguments
            TokenKind::Ident(name) if self.check(&TokenKind::Lt) => {
                self.advance(); // '<'
                let mut args = vec![self.parse_type_expr()?];
                while self.match_kind(&TokenKind::Comma) {
                    args.push(self.parse_type_expr()?);
                }
                self.expect_type_close("'>' (type arguments)")?;
                Ok(TypeExpr::Generic(name, args))
            }
            // `file.Point`: a struct or enum brought in with `as file`. the name stays dotted
            // here; spg-modules turns it into the real type
            TokenKind::Ident(name) => {
                if self.match_kind(&TokenKind::Dot) {
                    let member = self.parse_ident_name()?;
                    let dotted = format!("{name}.{member}");
                    // `g.Box<int>`: a generic struct through the alias, with its type arguments
                    if self.check(&TokenKind::Lt) {
                        self.advance(); // '<'
                        let mut args = vec![self.parse_type_expr()?];
                        while self.match_kind(&TokenKind::Comma) {
                            args.push(self.parse_type_expr()?);
                        }
                        self.expect_type_close("'>' (type arguments)")?;
                        return Ok(TypeExpr::Generic(dotted, args));
                    }
                    if let Some(target) = self.alias_for(&dotted) {
                        return Ok(target);
                    }
                    return Ok(TypeExpr::Named(dotted));
                }
                if let Some(target) = self.alias_for(&name) {
                    return Ok(target);
                }
                Ok(TypeExpr::Named(name))
            }
            other => {
                Err(ParseError::Unexpected {
                    expected: "a type (int, float, bool, string, void, array<T>, map<K, V> or struct name)".to_string(),
                    found: other,
                    line: tline,
                    col: tcol,
                })
            }
        }
    }

    // expressions. precedence chain
    // (or -> and -> equality -> comparison -> term -> factor -> unary -> call -> primary)

    /// `name<types>(`: type arguments of a call. it is read as one only when the types cannot be operands of a
    /// comparison (a builtin type, or a nested generic), or when `name` may be a generic function. otherwise
    /// `a < b, c > (d)` stays two comparisons, as it always was. the lookahead rewinds whatever it reads
    fn explicit_type_args_ahead(&mut self, callee: &str) -> bool {
        if !self.check(&TokenKind::Lt) {
            return false;
        }
        let saved = self.pos;
        let spots = self.union_or_spots.len();
        let found = match self.parse_type_args() {
            Ok(types) => {
                self.check(&TokenKind::LParen)
                    && (self.generic_candidates.contains(callee) || types.iter().any(cannot_be_operand))
            }
            Err(_) => false,
        };
        self.pos = saved;
        // the lookahead may have read an `or` as a union; that reading is rewound with the tokens
        self.union_or_spots.truncate(spots);
        found
    }

    /// `<T, U>`: the type arguments, up to and including the closing `>`
    fn parse_type_args(&mut self) -> Result<Vec<TypeExpr>, ParseError> {
        self.expect(TokenKind::Lt, "'<' (type arguments)")?;
        let mut args = vec![self.parse_type_expr()?];
        while self.match_kind(&TokenKind::Comma) {
            args.push(self.parse_type_expr()?);
        }
        self.expect_type_close("'>' (type arguments)")?;
        Ok(args)
    }

    /// `(a, b) => ...`: the tokens after the `(` are names, commas and a `)` followed by `=>`
    fn paren_lambda_ahead(&self) -> bool {
        let at = |k: usize| self.tokens.get(self.pos + k).map(|t| &t.kind);
        if !matches!(at(0), Some(TokenKind::Ident(_))) {
            return false;
        }
        let mut k = 1;
        while matches!(at(k), Some(TokenKind::Comma)) {
            if !matches!(at(k + 1), Some(TokenKind::Ident(_))) {
                return false;
            }
            k += 2;
        }
        matches!(at(k), Some(TokenKind::RParen)) && matches!(at(k + 1), Some(TokenKind::FatArrow))
    }

    /// the names and the `=>` of `(a, b) => ...`, after the `(` is already consumed
    fn parse_paren_lambda(&mut self, pos: Pos) -> Result<Expr, ParseError> {
        let mut names = Vec::new();
        loop {
            match self.advance().kind {
                TokenKind::Ident(name) => names.push(name),
                _ => unreachable!("paren_lambda_ahead checked the names"),
            }
            if !self.match_kind(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(TokenKind::RParen, "')' (lambda parameters)")?;
        self.expect(TokenKind::FatArrow, "'=>' (lambda)")?;
        self.parse_short_lambda(names, pos)
    }

    /// the body of `x => body` or `(a, b) => body`: one expression, which is the lambda's return.
    /// the parameters have no type written: it comes from the place the lambda is in (see the checker)
    fn parse_short_lambda(&mut self, names: Vec<String>, pos: Pos) -> Result<Expr, ParseError> {
        let body = self.parse_expr()?;
        let params = names
            .into_iter()
            .map(|name| Param { name, type_ann: TypeExpr::Infer, default: None, public: false })
            .collect();
        let stmts = vec![Stmt::Return { value: Some(body), pos: pos.clone() }];
        Ok(Expr::Lambda { params, return_type: None, body: Block { stmts, pos: pos.clone() }, pos })
    }

    fn parse_expr(&mut self) -> Result<Expr, ParseError> {
        // `if` in expression position is caught right here, at the top
        // of the chain
        if self.check(&TokenKind::If) {
            return self.parse_if_expr();
        }
        self.parse_pipe()
    }

    /// `x |> f(a)` and `x then f(a)`: the pipe. loosest of all the binary
    /// forms, left-associative. the left value becomes the FIRST argument,
    /// so `x |> f(a)` is `f(x, a)` and `a + b |> f()` is `f(a + b)`. both
    /// spellings build the same call node, so nothing downstream knows
    /// the difference. the right side must be a call: `x |> f` alone is
    /// rejected, since there is nothing to apply.
    fn parse_pipe(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_coalesce()?;
        while self.check(&TokenKind::PipeArrow) {
            self.advance();
            let rhs = self.peek().clone();
            let right = self.parse_coalesce()?;
            match right {
                Expr::Call { callee, mut args, pos } => {
                    args.insert(0, left);
                    left = Expr::Call { callee, args, pos };
                }
                _ => {
                    return Err(ParseError::Unexpected {
                        expected: "a function call after the pipe, like `f()`".to_string(),
                        found: rhs.kind,
                        line: rhs.line,
                        col: rhs.col,
                    });
                }
            }
        }
        Ok(left)
    }

    /// `a ?? b ?? c`: the loosest binary operator, right-associative
    fn parse_coalesce(&mut self) -> Result<Expr, ParseError> {
        let left = self.parse_or()?;
        if self.check(&TokenKind::QuestionQuestion) {
            let pos = self.peek_pos();
            self.advance();
            let right = self.parse_coalesce()?;
            let span = self.expr_span(&left, pos);
            return Ok(Expr::Binary { left: Box::new(left), op: BinaryOp::Coalesce, right: Box::new(right), pos: span });
        }
        Ok(left)
    }

    /// parses one expression with struct literals disabled. used for
    /// `if`/`while` conditions and `for .. in` iterables, where `Ident {`
    /// would otherwise be read as a struct literal instead of the
    /// following block's opening brace. saves/restores the previous
    /// flag value (rather than clearing it back to
    /// `false` unconditionally), so nesting works: parsing the condition of an `if`
    /// that sits inside another `if`'s condition still disables struct
    /// literals for the inner one too. nested ifs, nested suffering.
    fn parse_expr_no_struct_literal(&mut self) -> Result<Expr, ParseError> {
        let prev = self.no_struct_literal;
        self.no_struct_literal = true;
        let result = self.parse_expr();
        self.no_struct_literal = prev;
        result
    }

    /// `if (cond) { } when (cond2) { } else { }` as an EXPRESSION (used
    /// as a value, e.g. `let x = if (a) {1} when (b) {2} else {3}`).
    /// same desugaring trick as the statement version: each `when`
    /// becomes a nested `IfExpr` wrapped in a one-statement `Block`, so it
    /// fits the existing `else_branch: Box<Block>` field unchanged. the
    /// difference from the statement version: `else` stays
    /// mandatory at the end of the chain. an if-EXPRESSION must always
    /// produce a value on every path, so the recursion here has no
    /// "no else, no problem" exit. it's `when` all the way down to a
    /// required final `else`. no escape hatch.
    fn parse_if_expr(&mut self) -> Result<Expr, ParseError> {
        let pos = self.peek_pos();
        self.advance(); // if

        self.expect(TokenKind::LParen, "'('")?;
        let cond = self.parse_expr_no_struct_literal()?;
        self.expect(TokenKind::RParen, "')'")?;

        let then_branch = self.parse_block()?;
        let else_branch = self.parse_when_or_else_tail_expr()?;

        Ok(Expr::IfExpr { cond: Box::new(cond), then_branch: Box::new(then_branch), else_branch: Box::new(else_branch), pos })
    }

    /// parses what follows an if-expression's (or a previous when's)
    /// body: another `when (cond) { }` (recurses, same wrap-in-Block
    /// trick as the statement version) or the mandatory trailing
    /// `else { }`. there's no "neither" case here, unlike the
    /// statement version, since an if-expression always needs a value.
    fn parse_when_or_else_tail_expr(&mut self) -> Result<Block, ParseError> {
        if self.check(&TokenKind::Elif) {
            let when_pos = self.peek_pos();
            self.advance(); // elif
            self.expect(TokenKind::LParen, "'('")?;
            let when_cond = self.parse_expr_no_struct_literal()?;
            self.expect(TokenKind::RParen, "')'")?;
            let when_body = self.parse_block()?;
            let rest = self.parse_when_or_else_tail_expr()?;

            Ok(Block {
                stmts: vec![Stmt::ExprStmt(Expr::IfExpr {
                    cond: Box::new(when_cond),
                    then_branch: Box::new(when_body),
                    else_branch: Box::new(rest),
                    pos: when_pos,
                })],
                pos: self.peek_pos(),
            })
        } else if self.match_kind(&TokenKind::Else) {
            self.parse_block()
        } else {
            let p = self.peek_pos();
            Err(ParseError::MissingElseInIfExpr { line: p.line, col: p.col })
        }
    }

    fn parse_or(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_and()?;
        while self.check(&TokenKind::OrOr) {
            let pos = self.peek_pos();
            self.or_spots.push((pos.line, pos.col));
            self.advance();
            let right = self.parse_and()?;
            let span = self.expr_span(&left, pos);
            left = Expr::Binary { left: Box::new(left), op: BinaryOp::Or, right: Box::new(right), pos: span };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_equality()?;
        while self.check(&TokenKind::AndAnd) {
            let pos = self.peek_pos();
            self.advance();
            let right = self.parse_equality()?;
            let span = self.expr_span(&left, pos);
            left = Expr::Binary { left: Box::new(left), op: BinaryOp::And, right: Box::new(right), pos: span };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_comparison()?;
        loop {
            let op = match &self.peek().kind {
                TokenKind::EqEq => BinaryOp::Eq,
                TokenKind::NotEq => BinaryOp::NotEq,
                _ => break,
            };
            let pos = self.peek_pos();
            self.advance();
            let right = self.parse_comparison()?;
            let span = self.expr_span(&left, pos);
            left = Expr::Binary { left: Box::new(left), op, right: Box::new(right), pos: span };
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_bitor()?;
        loop {
            // `<<=` and `>>=` start with a `<` or `>` that is not a comparison: leave them to the statement
            if self.adjacent_pair(&TokenKind::Lt, &TokenKind::LtEq) || self.adjacent_pair(&TokenKind::Gt, &TokenKind::GtEq) {
                break;
            }
            let op = match &self.peek().kind {
                TokenKind::Lt => BinaryOp::Lt,
                TokenKind::Gt => BinaryOp::Gt,
                TokenKind::LtEq => BinaryOp::LtEq,
                TokenKind::GtEq => BinaryOp::GtEq,
                TokenKind::In => BinaryOp::In,
                _ => break,
            };
            let pos = self.peek_pos();
            self.advance();
            let right = self.parse_bitor()?;
            let span = self.expr_span(&left, pos);
            left = Expr::Binary { left: Box::new(left), op, right: Box::new(right), pos: span };
        }
        Ok(left)
    }

    /// `a | b`: bitwise or. binds looser than `^`, tighter than the comparisons (as in Rust, so
    /// `flags & 1 == 1` reads as `(flags & 1) == 1`)
    fn parse_bitor(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_bitxor()?;
        while self.check(&TokenKind::Pipe) {
            let pos = self.peek_pos();
            self.advance();
            let right = self.parse_bitxor()?;
            let span = self.expr_span(&left, pos);
            left = Expr::Binary { left: Box::new(left), op: BinaryOp::BitOr, right: Box::new(right), pos: span };
        }
        Ok(left)
    }

    /// `a ^ b`: bitwise xor
    fn parse_bitxor(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_bitand()?;
        while self.check(&TokenKind::Caret) {
            let pos = self.peek_pos();
            self.advance();
            let right = self.parse_bitand()?;
            let span = self.expr_span(&left, pos);
            left = Expr::Binary { left: Box::new(left), op: BinaryOp::BitXor, right: Box::new(right), pos: span };
        }
        Ok(left)
    }

    /// `a & b`: bitwise and
    fn parse_bitand(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_shift()?;
        while self.check(&TokenKind::Amp) {
            let pos = self.peek_pos();
            self.advance();
            let right = self.parse_shift()?;
            let span = self.expr_span(&left, pos);
            left = Expr::Binary { left: Box::new(left), op: BinaryOp::BitAnd, right: Box::new(right), pos: span };
        }
        Ok(left)
    }

    /// `a << n` and `a >> n`, written as two adjacent `<` or `>` (see `adjacent_pair`). binds looser
    /// than `+ -`, as in Rust, so `1 << n + 1` is `1 << (n + 1)`
    fn parse_shift(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_term()?;
        loop {
            let op = if self.adjacent_pair(&TokenKind::Lt, &TokenKind::Lt) {
                BinaryOp::Shl
            } else if self.adjacent_pair(&TokenKind::Gt, &TokenKind::Gt) {
                BinaryOp::Shr
            } else {
                break;
            };
            let pos = self.peek_pos();
            self.advance();
            self.advance();
            let right = self.parse_term()?;
            let span = self.expr_span(&left, pos);
            left = Expr::Binary { left: Box::new(left), op, right: Box::new(right), pos: span };
        }
        Ok(left)
    }

    fn parse_term(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_factor()?;
        loop {
            let op = match &self.peek().kind {
                TokenKind::Plus => BinaryOp::Add,
                // `-` at the start of a line is a new statement (`a` / `-1`),
                // not `a - 1`. write `a - 1` or `a -\n 1` to subtract
                TokenKind::Minus if !self.starts_new_line() => BinaryOp::Sub,
                _ => break,
            };
            let pos = self.peek_pos();
            self.advance();
            let right = self.parse_factor()?;
            let span = self.expr_span(&left, pos);
            left = Expr::Binary { left: Box::new(left), op, right: Box::new(right), pos: span };
        }
        Ok(left)
    }

    fn parse_factor(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_unary()?;
        loop {
            let op = match &self.peek().kind {
                TokenKind::Star => BinaryOp::Mul,
                TokenKind::Slash => BinaryOp::Div,
                TokenKind::Percent => BinaryOp::Mod,
                _ => break,
            };
            let pos = self.peek_pos();
            self.advance();
            let right = self.parse_unary()?;
            let span = self.expr_span(&left, pos);
            left = Expr::Binary { left: Box::new(left), op, right: Box::new(right), pos: span };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        let pos = self.peek_pos();
        match &self.peek().kind {
            TokenKind::Minus => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::Unary { op: UnaryOp::Neg, expr: Box::new(expr), pos })
            }
            TokenKind::Not => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::Unary { op: UnaryOp::Not, expr: Box::new(expr), pos })
            }
            TokenKind::Tilde => {
                self.advance();
                let expr = self.parse_unary()?;
                Ok(Expr::Unary { op: UnaryOp::BitNot, expr: Box::new(expr), pos })
            }
            // `++x` / `--x`: prefix increment/decrement, an expression that
            // yields the NEW value. the target is checked later (see IncDec)
            TokenKind::PlusPlus | TokenKind::MinusMinus => {
                let delta = if self.check(&TokenKind::PlusPlus) { 1 } else { -1 };
                self.advance();
                let target = self.parse_call()?;
                Ok(Expr::IncDec { target: Box::new(target), delta, prefix: true, pos })
            }
            _ => self.parse_power(),
        }
    }

    /// `**` binds tighter than `* / %` (standard math convention) and,
    /// unlike them, is RIGHT-associative: `2 ** 3 ** 2` parses as
    /// `2 ** (3 ** 2)` = 512, not `(2 ** 3) ** 2` = 64. matching every
    /// other language that has `**` (Python, JS, Ruby...). that's why
    /// this recurses back into itself on the right side, instead of
    /// looping like parse_factor does for its left-associative operators.
    fn parse_power(&mut self) -> Result<Expr, ParseError> {
        let base = self.parse_call()?;
        if self.check(&TokenKind::StarStar) {
            let pos = self.peek_pos();
            self.advance();
            let exponent = self.parse_power()?; // right-associative recursion
            let span = self.expr_span(&base, pos);
            return Ok(Expr::Binary { left: Box::new(base), op: BinaryOp::Pow, right: Box::new(exponent), pos: span });
        }
        Ok(base)
    }

    fn parse_call(&mut self) -> Result<Expr, ParseError> {
        let mut expr = self.parse_primary()?;

        loop {
            // `(` and `[` on a new line start a new statement, not a call or
            // an index of the line above (`f` / `(0)` is two statements). newlines matter.
            let breaks_line = self.starts_new_line();
            if self.check(&TokenKind::LParen) && !breaks_line {
                let pos = self.peek_pos();
                self.advance(); // (

                let mut args = Vec::new();
                if !self.check(&TokenKind::RParen) {
                    args.push(self.parse_call_arg()?);
                    while self.match_kind(&TokenKind::Comma) {
                        args.push(self.parse_call_arg()?);
                    }
                }
                self.expect(TokenKind::RParen, "')'")?;
                // once an argument is named, every later one must be too: `f(1, x: 2, 3)` has no order
                let mut seen_named = false;
                for arg in &args {
                    match arg {
                        Expr::NamedArg { .. } => seen_named = true,
                        other if seen_named => {
                            let (line, col) = other.pos().map(|p| (p.line, p.col)).unwrap_or((0, 0));
                            return Err(ParseError::PositionalAfterNamed { line, col });
                        }
                        _ => {}
                    }
                }

                let span = self.expr_span(&expr, pos);
                expr = Expr::Call { callee: Box::new(expr), args, pos: span };
            } else if self.check(&TokenKind::LBracket) && !breaks_line {
                let pos = self.peek_pos();
                self.advance(); // [
                let index = self.parse_expr()?;
                self.expect(TokenKind::RBracket, "']'")?;

                let span = self.expr_span(&expr, pos);
                expr = Expr::Index { array: Box::new(expr), index: Box::new(index), pos: span };
            } else if self.check(&TokenKind::Dot) {
                let pos = self.peek_pos();
                self.advance(); // .
                // `t.0`, `t.1`: a tuple position. a Field named by the number; the
                // typechecker reads it as a position only on a tuple
                if let TokenKind::Int(n) = self.peek().kind.clone() {
                    self.advance();
                    let span = self.expr_span(&expr, pos);
                    expr = Expr::Field { object: Box::new(expr), field: n.to_string(), pos: span };
                    continue;
                }
                // `t.-1`: a position counted from the end of the tuple. the name is `-1`; the checker reads it
                if self.match_kind(&TokenKind::Minus) {
                    let name = match self.peek().kind.clone() {
                        TokenKind::Int(n) => {
                            self.advance();
                            format!("-{}", n)
                        }
                        // `t.-x`: not a position; the checker says so
                        _ => "-".to_string(),
                    };
                    let span = self.expr_span(&expr, pos);
                    expr = Expr::Field { object: Box::new(expr), field: name, pos: span };
                    continue;
                }
                // `x.string()`, `x.int()`, `x.float()`: the type keywords are also
                // method names after a dot (other names aren't affected)
                let field = match self.peek().kind {
                    TokenKind::TypeInt | TokenKind::TypeFloat | TokenKind::TypeF32 | TokenKind::TypeString | TokenKind::TypeBool
                    | TokenKind::TypeI8 | TokenKind::TypeI16 | TokenKind::TypeI32 | TokenKind::TypeU8 | TokenKind::TypeU16
                    | TokenKind::TypeU32 | TokenKind::TypeU64 | TokenKind::From => {
                        let name = self.parse_member_name()?;
                        name
                    }
                    _ => self.parse_ident_name()?,
                };

                // `file.Point { x: 1 }`: a struct literal of a file brought in with `as`. only where
                // a struct literal can start, like `Point { }`
                if let Expr::Ident(alias, _) = &expr {
                    if !self.no_struct_literal && self.check(&TokenKind::LBrace) {
                        let name = format!("{alias}.{field}");
                        expr = self.parse_struct_lit(name, pos)?;
                        continue;
                    }
                }

                let span = self.expr_span(&expr, pos);
                expr = Expr::Field { object: Box::new(expr), field, pos: span };
            } else if (self.check(&TokenKind::PlusPlus) || self.check(&TokenKind::MinusMinus)) && !breaks_line {
                // `i++` / `i--`: postfix, yields the OLD value. same line only,
                // so a `++` starting the next line is a prefix of the next statement
                let delta = if self.check(&TokenKind::PlusPlus) { 1 } else { -1 };
                let pos = self.peek_pos();
                self.advance();
                expr = Expr::IncDec { target: Box::new(expr), delta, prefix: false, pos };
                break;
            } else {
                break;
            }
        }

        Ok(expr)
    }

    /// parses `{ field: value, ... }` for a struct literal whose type
    /// name and position were already eaten by `parse_primary`.
    /// struct literals are allowed again inside the field values, even if
    /// the literal itself was reached with `no_struct_literal` cleared
    /// by an enclosing call. once we've committed to `Name {`, we're no
    /// longer in the ambiguous position, so nested field values (e.g. a
    /// field that is itself a struct literal) parse under the ordinary
    /// rule. back to normal.
    fn parse_struct_lit(&mut self, name: String, pos: Pos) -> Result<Expr, ParseError> {
        self.advance(); // {
        let prev = self.no_struct_literal;
        self.no_struct_literal = false;

        let mut fields = Vec::new();
        if !self.check(&TokenKind::RBrace) {
            fields.push(self.parse_struct_field()?);
            while self.match_kind(&TokenKind::Comma) {
                if self.check(&TokenKind::RBrace) {
                    break; // trailing comma
                }
                fields.push(self.parse_struct_field()?);
            }
        }
        self.expect(TokenKind::RBrace, "'}'")?;

        self.no_struct_literal = prev;
        Ok(Expr::StructLit { name, fields, pos })
    }

    /// one argument of a call: `expr`, or `name: expr` (a named argument). `Ident :` is
    /// only ever a named argument here, since a call argument is never a type or a map key.
    fn parse_call_arg(&mut self) -> Result<Expr, ParseError> {
        if matches!(self.peek().kind, TokenKind::Ident(_)) && self.next_is(&TokenKind::Colon) {
            let pos = self.peek_pos();
            let name = self.parse_ident_name()?;
            self.expect(TokenKind::Colon, "':'")?;
            let value = self.parse_expr()?;
            return Ok(Expr::NamedArg { name, value: Box::new(value), pos });
        }
        self.parse_expr()
    }

    fn parse_struct_field(&mut self) -> Result<(String, Expr), ParseError> {
        let field_name = self.parse_ident_name()?;
        self.expect(TokenKind::Colon, "':'")?;
        let value = self.parse_expr()?;
        Ok((field_name, value))
    }

    /// `@ns.member` → a single qualified identifier `"@ns.member"`. the
    /// postfix loop then turns `@ns.member(args)` into an ordinary call, so
    /// the typechecker/compiler/VM see namespaces as just a naming scheme
    /// for builtins (no runtime namespace value exists. there's nothing to see).
    fn parse_namespace_access(&mut self, ns: String, pos: Pos) -> Result<Expr, ParseError> {
        if !self.check(&TokenKind::Dot) {
            return Err(ParseError::NamespaceWithoutMember { name: ns, line: pos.line, col: pos.col });
        }
        self.advance(); // .
        let member = self.parse_member_name()?;
        Ok(Expr::Ident(format!("@{}.{}", ns, member), pos))
    }

    /// `int::max`: the type's name and position were already eaten by `parse_primary`.
    /// the property name is checked later, by the typechecker, against the type's list.
    fn parse_type_prop(&mut self, ty: &str, pos: Pos) -> Result<Expr, ParseError> {
        self.advance(); // ::
        let name = self.parse_ident_name()?;
        Ok(Expr::TypeProp { ty: ty.to_string(), name, pos })
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        let pos = self.peek_pos();
        match self.advance().kind {
            TokenKind::Int(n) => Ok(Expr::IntLit(n, pos)),
            TokenKind::UInt(n) => Ok(Expr::UIntLit(n, pos)),
            TokenKind::Float(f) => Ok(Expr::FloatLit(f, pos)),
            TokenKind::Str(s) => Ok(Expr::StringLit(s, pos)),
            TokenKind::Bool(b) => Ok(Expr::BoolLit(b, pos)),
            TokenKind::LBrace => self.parse_curly(pos),
            TokenKind::NoneLit => Ok(Expr::NoneLit(pos)),
            TokenKind::Namespace(name) => self.parse_namespace_access(name, pos),
            TokenKind::Function => {
                self.expect(TokenKind::LParen, "'(' (anonymous function)")?;
                let mut params = Vec::new();
                if !self.check(&TokenKind::RParen) {
                    params.push(self.parse_param(true)?);
                    while self.match_kind(&TokenKind::Comma) {
                        params.push(self.parse_param(true)?);
                    }
                }
                self.expect(TokenKind::RParen, "')'")?;
                let return_type = if self.match_kind(&TokenKind::Arrow) { Some(self.parse_type_expr()?) } else { None };
                let body = self.parse_block()?;
                Ok(Expr::Lambda { params, return_type, body, pos })
            }
            TokenKind::TypeInt if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("int", pos),
            TokenKind::TypeFloat if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("float", pos),
            TokenKind::TypeF32 if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("f32", pos),
            TokenKind::TypeI8 if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("i8", pos),
            TokenKind::TypeI16 if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("i16", pos),
            TokenKind::TypeI32 if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("i32", pos),
            TokenKind::TypeU8 if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("u8", pos),
            TokenKind::TypeU16 if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("u16", pos),
            TokenKind::TypeU32 if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("u32", pos),
            TokenKind::TypeU64 if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("u64", pos),
            TokenKind::TypeBool if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("bool", pos),
            TokenKind::TypeString if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("string", pos),
            TokenKind::TypeArray if self.check(&TokenKind::DoubleColon) => self.parse_type_prop("array", pos),
            // `add<int>(3)`: type arguments before a call. only when a `(` follows the closing `>`, so `a < b`
            // stays a comparison
            TokenKind::Ident(name) if self.explicit_type_args_ahead(&name) => {
                let type_args = self.parse_type_args()?;
                self.type_app_callees.push(name.clone());
                Ok(Expr::TypeApp { callee: Box::new(Expr::Ident(name, pos.clone())), type_args, pos })
            }
            TokenKind::Ident(name) if self.check(&TokenKind::FatArrow) => {
                self.advance(); // '=>'
                self.parse_short_lambda(vec![name], pos)
            }
            TokenKind::Ident(name) => {
                // `Name {` starts a struct literal, unless we're inside
                // an if/while condition or a for-in iterable. there,
                // the `{` almost always belongs to the following block,
                // not to a struct literal (see `no_struct_literal`'s
                // doc comment). checking `self.check(&LBrace)` here
                // (rather than in the postfix loop) keeps this ambiguity
                // local to the one token sequence that causes it. contained mess.
                if !self.no_struct_literal && self.check(&TokenKind::LBrace) {
                    self.parse_struct_lit(name, pos)
                } else {
                    Ok(Expr::Ident(name, pos))
                }
            }
            TokenKind::LParen if self.paren_lambda_ahead() => self.parse_paren_lambda(pos),
            TokenKind::LParen => {
                // `()`: the empty tuple
                if self.match_kind(&TokenKind::RParen) {
                    return Ok(Expr::Tuple(Vec::new(), pos));
                }
                let first = self.parse_expr()?;
                // `(a, b)` and `(x,)`: a tuple, when a comma follows the first expression
                if self.match_kind(&TokenKind::Comma) {
                    let mut items = vec![first];
                    while !self.check(&TokenKind::RParen) {
                        items.push(self.parse_expr()?);
                        if !self.match_kind(&TokenKind::Comma) {
                            break;
                        }
                    }
                    self.expect(TokenKind::RParen, "')' (closes the tuple)")?;
                    return Ok(Expr::Tuple(items, pos));
                }
                self.expect(TokenKind::RParen, "')'")?;
                Ok(first)
            }
            TokenKind::LBracket => {
                // `[:]` is the empty map
                if self.match_kind(&TokenKind::Colon) {
                    self.expect(TokenKind::RBracket, "']' (the empty map is written '[:]')")?;
                    return Ok(Expr::MapLit(Vec::new(), pos));
                }
                let mut items = Vec::new();
                if !self.check(&TokenKind::RBracket) {
                    items.push(self.parse_expr()?);
                    // a ':' after the first element makes it a map literal
                    if self.match_kind(&TokenKind::Colon) {
                        let mut entries = Vec::new();
                        let first_key = items.pop().expect("one element was just pushed");
                        entries.push((first_key, self.parse_expr()?));
                        while self.match_kind(&TokenKind::Comma) {
                            let key = self.parse_expr()?;
                            self.expect(TokenKind::Colon, "':' (map entries are 'key: value')")?;
                            entries.push((key, self.parse_expr()?));
                        }
                        self.expect(TokenKind::RBracket, "']'")?;
                        return Ok(Expr::MapLit(entries, pos));
                    }
                    while self.match_kind(&TokenKind::Comma) {
                        items.push(self.parse_expr()?);
                    }
                }
                self.expect(TokenKind::RBracket, "']'")?;
                Ok(Expr::ArrayLit(items, pos))
            }
            TokenKind::DotDot | TokenKind::DotDotDot => Err(ParseError::RangeOutsideFor { line: pos.line, col: pos.col }),
            // `string.len(s)`: the string functions are the `@string` namespace, like `@math` and `@array`
            TokenKind::TypeString if self.check(&TokenKind::Dot) => Err(ParseError::Unexpected {
                expected: "a value; the string functions are written with '@', as in @string.len(s)".to_string(),
                found: TokenKind::TypeString,
                line: pos.line,
                col: pos.col,
            }),
            other => Err(ParseError::Unexpected {
                expected: "an expression (literal, identifier, '(' or 'if')".to_string(),
                found: other,
                line: pos.line,
                col: pos.col,
            }),
        }
    }
}

impl ParseError {
    // mantida para uso futuro
    #[allow(dead_code)]
    fn friendly_text(&self, file: Option<&str>) -> String {
        let place = |line: &usize, col: &usize| match file {
            Some(f) => format!("on line {}, column {} in `{}`", line, col, f),
            None => format!("on line {}, column {}", line, col),
        };
        match self {
            ParseError::Unexpected { expected, found, line, col } => {
                let hint = if matches!(found, TokenKind::Eof) { spg_lexer::HINT_EOF } else { spg_lexer::HINT_SYNTAX };
                format!(
                    "Oops! {} I expected {}, but I found {}. {}",
                    place(line, col), expected, describe_token(found), hint
                )
            }
            ParseError::UnexpectedEof { expected } => match file {
                Some(f) => format!("Oops! the file `{}` ended too early, while I was still waiting for {}. {}", f, expected, spg_lexer::HINT_EOF),
                None => format!("Oops! the file ended too early, while I was still waiting for {}. {}", expected, spg_lexer::HINT_EOF),
            },
            ParseError::MissingElseInIfExpr { line, col } => format!(
                "Oops! {} an 'if' used as a value needs an 'else' too. {}",
                place(line, col), spg_lexer::HINT_ELSE
            ),
            // the rarer ones keep their own wording, with the general hint
            _ => {
                let fact = match file {
                    Some(f) => format!("{} in `{}`", self, f),
                    None => self.to_string(),
                };
                spg_lexer::friendly_sentence(&fact, spg_lexer::HINT_SYNTAX)
            }
        }
    }
}

/// a token as a person would say it: `the name 'x'`, `the number 4`, `'(' `, `the end of the file`
// mantida para uso futuro
#[allow(dead_code)]
fn describe_token(k: &TokenKind) -> String {
    match k {
        TokenKind::Eof => "the end of the file".to_string(),
        TokenKind::Newline => "the end of the line".to_string(),
        TokenKind::Ident(s) => format!("the name '{}'", s),
        TokenKind::Int(n) => format!("the number {}", n),
        TokenKind::UInt(n) => format!("the number {}", n),
        TokenKind::Float(x) => format!("the number {}", x),
        TokenKind::Str(_) => "a text".to_string(),
        TokenKind::Bool(b) => format!("'{}'", b),
        TokenKind::NoneLit => "'none'".to_string(),
        other => format!("'{}'", symbol_text(other)),
    }
}

/// the written form of a symbol or keyword token (for messages)
// mantida para uso futuro
#[allow(dead_code)]
fn symbol_text(k: &TokenKind) -> &'static str {
    match k {
        TokenKind::Plus => "+",
        TokenKind::Minus => "-",
        TokenKind::Star => "*",
        TokenKind::Slash => "/",
        TokenKind::Percent => "%",
        TokenKind::StarStar => "**",
        TokenKind::Eq => "=",
        TokenKind::EqEq => "==",
        TokenKind::NotEq => "!=",
        TokenKind::PlusEq => "+=",
        TokenKind::MinusEq => "-=",
        TokenKind::StarEq => "*=",
        TokenKind::SlashEq => "/=",
        TokenKind::PercentEq => "%=",
        TokenKind::Amp => "&",
        TokenKind::Pipe => "|",
        TokenKind::Caret => "^",
        TokenKind::Tilde => "~",
        TokenKind::AmpEq => "&=",
        TokenKind::PipeEq => "|=",
        TokenKind::CaretEq => "^=",
        TokenKind::PlusPlus => "++",
        TokenKind::MinusMinus => "--",
        TokenKind::Lt => "<",
        TokenKind::Gt => ">",
        TokenKind::LtEq => "<=",
        TokenKind::GtEq => ">=",
        TokenKind::AndAnd => "&&",
        TokenKind::OrOr => "||",
        TokenKind::PipeArrow => "|>",
        TokenKind::Question => "?",
        TokenKind::QuestionQuestion => "??",
        TokenKind::Not => "!",
        TokenKind::Arrow => "->",
        TokenKind::FatArrow => "=>",
        TokenKind::Colon => ":",
        TokenKind::Comma => ",",
        TokenKind::Dot => ".",
        TokenKind::DoubleColon => "::",
        TokenKind::DotDot => "..",
        TokenKind::DotDotDot => "...",
        TokenKind::LParen => "(",
        TokenKind::RParen => ")",
        TokenKind::LBrace => "{",
        TokenKind::RBrace => "}",
        TokenKind::LAngle => "<",
        TokenKind::RAngle => ">",
        TokenKind::LBracket => "[",
        TokenKind::RBracket => "]",
        TokenKind::Semicolon => ";",
        TokenKind::Let => "let",
        TokenKind::Const => "const",
        TokenKind::Function => "fn",
        TokenKind::Return => "return",
        TokenKind::If => "if",
        TokenKind::Else => "else",
        TokenKind::While => "while",
        TokenKind::Do => "do",
        TokenKind::For => "for",
        TokenKind::In => "in",
        TokenKind::Try => "try",
        TokenKind::Catch => "catch",
        TokenKind::Throw => "throw",
        TokenKind::Break => "break",
        TokenKind::Continue => "continue",
        TokenKind::When => "when",
        TokenKind::Elif => "elif",
        TokenKind::Use => "use",
        TokenKind::Attach => "attach",
        TokenKind::Public => "public",
        TokenKind::From => "from",
        TokenKind::Struct => "struct",
        TokenKind::NamespaceKw => "namespace",
        TokenKind::Enum => "enum",
        TokenKind::TypeInt => "int",
        TokenKind::TypeI8 => "i8",
        TokenKind::TypeI16 => "i16",
        TokenKind::TypeI32 => "i32",
        TokenKind::TypeU8 => "u8",
        TokenKind::TypeU16 => "u16",
        TokenKind::TypeU32 => "u32",
        TokenKind::TypeU64 => "u64",
        TokenKind::TypeFloat => "float",
        TokenKind::TypeF32 => "f32",
        TokenKind::TypeBool => "bool",
        TokenKind::TypeString => "string",
        TokenKind::TypeVoid => "void",
        TokenKind::TypeArray => "array",
        _ => "this part of the code",
    }
}

/// `som` + `add` -> `som.add`, for a member declared inside `namespace som { }`
fn qualify_member(ns: &str, mut stmt: Stmt) -> Stmt {
    match &mut stmt {
        Stmt::Let { name, .. } | Stmt::Const { name, .. } | Stmt::FunctionDecl { name, .. } => {
            let full = format!("{}.{}", ns, name);
            *name = full;
        }
        _ => {}
    }
    stmt
}

impl ParseError {
    /// the place of the error, when the error carries one: (line, column)
    pub fn spot(&self) -> Option<(usize, usize)> {
        match self {
            ParseError::Unexpected { line, col, .. }
            | ParseError::MissingElseInIfExpr { line, col }
            | ParseError::CurlyError { line, col, .. }
            | ParseError::ReservedName { line, col, .. }
            | ParseError::NamespaceWithoutMember { line, col, .. }
            | ParseError::RangeOutsideFor { line, col }
            | ParseError::PositionalAfterNamed { line, col }
            | ParseError::FieldMethodClash { line, col, .. }
            | ParseError::GuardError { line, col, .. }
            | ParseError::DuplicateVariant { line, col, .. }
            | ParseError::AmbiguousTuple { line, col }
            | ParseError::EmptyEnum { line, col, .. }
            | ParseError::EnumValueType { line, col, .. }
            | ParseError::EnumValueNeeded { line, col, .. }
            | ParseError::EnumFields { line, col, .. }
            | ParseError::FunctionInBlock { line, col, .. }
            | ParseError::TypeAliasDuplicate { line, col, .. } => Some((*line, *col)),
            ParseError::UnexpectedEof { .. } => None,
        }
    }

    /// stable code for the frame header (`error[E0100]`)
    pub fn code(&self) -> &'static str {
        match self {
            ParseError::Unexpected { .. } => "E0100",
            ParseError::MissingElseInIfExpr { .. } => "E0101",
            ParseError::CurlyError { .. } => "E0115",
            ParseError::UnexpectedEof { .. } => "E0102",
            ParseError::ReservedName { .. } => "E0103",
            ParseError::NamespaceWithoutMember { .. } => "E0104",
            ParseError::RangeOutsideFor { .. } => "E0105",
            ParseError::PositionalAfterNamed { .. } => "E0106",
            ParseError::FieldMethodClash { .. } => "E0107",
            ParseError::GuardError { .. } => "E0108",
            ParseError::DuplicateVariant { .. } => "E0109",
            ParseError::AmbiguousTuple { .. } => "E0230",
            ParseError::EmptyEnum { .. } => "E0110",
            ParseError::EnumValueType { .. } => "E0111",
            ParseError::EnumValueNeeded { .. } => "E0112",
            ParseError::EnumFields { .. } => "E0114",
            ParseError::FunctionInBlock { .. } => "E0113",
            ParseError::TypeAliasDuplicate { .. } => "E0130",
        }
    }

    /// the bare fact for the frame header
    pub fn fact(&self) -> String {
        match self {
            ParseError::Unexpected { expected, found, .. } => {
                format!("expected {}, found {}", expected, spg_lexer::token::describe(found))
            }
            ParseError::MissingElseInIfExpr { .. } => "'if' used as a value needs an 'else'".to_string(),
            ParseError::CurlyError { message, .. } => message.clone(),
            ParseError::UnexpectedEof { expected } => format!("unexpected end of file, expected {}", expected),
            ParseError::ReservedName { name, .. } => format!("'@{}' is a library namespace, not a name", name.trim_start_matches('@')),
            ParseError::NamespaceWithoutMember { name, .. } => format!("namespace '@{}' used without a member", name),
            ParseError::RangeOutsideFor { .. } => "a range (a..b) is only allowed in a 'for' header".to_string(),
            ParseError::PositionalAfterNamed { .. } => "a positional argument cannot follow a named one".to_string(),
            ParseError::FieldMethodClash { struct_name, name, .. } => {
                format!("'{}' is both a field and a method of '{}'", name, struct_name)
            }
            ParseError::GuardError { struct_name, reason, .. } => {
                format!("invalid guard rule in '{}': {}", struct_name, reason)
            }
            ParseError::DuplicateVariant { enum_name, name, .. } => {
                format!("variant '{}' is declared twice in enum '{}'", name, enum_name)
            }
            ParseError::AmbiguousTuple { .. } => {
                "this variadic tuple type can be split into its elements in more than one way".to_string()
            }
            ParseError::EmptyEnum { name, .. } => format!("enum '{}' needs at least one variant", name),
            ParseError::EnumFields { enum_name, name, reason, .. } => format!(
                "variant '{}' of enum '{}' {}",
                name,
                enum_name,
                if *reason == "empty" { "has empty parentheses" } else { "has fields and an explicit value" }
            ),
            ParseError::EnumValueType { enum_name, name, found, expected, .. } => format!(
                "variant '{}' of enum '{}' is {}, but its other variants are {}",
                name, enum_name, found, expected
            ),
            ParseError::EnumValueNeeded { enum_name, name, .. } => {
                format!("variant '{}' of enum '{}' needs a value", name, enum_name)
            }
            ParseError::FunctionInBlock { name, problem, .. } => format!("function '{}' inside a block {}", name, problem),
            ParseError::TypeAliasDuplicate { name, .. } => format!("type '{}' is declared twice", name),
        }
    }

    /// why the parser can't go on, in one sentence (none when the fact says it all)
    pub fn why(&self) -> Option<String> {
        let text = match self {
            ParseError::Unexpected { .. } => "the statement is not complete or the text is not what the grammar expects here".to_string(),
            ParseError::MissingElseInIfExpr { .. } => "an 'if' that gives a value must give one on every path".to_string(),
            ParseError::CurlyError { .. } => "a curly is copied into one statement per element, so it needs a statement to copy and one size for all its curlies".to_string(),
            ParseError::UnexpectedEof { .. } => "the file ends while a block, a bracket or a statement is still open".to_string(),
            ParseError::ReservedName { .. } => "namespaces (@math, @time...) are reserved: they can't name variables, functions, types or fields".to_string(),
            ParseError::AmbiguousTuple { .. } => "two variadic elements take the same items, so one sequence has two splits".to_string(),
            ParseError::NamespaceWithoutMember { .. } => "a namespace is a group of functions, so it must be followed by '.name'".to_string(),
            ParseError::RangeOutsideFor { .. } => "ranges exist to walk through values in a for loop".to_string(),
            ParseError::PositionalAfterNamed { .. } => "once one argument is named, every later one must be named too".to_string(),
            ParseError::FieldMethodClash { name, .. } => format!("'p.{}' would not say which one it means", name),
            ParseError::GuardError { .. } => return None,
            ParseError::DuplicateVariant { .. } => "each variant of an enum needs its own name".to_string(),
            ParseError::EmptyEnum { .. } => "an enum is a set of values, and an empty set has nothing to choose from".to_string(),
            ParseError::EnumValueType { .. } => "the variants of one enum share one value type".to_string(),
            ParseError::EnumValueNeeded { .. } => "only int enums are numbered automatically".to_string(),
            ParseError::EnumFields { reason, .. } => if *reason == "empty" {
                "empty parentheses name no field, and a variant with no fields is written without them".to_string()
            } else {
                "a variant's fields are its data; an explicit value would be a second, unused one".to_string()
            },
            ParseError::TypeAliasDuplicate { .. } => "each type name has one declaration per file, so the two lines would give one name two meanings".to_string(),
            ParseError::FunctionInBlock { .. } => "a function inside a block is lifted to the top of the program, so it needs a plain name that only it uses there, and nothing outside the block can reach it through a struct or an export".to_string(),
        };
        Some(text)
    }

    /// concrete ways to fix it, built from the text of this error
    pub fn help(&self) -> Vec<String> {
        match self {
            ParseError::TypeAliasDuplicate { name, .. } => vec![format!("keep one 'type {} = ...' line and remove the other", name)],
            ParseError::CurlyError { message, .. } => vec![if message.starts_with("a curly can't be the value") {
                "give the declaration one value, and put the curly in the calls that use the name".to_string()
            } else if message.starts_with("the curlies of one") {
                "give every curly of the statement the same number of elements".to_string()
            } else {
                "write the elements as plain values, without a curly inside the curly".to_string()
            }],
            ParseError::AmbiguousTuple { .. } => vec![
                "give the variadic elements different types, or put a fixed element between them".to_string(),
            ],
            ParseError::FunctionInBlock { name, problem, .. } => {
                let fix = if problem.starts_with("can't belong") {
                    format!("move '{}' out of the struct, to the top of the file as a plain function", name)
                } else if problem.starts_with("can't be") {
                    "remove 'public': it works only for functions at the top of the file".to_string()
                } else {
                    "rename one of the two functions, or remove one of them".to_string()
                };
                vec![fix]
            }
            ParseError::Unexpected { expected, found, .. } => {
                let mut out = Vec::new();
                if expected.contains("')'") {
                    out.push("close the '(' opened before this with ')'".to_string());
                } else if expected.contains("']'") {
                    out.push("close the '[' opened before this with ']'".to_string());
                } else if expected.contains("'}'") {
                    out.push("close the block opened with '{' with '}'".to_string());
                } else if expected.contains("'{'") {
                    out.push("a block must start with '{' after its header".to_string());
                } else if matches!(found, TokenKind::Ident(_)) {
                    out.push("two names side by side: check for a missing operator, comma or ')' just before it".to_string());
                }
                out
            }
            ParseError::MissingElseInIfExpr { .. } => {
                vec!["add an else branch that gives a value of the same type, for example: else { 0 }".to_string()]
            }
            ParseError::UnexpectedEof { .. } => {
                vec!["a '{', '(' or '[' was opened and never closed: look for the one that is still open".to_string()]
            }
            ParseError::ReservedName { name, .. } => {
                vec![format!("choose another name, for example: {}Value", name.trim_start_matches('@'))]
            }
            ParseError::NamespaceWithoutMember { name, .. } => {
                vec![format!("use one of its members, for example: @{}.<name>(...)", name)]
            }
            ParseError::RangeOutsideFor { .. } => vec![
                "use it in a for loop: for (i in 0..10) { ... }".to_string(),
                "or build the list with @array.range(1, 4)".to_string(),
            ],
            ParseError::PositionalAfterNamed { .. } => vec![
                "name it too, for example: f(x: 1, y: 2)".to_string(),
                "or put the positional arguments before the named ones".to_string(),
            ],
            ParseError::FieldMethodClash { name, .. } => {
                vec![format!("rename the field or the method '{}'", name)]
            }
            ParseError::GuardError { .. } => vec![],
            ParseError::DuplicateVariant { name, .. } => {
                vec![format!("remove one of the two '{}', or give the second one another name", name)]
            }
            ParseError::EmptyEnum { name, .. } => {
                vec![format!("add at least one variant, for example: enum {} {{ First }}", name)]
            }
            ParseError::EnumValueType { expected, .. } => {
                vec![format!("give it a value of type {}, like the others", expected)]
            }
            ParseError::EnumValueNeeded { .. } => {
                vec!["give it a value of the enum's type, for example: Name = \"text\"".to_string()]
            }
            ParseError::EnumFields { reason, .. } => {
                if *reason == "empty" {
                    vec!["write the field types inside, for example: Circle(float), or drop the parentheses".to_string()]
                } else {
                    vec!["remove the '= value', or remove the fields".to_string()]
                }
            }
        }
    }
}

/// a type keyword that names a type with value methods (`int`, `i8`, `u64`, `f32`...), with its
/// name and the type expression of `me`. `i64` and `f64` lex as `int` and `float`, so they are here too.
fn value_type_token(kind: Option<&TokenKind>) -> Option<(&'static str, TypeExpr)> {
    Some(match kind? {
        TokenKind::TypeInt => ("int", TypeExpr::Int),
        TokenKind::TypeFloat => ("float", TypeExpr::Float),
        TokenKind::TypeF32 => ("f32", TypeExpr::F32),
        TokenKind::TypeBool => ("bool", TypeExpr::Bool),
        TokenKind::TypeString => ("string", TypeExpr::String),
        TokenKind::TypeI8 => ("i8", TypeExpr::I8),
        TokenKind::TypeI16 => ("i16", TypeExpr::I16),
        TokenKind::TypeI32 => ("i32", TypeExpr::I32),
        TokenKind::TypeU8 => ("u8", TypeExpr::U8),
        TokenKind::TypeU16 => ("u16", TypeExpr::U16),
        TokenKind::TypeU32 => ("u32", TypeExpr::U32),
        TokenKind::TypeU64 => ("u64", TypeExpr::U64),
        _ => return None,
    })
}

/// a method or guard of a struct: for a generic struct it gets the struct's type parameters,
/// and its parameters of the struct's own type are written `Name<T, ...>`
fn generic_member(decl: Stmt, struct_name: &str, type_params: &[TypeParam]) -> Stmt {
    let mut decl = decl;
    if type_params.is_empty() {
        return decl;
    }
    if let Stmt::FunctionDecl { params, .. } = &mut decl {
        let self_ty = TypeExpr::Generic(
            struct_name.to_string(),
            type_params.iter().map(|tp| TypeExpr::Named(tp.name.clone())).collect(),
        );
        for param in params.iter_mut() {
            if param.type_ann == TypeExpr::Named(struct_name.to_string()) {
                param.type_ann = self_ty.clone();
            }
        }
    }
    decl
}
