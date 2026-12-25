//! Curly expansion. `{a, b}` is not a value: it is a syntactic expansion that runs right after the
//! parse, before the checker. The statement that holds a curly is copied once per element, and the
//! k-th copy takes the k-th element of every curly in it (pairing by position):
//!
//! ```text
//!     print({"hi", "hello"}.toUpper())   =>  print("hi".toUpper())  print("hello".toUpper())
//!     double({42, "hi"})                 =>  double(42)  double("hi")
//!     f({1, 2}, {"a", "b"})              =>  f(1, "a")  f(2, "b")
//!     f({})                              =>  (nothing)
//! ```
//!
//! Rules this module enforces:
//! - a curly can't be the value of a `let` or `const` (it would declare the name twice);
//! - the curlies of one statement must have the same number of elements;
//! - a curly can't hold another curly;
//! - a curly in a statement that has a block in its header (`if`, `while`, `for`, `match`, ...) is
//!   left alone, and the checker refuses it: that statement is not a simple instruction.
//!
//! Every copy keeps the spans of the code the user wrote, so errors point at the curly's source.

use crate::ast::{Block, Expr, Stmt};
use crate::parser::ParseError;

type Res<T> = Result<T, ParseError>;

fn curly_error(message: String, line: usize, col: usize) -> ParseError {
    ParseError::CurlyError { message, line, col }
}

/// expands every statement list: the program's, and the blocks nested in it, in any position
pub fn expand_stmts(stmts: Vec<Stmt>) -> Res<Vec<Stmt>> {
    let mut out = Vec::new();
    for mut stmt in stmts {
        if matches!(stmt, Stmt::Empty { .. }) {
            continue;
        }
        expand_nested(&mut stmt)?;
        out.extend(expand_instruction(stmt)?);
    }
    Ok(out)
}

/// the statements that take a curly as a whole: a call, an assignment, a return or a throw.
/// declarations are simple too, but they are refused below
fn is_simple(stmt: &Stmt) -> bool {
    matches!(
        stmt,
        Stmt::Let { .. }
            | Stmt::Const { .. }
            | Stmt::Assign { .. }
            | Stmt::IndexAssign { .. }
            | Stmt::IndexCompoundAssign { .. }
            | Stmt::FieldAssign { .. }
            | Stmt::FieldCompoundAssign { .. }
            | Stmt::ExprStmt(_)
            | Stmt::Return { .. }
            | Stmt::Throw { .. }
    )
}

fn expand_instruction(stmt: Stmt) -> Res<Vec<Stmt>> {
    if !is_simple(&stmt) {
        return Ok(vec![stmt]);
    }
    let mut stmt = stmt;
    let mut found: Vec<(usize, usize, usize)> = Vec::new();
    let mut declaration = false;
    for expr in own_exprs_mut(&mut stmt) {
        collect(expr, &mut found)?;
    }
    if found.is_empty() {
        return Ok(vec![stmt]);
    }
    if let Stmt::Let { .. } | Stmt::Const { .. } = stmt {
        declaration = true;
    }
    if declaration {
        let (_, line, col) = found[0];
        return Err(curly_error(
            "a curly can't be the value of a `let` or `const`: a declaration takes one value".to_string(),
            line,
            col,
        ));
    }
    let size = found[0].0;
    if let Some(other) = found.iter().find(|(n, _, _)| *n != size) {
        let (n, line, col) = *other;
        return Err(curly_error(
            format!("the curlies of one statement must have the same size, found {} and {}", size, n),
            line,
            col,
        ));
    }
    let mut copies = Vec::with_capacity(size);
    for i in 0..size {
        let mut copy = stmt.clone();
        for expr in own_exprs_mut(&mut copy) {
            substitute(expr, i);
        }
        copies.push(copy);
    }
    Ok(copies)
}

/// the expansions inside a statement's own blocks and inside lambdas and `if` expressions of its
/// expressions: those are statement lists of their own, expanded first
fn expand_nested(stmt: &mut Stmt) -> Res<()> {
    for expr in own_exprs_mut(stmt) {
        expand_expr_blocks(expr)?;
    }
    for block in blocks_mut(stmt) {
        let stmts = std::mem::take(&mut block.stmts);
        block.stmts = expand_stmts(stmts)?;
    }
    Ok(())
}

fn expand_expr_blocks(expr: &mut Expr) -> Res<()> {
    match expr {
        Expr::Lambda { body, .. } => {
            let stmts = std::mem::take(&mut body.stmts);
            body.stmts = expand_stmts(stmts)?;
        }
        Expr::IfExpr { then_branch, else_branch, .. } => {
            let stmts = std::mem::take(&mut then_branch.stmts);
            then_branch.stmts = expand_stmts(stmts)?;
            let stmts = std::mem::take(&mut else_branch.stmts);
            else_branch.stmts = expand_stmts(stmts)?;
        }
        _ => {}
    }
    for child in children_mut(expr) {
        expand_expr_blocks(child)?;
    }
    Ok(())
}

/// records (size, line, col) of every curly in `expr`, outermost first, and refuses curlies that
/// hold other curlies. lambda bodies are not entered: they are statement lists of their own
fn collect(expr: &mut Expr, found: &mut Vec<(usize, usize, usize)>) -> Res<()> {
    if let Expr::Curly(items, pos) = expr {
        if items.iter_mut().any(|item| holds_curly(item)) {
            return Err(curly_error(
                "a curly can't hold another curly: its elements are values".to_string(),
                pos.line,
                pos.col,
            ));
        }
        found.push((items.len(), pos.line, pos.col));
        return Ok(());
    }
    for child in children_mut(expr) {
        collect(child, found)?;
    }
    Ok(())
}

fn holds_curly(expr: &mut Expr) -> bool {
    if matches!(expr, Expr::Curly(..)) {
        return true;
    }
    children_mut(expr).into_iter().any(holds_curly)
}

/// replaces every curly of `expr` with its element `i`
fn substitute(expr: &mut Expr, i: usize) {
    if let Expr::Curly(items, _) = expr {
        let value = items[i].clone();
        *expr = value;
        return;
    }
    for child in children_mut(expr) {
        substitute(child, i);
    }
}

/// the expressions a statement holds directly (not inside its blocks)
fn own_exprs_mut(stmt: &mut Stmt) -> Vec<&mut Expr> {
    match stmt {
        Stmt::Let { value, .. } | Stmt::Const { value, .. } => vec![value],
        Stmt::Match { subject, arms, .. } => {
            let mut out = vec![subject];
            for arm in arms.iter_mut() {
                out.extend(arm.values.iter_mut());
            }
            out
        }
        Stmt::IfStmt { cond, .. } | Stmt::While { cond, .. } | Stmt::DoWhile { cond, .. } => vec![cond],
        Stmt::ForIn { iterable, .. } => vec![iterable],
        Stmt::ForRange { start, end, step, .. } => {
            let mut out = vec![start, end];
            if let Some(step) = step {
                out.push(step);
            }
            out
        }
        Stmt::Return { value, .. } => value.iter_mut().collect(),
        Stmt::Throw { value, .. } => vec![value],
        Stmt::Assign { value, .. } => vec![value],
        Stmt::IndexAssign { array, index, value, .. } | Stmt::IndexCompoundAssign { array, index, value, .. } => {
            vec![array, index, value]
        }
        Stmt::FieldAssign { object, value, .. } | Stmt::FieldCompoundAssign { object, value, .. } => {
            vec![object, value]
        }
        Stmt::ExprStmt(expr) => vec![expr],
        Stmt::Break { .. }
        | Stmt::Continue { .. }
        | Stmt::Try { .. }
        | Stmt::FunctionDecl { .. }
        | Stmt::StructDecl { .. }
        | Stmt::EnumDecl { .. }
        | Stmt::Use { .. }
        | Stmt::Attach { .. }
        | Stmt::ReExport { .. }
        | Stmt::Empty { .. } => vec![],
    }
}

/// the blocks a statement owns: its bodies, branches and arms
fn blocks_mut(stmt: &mut Stmt) -> Vec<&mut Block> {
    match stmt {
        Stmt::FunctionDecl { body, .. }
        | Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::ForIn { body, .. }
        | Stmt::ForRange { body, .. } => vec![body],
        Stmt::IfStmt { then_branch, else_branch, .. } => {
            let mut out = vec![then_branch];
            if let Some(block) = else_branch {
                out.push(block);
            }
            out
        }
        Stmt::Match { arms, else_branch, .. } => {
            let mut out: Vec<&mut Block> = arms.iter_mut().map(|arm| &mut arm.body).collect();
            if let Some(block) = else_branch {
                out.push(block);
            }
            out
        }
        Stmt::Try { try_block, catch_block, .. } => vec![try_block, catch_block],
        Stmt::Let { .. }
        | Stmt::Const { .. }
        | Stmt::Break { .. }
        | Stmt::Continue { .. }
        | Stmt::Return { .. }
        | Stmt::Throw { .. }
        | Stmt::StructDecl { .. }
        | Stmt::EnumDecl { .. }
        | Stmt::Use { .. }
        | Stmt::Attach { .. }
        | Stmt::ReExport { .. }
        | Stmt::Assign { .. }
        | Stmt::IndexAssign { .. }
        | Stmt::IndexCompoundAssign { .. }
        | Stmt::FieldAssign { .. }
        | Stmt::FieldCompoundAssign { .. }
        | Stmt::ExprStmt(_)
        | Stmt::Empty { .. } => vec![],
    }
}

/// the direct sub-expressions of an expression. blocks (lambda bodies, `if` expression branches)
/// are not sub-expressions: they are statement lists, handled by `expand_expr_blocks`
fn children_mut(expr: &mut Expr) -> Vec<&mut Expr> {
    match expr {
        Expr::ArrayLit(items, _) | Expr::Tuple(items, _) | Expr::Curly(items, _) => items.iter_mut().collect(),
        Expr::MapLit(pairs, _) => pairs.iter_mut().flat_map(|(k, v)| [k, v]).collect(),
        Expr::Binary { left, right, .. } => vec![left.as_mut(), right.as_mut()],
        Expr::Unary { expr, .. } => vec![expr.as_mut()],
        Expr::IncDec { target, .. } => vec![target.as_mut()],
        Expr::Call { callee, args, .. } => {
            let mut out = vec![callee.as_mut()];
            out.extend(args.iter_mut());
            out
        }
        Expr::NamedArg { value, .. } => vec![value.as_mut()],
        Expr::Index { array, index, .. } => vec![array.as_mut(), index.as_mut()],
        Expr::StructLit { fields, .. } => fields.iter_mut().map(|(_, value)| value).collect(),
        Expr::Field { object, .. } | Expr::Element { object, .. } | Expr::Slice { object, .. } => {
            vec![object.as_mut()]
        }
        Expr::IfExpr { cond, .. } => vec![cond.as_mut()],
        Expr::TypeApp { callee, .. } => vec![callee.as_mut()],
        Expr::IntLit(..)
        | Expr::UIntLit(..)
        | Expr::FloatLit(..)
        | Expr::StringLit(..)
        | Expr::BoolLit(..)
        | Expr::NoneLit(..)
        | Expr::Ident(..)
        | Expr::TypeProp { .. }
        | Expr::Lambda { .. } => vec![],
    }
}
