//! spg-lsp: a Language Server Protocol server for Spaghetti, written with
//! nothing but the standard library (JSON-RPC over stdin/stdout, hand-made
//! JSON). it reuses the real front-end (lexer, parser, module resolver,
//! typechecker), so the editor shows exactly the errors `spg` would.

pub mod diag;
pub mod docs;
pub mod json;
pub mod links;
pub mod members;
pub mod namespaces;
pub mod navigate;
pub mod outline;
pub mod refs;
pub mod server;
pub mod signature;
pub mod uri;

pub use server::run_stdio;
