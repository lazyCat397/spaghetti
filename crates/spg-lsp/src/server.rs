//! the LSP loop: framing (`Content-Length`), dispatch, open-buffer
//! bookkeeping, diagnostics publishing and completion. the whole circus.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::path::PathBuf;

use crate::diag::{self, Diag};
use crate::json::Json;
use crate::uri;

/// speaks LSP over the process's stdin/stdout. returns the exit code the
/// process should use (0 after a clean `shutdown` + `exit`).
pub fn run_stdio() -> i32 {
    // BufReader<Stdin> is Send, so the reader thread can own it (StdinLock is not)
    run(BufReader::new(io::stdin()), io::stdout().lock())
}

/// the loop. a reader thread takes messages off the pipe as they arrive, so the server knows when the
/// editor has nothing more queued. analysis (`refresh_all`) runs only then: a burst of keystrokes costs
/// one analysis, not one per key, and the diagnostics are always for the latest text.
pub fn run<R: BufRead + Send + 'static, W: Write>(input: R, out: W) -> i32 {
    // `Some(text)` is a message; `None` is the end of the stream
    let (tx, rx) = mpsc::channel::<Option<String>>();
    thread::spawn(move || {
        let mut input = input;
        loop {
            match read_message(&mut input) {
                Ok(Some(text)) => {
                    if tx.send(Some(text)).is_err() {
                        return;
                    }
                }
                Ok(None) | Err(_) => {
                    let _ = tx.send(None);
                    return;
                }
            }
        }
    });
    let mut server = Server::new(out);
    loop {
        let next = match rx.try_recv() {
            Ok(next) => next,
            Err(TryRecvError::Empty) => {
                // the editor has caught up: analyse the latest text once, then wait for more
                server.flush_dirty();
                rx.recv().unwrap_or(None)
            }
            Err(TryRecvError::Disconnected) => None,
        };
        let Some(text) = next else {
            // stream closed. clean only if the client asked for shutdown first
            server.flush_dirty();
            return if server.shutdown { 0 } else { 1 };
        };
        match Json::parse(&text) {
            Ok(msg) => {
                if let Some(code) = server.handle(&msg) {
                    return code;
                }
            }
            Err(e) => server.send_error(Json::Null, -32700, &format!("parse error: {}", e)),
        }
    }
}

fn read_message<R: BufRead>(r: &mut R) -> io::Result<Option<String>> {
    let mut len: Option<usize> = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let t = line.trim_end_matches(&['\r', '\n'][..]);
        if t.is_empty() {
            if len.is_some() {
                break;
            }
            continue;
        }
        if let Some((k, v)) = t.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().ok();
            }
        }
    }
    let mut buf = vec![0u8; len.unwrap_or(0)];
    r.read_exact(&mut buf)?;
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

/// the key a document is known by (the overlay, the diagnostics, the module resolver). a file that exists is
/// canonicalized as always. a file that is not saved yet has no canonical path of its own: it keeps the canonical
/// folder it would be in, and its name. nothing is created on disk, and a folder that doesn't exist gives no key
fn doc_path(file: &std::path::Path) -> Option<PathBuf> {
    if let Ok(found) = spg_modules::canon(file) {
        return Some(found);
    }
    let name = file.file_name()?;
    let folder = spg_modules::canon(file.parent()?).ok()?;
    Some(folder.join(name))
}

struct Doc {
    /// canonical path. None for documents that aren't files on disk
    path: Option<PathBuf>,
    text: String,
    version: i64,
}

/// the functions a native binary declares, as completion items: the name and the signature the
/// checker uses. `names` limits them to the ones the `use` asked for
fn native_alias_members(path: &std::path::Path, names: Option<&[String]>) -> Vec<Json> {
    let Ok((_, library)) = spg_modules::native::open_cached(path) else {
        return Vec::new();
    };
    library
        .manifest
        .functions
        .iter()
        .filter(|f| names.map_or(true, |ns| ns.contains(&f.name)))
        .map(|f| {
            let mut item = vec![
                ("label", Json::Str(f.name.clone())),
                ("kind", Json::int(3)),
                ("detail", Json::Str(spg_modules::native::display(f))),
            ];
            if let Some(doc) = &f.doc {
                item.push(("documentation", Json::Str(doc.clone())));
            }
            Json::obj(item)
        })
        .collect()
}

/// the `alias.name` word under the cursor, read from the text of its line: (alias, name)
fn native_member_under(text: &str, pos: (usize, usize)) -> Option<(String, String)> {
    let line = text.lines().nth(pos.0)?;
    let chars: Vec<char> = line.chars().collect();
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let col = pos.1.min(chars.len());
    let mut start = col;
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = col;
    while end < chars.len() && is_word(chars[end]) {
        end += 1;
    }
    if start == end || start == 0 || chars[start - 1] != '.' {
        return None;
    }
    let name: String = chars[start..end].iter().collect();
    let alias_end = start - 1;
    let mut alias_start = alias_end;
    while alias_start > 0 && is_word(chars[alias_start - 1]) {
        alias_start -= 1;
    }
    if alias_start == alias_end {
        return None;
    }
    Some((chars[alias_start..alias_end].iter().collect(), name))
}

/// the call `alias.name(` the cursor is inside, on its line: (alias, name, index of the active argument)
fn native_call_around(text: &str, pos: (usize, usize)) -> Option<(String, String, usize)> {
    let line = text.lines().nth(pos.0)?;
    let chars: Vec<char> = line.chars().collect();
    let cursor = pos.1.min(chars.len());
    let mut depth = 0i32;
    let mut commas = 0usize;
    let mut open = None;
    for i in (0..cursor).rev() {
        match chars[i] {
            ')' => depth += 1,
            '(' if depth == 0 => {
                open = Some(i);
                break;
            }
            '(' => depth -= 1,
            ',' if depth == 0 => commas += 1,
            _ => {}
        }
    }
    let open = open?;
    let (alias, name) = native_member_under(text, (pos.0, open))?;
    Some((alias, name, commas))
}

/// the function's documentation in markdown: its signature as code, then its `///` text
/// a function of an attached library (`attach #ps`, then `ps.run(`), from the library's own registry.
/// None unless the document attaches that library by name
fn attached_function(text: &str, alias: &str, name: &str) -> Option<&'static spg_libs::NativeFn> {
    let needle = format!("attach #{}", alias);
    let attached = text.match_indices(&needle).any(|(i, _)| {
        text[i + needle.len()..]
            .chars()
            .next()
            .map_or(true, |c| !(c.is_ascii_alphanumeric() || c == '_'))
    });
    if !attached {
        return None;
    }
    spg_libs::module(alias)?.functions.iter().find(|f| f.name == name)
}

/// the parameter types of a registry signature: `(string, map<string, int>) -> bool` gives
/// `string` and `map<string, int>`. commas inside `<>` or `()` do not split
fn attached_params(sig: &str) -> Vec<String> {
    let inner = match sig.strip_prefix('(').and_then(|s| s.split(") ->").next()) {
        Some(inner) => inner,
        None => return Vec::new(),
    };
    if inner.trim().is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in inner.chars() {
        match c {
            '<' | '(' => depth += 1,
            '>' | ')' => depth -= 1,
            _ => {}
        }
        if c == ',' && depth == 0 {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    out.push(cur.trim().to_string());
    out
}

fn native_function_markdown(function: &spg_modules::native::NativeFunction) -> String {
    let mut md = format!("```spg\n{}\n```", spg_modules::native::display(function));
    if let Some(doc) = &function.doc {
        md.push_str("\n\n");
        md.push_str(doc);
    }
    md
}

struct Server<W: Write> {
    out: W,
    /// an edit arrived that has not been analysed yet (see `flush_dirty`)
    dirty: bool,
    docs: HashMap<String, Doc>,
    /// unsaved text by canonical path, handed to the module resolver
    overlay: HashMap<PathBuf, String>,
    /// text of the module files read from disk, with the modification time they were read at. completion
    /// asks for the same modules on every keystroke (`alias.`, `cmp.`), so they are read once per change
    disk_cache: std::cell::RefCell<HashMap<PathBuf, (std::time::SystemTime, String)>>,
    /// the project folder (from `rootUri`): its .spg files are part of the program's names
    root: Option<PathBuf>,
    shutdown: bool,
}

// `#> name` directives: (name, text inserted, one-line help). a test keeps it in
// step with `spg_lexer::DIRECTIVES`
const DIRECTIVE_DOCS: &[(&str, &str, &str)] = &[
    ("timeout", "timeout ", "#> timeout <ms>: stops the program after <ms> milliseconds (exit code 124)"),
    ("strict", "strict", "#> strict: int overflow, hidden names and unreachable code become errors"),
    ("safe-party", "safe-party", "#> safe-party: ps.run and cmd.run are off (cmd.exists still works); ps.runFile only takes a .ps1 inside the script's folder (no absolute paths, no ..)"),
    ("no-jit", "no-jit", "#> no-jit: run this file in the VM only, without the native code"),
    ("stack", "stack ", "#> stack <n>: how many nested calls the program may make, from 1 to 100000"),
    ("seed", "seed ", "#> seed <n>: the random numbers start from this seed, so the runs repeat"),
];

impl<W: Write> Server<W> {
    fn new(out: W) -> Self {
        Server {
            out,
            dirty: false,
            docs: HashMap::new(),
            overlay: HashMap::new(),
            disk_cache: std::cell::RefCell::new(HashMap::new()),
            root: None,
            shutdown: false,
        }
    }

    // ---------- output (the writing part) ----------

    fn send(&mut self, body: &Json) {
        let s = body.to_string();
        let _ = write!(self.out, "Content-Length: {}\r\n\r\n{}", s.len(), s);
        let _ = self.out.flush();
    }

    fn reply(&mut self, id: Option<Json>, result: Json) {
        if let Some(id) = id {
            self.send(&Json::obj(vec![("jsonrpc", Json::str("2.0")), ("id", id), ("result", result)]));
        }
    }

    fn send_error(&mut self, id: Json, code: i64, message: &str) {
        self.send(&Json::obj(vec![
            ("jsonrpc", Json::str("2.0")),
            ("id", id),
            ("error", Json::obj(vec![("code", Json::int(code)), ("message", Json::str(message))])),
        ]));
    }

    fn notify(&mut self, method: &str, params: Json) {
        self.send(&Json::obj(vec![
            ("jsonrpc", Json::str("2.0")),
            ("method", Json::str(method)),
            ("params", params),
        ]));
    }

    // ---------- dispatch (the switchboard) ----------

    /// `Some(code)` means: exit the process with that code now.
    fn handle(&mut self, msg: &Json) -> Option<i32> {
        // a message without `method` is a response to us. nothing to do
        let method = msg.get("method")?.as_str()?.to_string();
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Json::Null);
        // typing only marks the document dirty. any other notification (open, save, close, ...) and
        // `shutdown` need the diagnostics up to date first. reads (completion, hover) use the current text
        let is_notification = id.is_none();
        if self.dirty && method != "textDocument/didChange" && (is_notification || method == "shutdown") {
            self.flush_dirty();
        }

        match method.as_str() {
            "initialize" => {
                // the project folder: every .spg under it counts for references, rename and the outline search
                self.root = params
                    .get("rootUri")
                    .and_then(Json::as_str)
                    .and_then(crate::uri::uri_to_path)
                    .or_else(|| {
                        params
                            .get("workspaceFolders")
                            .and_then(Json::as_array)
                            .and_then(|f| f.first())
                            .and_then(|f| f.get("uri"))
                            .and_then(Json::as_str)
                            .and_then(crate::uri::uri_to_path)
                    });
                let caps = Json::obj(vec![
                    (
                        "textDocumentSync",
                        Json::obj(vec![
                            ("openClose", Json::Bool(true)),
                            ("change", Json::int(1)), // full document on every change
                            ("save", Json::obj(vec![("includeText", Json::Bool(false))])),
                        ]),
                    ),
                    ("completionProvider", Json::obj(vec![("resolveProvider", Json::Bool(false)), ("triggerCharacters", Json::Arr(vec![Json::str("."), Json::str("@"), Json::str(":")]))])),
                    ("hoverProvider", Json::Bool(true)),
                    ("documentFormattingProvider", Json::Bool(true)),
                    ("definitionProvider", Json::Bool(true)),
                    ("documentSymbolProvider", Json::Bool(true)),
                    ("documentHighlightProvider", Json::Bool(true)),
                    ("foldingRangeProvider", Json::Bool(true)),
                    ("workspaceSymbolProvider", Json::Bool(true)),
                    ("inlayHintProvider", Json::Bool(true)),
                    ("referencesProvider", Json::Bool(true)),
                    ("renameProvider", Json::obj(vec![("prepareProvider", Json::Bool(true))])),
                    ("codeActionProvider", Json::Bool(true)),
                    ("documentLinkProvider", Json::obj(vec![("resolveProvider", Json::Bool(false))])),
                    ("selectionRangeProvider", Json::Bool(true)),
                    ("typeDefinitionProvider", Json::Bool(true)),
                    ("signatureHelpProvider", Json::obj(vec![("triggerCharacters", Json::Arr(vec![Json::str("("), Json::str(",")]))])),
                ]);
                self.reply(
                    id,
                    Json::obj(vec![
                        ("capabilities", caps),
                        (
                            "serverInfo",
                            Json::obj(vec![
                                ("name", Json::str("spg")),
                                ("version", Json::str(env!("CARGO_PKG_VERSION"))),
                            ]),
                        ),
                    ]),
                );
            }
            "shutdown" => {
                self.shutdown = true;
                self.reply(id, Json::Null);
            }
            "exit" => return Some(if self.shutdown { 0 } else { 1 }),
            "textDocument/didOpen" => {
                if let Some(td) = params.get("textDocument") {
                    let uri = td.get("uri").and_then(Json::as_str).unwrap_or("").to_string();
                    let text = td.get("text").and_then(Json::as_str).unwrap_or("").to_string();
                    let version = td.get("version").and_then(Json::as_f64).unwrap_or(0.0) as i64;
                    self.set_doc(uri, text, version);
                    self.refresh_all();
                }
            }
            "textDocument/didChange" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str);
                let version = params
                    .get("textDocument")
                    .and_then(|t| t.get("version"))
                    .and_then(Json::as_f64)
                    .unwrap_or(0.0) as i64;
                let text = params
                    .get("contentChanges")
                    .and_then(Json::as_array)
                    .and_then(|a| a.last())
                    .and_then(|c| c.get("text"))
                    .and_then(Json::as_str);
                if let (Some(uri), Some(text)) = (uri, text) {
                    // no analysis here: the document is marked dirty, and `run` analyses the latest text
                    // when the queue is empty (or before the next notification that needs diagnostics)
                    self.set_doc(uri.to_string(), text.to_string(), version);
                    self.dirty = true;
                }
            }
            "textDocument/didSave" => self.refresh_all(),
            "textDocument/didClose" => {
                if let Some(uri) = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str) {
                    if let Some(doc) = self.docs.remove(uri) {
                        if let Some(p) = doc.path {
                            self.overlay.remove(&p);
                        }
                    }
                    // clear what we showed for it
                    self.notify(
                        "textDocument/publishDiagnostics",
                        Json::obj(vec![("uri", Json::str(uri)), ("diagnostics", Json::Arr(vec![]))]),
                    );
                    self.refresh_all();
                }
            }
            "textDocument/formatting" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                // no edits when the file can't be formatted safely (see `spg_fmt::check`)
                let result = self.formatting(uri).unwrap_or_else(|| Json::Arr(Vec::new()));
                self.reply(id, result);
            }
            "textDocument/documentSymbol" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let result = self
                    .lex_doc(uri)
                    .map(|(tokens, text)| crate::outline::document_symbols(&tokens, &text))
                    .unwrap_or_else(|| Json::Arr(Vec::new()));
                self.reply(id, result);
            }
            "textDocument/foldingRange" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let result = self
                    .lex_doc(uri)
                    .map(|(tokens, _)| crate::outline::folding_ranges(&tokens))
                    .unwrap_or_else(|| Json::Arr(Vec::new()));
                self.reply(id, result);
            }
            "textDocument/documentHighlight" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let cursor = params.get("position").and_then(|p| {
                    let line = p.get("line").and_then(Json::as_f64)? as usize;
                    let col = p.get("character").and_then(Json::as_f64)? as usize;
                    Some((line, col))
                });
                let result = self
                    .lex_doc(uri)
                    .and_then(|(tokens, text)| {
                        let (line, col) = cursor?;
                        let at = crate::navigate::word_at(&tokens, line, col)?;
                        Some(crate::outline::highlights(&tokens, &text, at))
                    })
                    .unwrap_or_else(|| Json::Arr(Vec::new()));
                self.reply(id, result);
            }
            "textDocument/inlayHint" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                // the visible range: only the hints on these lines are worth computing
                let line_of = |key: &str| params.get("range").and_then(|r| r.get(key)).and_then(|p| p.get("line")).and_then(Json::as_f64).map(|n| n as usize);
                let from = line_of("start").unwrap_or(0);
                let to = line_of("end").unwrap_or(usize::MAX);
                let result = self
                    .lex_doc(uri)
                    .map(|(tokens, text)| crate::outline::inlay_hints(&tokens, &text, from, to))
                    .unwrap_or_else(|| Json::Arr(Vec::new()));
                self.reply(id, result);
            }
            "textDocument/references" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let cursor = params.get("position").and_then(|p| {
                    let line = p.get("line").and_then(Json::as_f64)? as usize;
                    let col = p.get("character").and_then(Json::as_f64)? as usize;
                    Some((line, col))
                });
                let include = matches!(params.get("context").and_then(|c| c.get("includeDeclaration")), Some(Json::Bool(true)));
                let result = self.references(uri, cursor, include);
                self.reply(id, result);
            }
            "textDocument/prepareRename" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let cursor = params.get("position").and_then(|p| {
                    let line = p.get("line").and_then(Json::as_f64)? as usize;
                    let col = p.get("character").and_then(Json::as_f64)? as usize;
                    Some((line, col))
                });
                let result = self.prepare_rename(uri, cursor).unwrap_or(Json::Null);
                self.reply(id, result);
            }
            "textDocument/rename" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let cursor = params.get("position").and_then(|p| {
                    let line = p.get("line").and_then(Json::as_f64)? as usize;
                    let col = p.get("character").and_then(Json::as_f64)? as usize;
                    Some((line, col))
                });
                let new_name = params.get("newName").and_then(Json::as_str).unwrap_or("").to_string();
                match self.rename(uri, cursor, &new_name) {
                    Ok(edit) => self.reply(id, edit),
                    // InvalidParams (-32602): the request can't be done, and the message says why
                    Err(message) => {
                        if let Some(id) = id {
                            self.send_error(id, -32602, &message);
                        }
                    }
                }
            }
            "textDocument/documentLink" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                // a link is relative to the file it sits in, so an unsaved document has none
                let dir = self.docs.get(uri).and_then(|d| d.path.as_ref()).and_then(|p| p.parent()).map(|p| p.to_path_buf());
                let result = match (self.lex_doc(uri), dir) {
                    (Some((tokens, text)), Some(dir)) => crate::links::document_links(&tokens, &text, &dir),
                    _ => Json::Arr(Vec::new()),
                };
                self.reply(id, result);
            }
            "textDocument/selectionRange" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let positions = params.get("positions").and_then(Json::as_array).cloned().unwrap_or_default();
                let doc = self.lex_doc(uri);
                let answers: Vec<Json> = positions
                    .iter()
                    .map(|p| {
                        let line = p.get("line").and_then(Json::as_f64).unwrap_or(0.0) as usize;
                        let ch = p.get("character").and_then(Json::as_f64).unwrap_or(0.0) as usize;
                        match &doc {
                            Some((tokens, text)) => crate::links::selection_range(tokens, text, line, ch),
                            None => crate::links::selection_range(&[], "", line, ch),
                        }
                    })
                    .collect();
                self.reply(id, Json::Arr(answers));
            }
            "textDocument/typeDefinition" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let cursor = params.get("position").and_then(|p| {
                    let line = p.get("line").and_then(Json::as_f64)? as usize;
                    let col = p.get("character").and_then(Json::as_f64)? as usize;
                    Some((line, col))
                });
                let result = self.type_definition(uri, cursor).unwrap_or(Json::Null);
                self.reply(id, result);
            }
            "textDocument/codeAction" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let result = Json::Arr(self.quick_fixes(uri, &params));
                self.reply(id, result);
            }
            "workspace/symbol" => {
                let query = params.get("query").and_then(Json::as_str).unwrap_or("");
                // the whole project: the open documents and every .spg of the root folder
                let mut all = Vec::new();
                for (uri, tokens, text) in self.name_scope("") {
                    all.extend(crate::outline::workspace_symbols(&tokens, &text, &uri, query));
                }
                self.reply(id, Json::Arr(all));
            }
            "textDocument/hover" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let cursor = params.get("position").and_then(|p| {
                    let line = p.get("line").and_then(Json::as_f64)? as usize;
                    let col = p.get("character").and_then(Json::as_f64)? as usize;
                    Some((line, col))
                });
                let result = self.hover(uri, cursor).unwrap_or(Json::Null);
                self.reply(id, result);
            }
            "textDocument/definition" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let cursor = params.get("position").and_then(|p| {
                    let line = p.get("line").and_then(Json::as_f64)? as usize;
                    let col = p.get("character").and_then(Json::as_f64)? as usize;
                    Some((line, col))
                });
                let result = self.definition(uri, cursor).unwrap_or(Json::Null);
                self.reply(id, result);
            }
            "textDocument/signatureHelp" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let cursor = params.get("position").and_then(|p| {
                    let line = p.get("line").and_then(Json::as_f64)? as usize;
                    let col = p.get("character").and_then(Json::as_f64)? as usize;
                    Some((line, col))
                });
                let result = self.signature_help(uri, cursor).unwrap_or(Json::Null);
                self.reply(id, result);
            }
            "textDocument/completion" => {
                let uri = params.get("textDocument").and_then(|t| t.get("uri")).and_then(Json::as_str).unwrap_or("");
                let cursor = params.get("position").and_then(|p| {
                    let line = p.get("line").and_then(Json::as_f64)? as usize;
                    let col = p.get("character").and_then(Json::as_f64)? as usize;
                    Some((line, col))
                });
                // `:` also opens completion, but only `int::` uses it: a lone `:` (struct field, map entry) offers nothing
                let by_colon = params.get("context").and_then(|c| c.get("triggerCharacter")).and_then(Json::as_str) == Some(":");
                // `let x: ` is the other place a colon opens the list: a type name
                let colon_opens = matches!(self.dot_context(uri, cursor), DotContext::TypeProp(_))
                    || self.type_completion(uri, cursor).is_some();
                let items = if by_colon && !colon_opens {
                    Vec::new()
                } else {
                    self.completion(uri, cursor)
                };
                self.reply(id, Json::Arr(items));
            }
            _ => {
                // unknown REQUEST -> tell the client. unknown notification -> ignore
                if let Some(id) = id {
                    self.send_error(id, -32601, &format!("method not found: {}", method));
                }
            }
        }
        None
    }

    // ---------- documents (the paperwork) ----------

    fn set_doc(&mut self, uri: String, text: String, version: i64) {
        let path = uri::uri_to_path(&uri).and_then(|p| doc_path(&p));
        if let Some(p) = &path {
            self.overlay.insert(p.clone(), text.clone());
        }
        self.docs.insert(uri, Doc { path, text, version });
    }

    /// re-analyses every open document. one file's edit can break (or fix)
    /// another that imports it. domino effect.
    fn refresh_all(&mut self) {
        self.dirty = false;
        let mut uris: Vec<String> = self.docs.keys().cloned().collect();
        uris.sort();
        for u in uris {
            self.publish(&u);
        }
    }

    /// analyses once if any edit is waiting. called when the editor has nothing more queued
    fn flush_dirty(&mut self) {
        if self.dirty {
            self.refresh_all();
        }
    }

    fn publish(&mut self, uri: &str) {
        let Some(doc) = self.docs.get(uri) else { return };
        let version = doc.version;
        let items: Vec<Json> = match &doc.path {
            None => Vec::new(),
            // `// [ShowErrors-Off]` on its own line: the editor stops drawing
            // error squiggles for this file. editor-only; `spg run`/`check`
            // still report everything. for sketching code that is wrong on purpose.
            Some(_) if hides_errors(&doc.text) => Vec::new(),
            Some(path) => {
                let diags = diag::analyze(path, &self.overlay);
                diags.iter().map(|d| self.to_lsp(d, path, &doc.text)).collect()
            }
        };
        self.notify(
            "textDocument/publishDiagnostics",
            Json::obj(vec![
                ("uri", Json::str(uri)),
                ("version", Json::int(version)),
                ("diagnostics", Json::Arr(items)),
            ]),
        );
    }

    fn to_lsp(&self, d: &Diag, doc_path: &PathBuf, doc_text: &str) -> Json {
        let (line0, start, end, message);
        if &d.file == doc_path {
            line0 = d.line.saturating_sub(1);
            let line_text = doc_text.lines().nth(line0).unwrap_or("");
            // a span longer than the word (`"dois"` in a call, a whole expression) is underlined whole
            let (s, e) = if d.len > 1 {
                diag::utf16_span(line_text, d.col, d.len)
            } else {
                diag::utf16_range(line_text, d.col)
            };
            start = s;
            end = e;
            message = d.message.clone();
        } else {
            // the error lives in ANOTHER file this one imports. pin it to
            // the top of this file, and say where it really is
            line0 = 0;
            start = 0;
            end = 1;
            message = format!("in {}:{}:{}: {}", d.file.display(), d.line, d.col, d.message);
        }
        let pos = |l: usize, c: usize| Json::obj(vec![("line", Json::int(l as i64)), ("character", Json::int(c as i64))]);
        Json::obj(vec![
            ("range", Json::obj(vec![("start", pos(line0, start)), ("end", pos(line0, end))])),
            ("severity", Json::int(1)),
            ("source", Json::str("spg")),
            ("message", Json::Str(message)),
        ])
    }

    // ---------- completion (guessing, but politely) ----------

    /// `attach #` / `attach #ht`: the names of the standard libraries. the native ones (from the
    /// registry) and every `.spg` in the stdlib folder
    fn std_lib_completion(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<Vec<Json>> {
        let before = self.line_before_cursor(uri, pos)?;
        let rest = before.trim_start().strip_prefix("attach")?;
        // `attach #` and `attach#` both work; `installer#` is another word
        if rest.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            return None;
        }
        let partial = rest.trim_start().strip_prefix('#')?;
        if !partial.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        let item = |label: &str, detail: &str| {
            Json::obj(vec![("label", Json::str(label)), ("kind", Json::int(9)), ("detail", Json::Str(detail.to_string()))])
        };
        let mut items: Vec<Json> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for m in spg_libs::modules().iter().filter(|m| m.kind == spg_libs::Kind::Attach) {
            if seen.insert(m.name.to_string()) {
                items.push(item(m.name, m.doc));
            }
        }
        if let Some(dir) = spg_modules::std_dir() {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.path().file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|_| e.path().extension().is_some_and(|x| x == "spg")))
                .collect();
            names.sort();
            for name in names {
                if seen.insert(name.clone()) {
                    items.push(item(&name, "standard library"));
                }
            }
        }
        Some(items)
    }

    /// text of the cursor's line before the cursor (LSP columns are UTF-16
    /// units. identifiers here are ASCII, so a char-based prefix is exact for
    /// everything that matters. (the rest is noise.)
    fn line_before_cursor(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<String> {
        let (line, col) = pos?;
        let doc = self.docs.get(uri)?;
        // `split('\n')`, not `lines()`: the empty last line (the cursor right after
        // a final newline, e.g. after pressing Enter) must exist too
        let text_line = doc.text.split('\n').nth(line)?;
        Some(text_line.trim_end_matches('\r').chars().take(col).collect())
    }

    /// what the cursor is right after: `@ns.` / `@ns.partial` (a builtin
    /// namespace), `@` / `@partial` (a namespace name being typed), any other
    /// `.` (struct field, float literal, text inside a string...), or nothing
    /// special
    fn dot_context(&self, uri: &str, pos: Option<(usize, usize)>) -> DotContext {
        let before = match self.line_before_cursor(uri, pos) {
            Some(b) => b,
            None => return DotContext::None,
        };
        let word_free = before.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
        // `@` or `@par`: the namespace name itself is being typed
        if word_free.ends_with('@') {
            return DotContext::NamespaceName;
        }
        // `int::` / `float::`: the name before `::` is the type whose property is picked
        if let Some(head) = word_free.strip_suffix("::") {
            let ty: String = head
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            return DotContext::TypeProp(ty);
        }
        // `int::methods.`: the member after `methods` is `add`, which declares a value method
        if let Some(head) = word_free.strip_suffix('.').and_then(|b| b.strip_suffix("::methods")) {
            let ty: String = head
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            return DotContext::TypeMethods(ty);
        }
        let before = match word_free.strip_suffix('.') {
            Some(b) => b,
            None => return DotContext::None,
        };
        let ns: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        // a namespace is `@` + name: `p.math.` (a struct field) and a plain
        // `math.` (an ordinary variable) are never one
        let head = &before[..before.len() - ns.len()];
        if head.ends_with('@') && spg_lexer::is_namespace(&ns) {
            DotContext::Namespace(ns)
        } else if !head.ends_with('.') && !head.ends_with('@') && !ns.is_empty() && self.enum_variants(uri, &ns).is_some() {
            // `Color.`: the name of an enum declared in this document
            DotContext::Enum(ns)
        } else if spg_lexer::is_install_namespace(&ns) && !head.ends_with('.') && !head.ends_with('@') && self.installs_native(uri, &ns) {
            // `ps.` / `http.`: a native library's namespace, while this document installs it
            DotContext::Native(ns)
        } else if !head.ends_with('.') && !head.ends_with('@') && !ns.is_empty() && self.std_namespaces(uri).iter().any(|n| n.name == ns) {
            // `cmp.`: a namespace this document gets from `attach #cmp`
            DotContext::StdNamespace(ns)
        } else if !head.ends_with('.') && !head.ends_with('@') && !ns.is_empty() && self.alias_clause(uri, &ns).is_some() {
            // `g.`: the alias of a file (`attach "x" as g`)
            DotContext::Alias(ns)
        } else {
            DotContext::Other
        }
    }

    /// the namespaces this document reaches through `attach #name` for a standard module:
    /// each module's file is read, so the namespace is the one the module declares
    fn std_namespaces(&self, uri: &str) -> Vec<crate::namespaces::StdNamespace> {
        use spg_lexer::TokenKind as T;
        let Some((tokens, _)) = self.lex_doc(uri) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for w in tokens.windows(2) {
            let (T::Attach, T::StdLib(lib)) = (&w[0].kind, &w[1].kind) else {
                continue;
            };
            let Ok(path) = spg_modules::standard_module(lib) else {
                continue;
            };
            let Some(text) = self.source_of(&path) else {
                continue;
            };
            let Ok(module) = spg_lexer::Lexer::new(&text).tokenize() else {
                continue;
            };
            out.extend(crate::namespaces::namespaces_in(&module, &text));
        }
        out
    }

    /// after `cmp.`: the public functions of that standard namespace, with their signatures and docs
    fn std_namespace_members(&self, uri: &str, ns: &str) -> Vec<Json> {
        let mut items = Vec::new();
        for n in self.std_namespaces(uri).into_iter().filter(|n| n.name == ns) {
            for (d, doc, generic) in n.functions {
                let mut it = Json::obj(vec![
                    ("label", Json::Str(d.name.clone())),
                    ("kind", Json::int(3)),
                    ("detail", Json::Str(crate::navigate::describe(&d))),
                ]);
                if let Some(md) = doc {
                    it = with_markdown_doc(it, md);
                }
                items.push(with_sort(with_call_snippet(it, &d.name, generic), SORT_OWN));
            }
        }
        items
    }

    /// where a type is expected, only type names are offered: the builtins, the structs and enums and
    /// aliases of this document, and after `alias.` the types that file exports. `None` anywhere else
    fn type_completion(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<Vec<Json>> {
        let before = self.line_before_cursor(uri, pos)?;
        let word_free = before.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
        if let Some(head) = word_free.strip_suffix('.') {
            let ns: String = head.chars().rev().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<Vec<_>>().into_iter().rev().collect();
            let slot = &head[..head.len() - ns.len()];
            if ns.is_empty() || !is_type_slot(slot) || self.alias_clause(uri, &ns).is_none() {
                return None;
            }
            // `let t: g.`: the types the aliased file makes public, nothing else
            return Some(
                self.alias_members(uri, &ns, true)
                    .into_iter()
                    .filter(|m| matches!(m.get("kind").and_then(Json::as_f64), Some(k) if k == 7.0 || k == 13.0))
                    .collect(),
            );
        }
        if !is_type_slot(word_free) {
            return None;
        }
        let mut items: Vec<Json> = TYPE_NAMES
            .iter()
            .map(|t| with_sort(Json::obj(vec![("label", Json::str(t)), ("kind", Json::int(25))]), SORT_TYPE))
            .collect();
        if let Some((tokens, text)) = self.lex_doc(uri) {
            items.extend(declared_type_items(&tokens, &text).into_iter().map(|j| with_sort(j, SORT_OWN)));
            // the types of the files this document imports, the same way the names are offered
            let dir = self.docs.get(uri).and_then(|d| d.path.as_ref()).and_then(|p| p.parent()).map(|p| p.to_path_buf());
            let mut seen: std::collections::HashSet<String> = items.iter().filter_map(|i| i.get("label").and_then(Json::as_str).map(String::from)).collect();
            for path in import_paths(dir, &tokens) {
                for (n, kind, generic) in self.exports_of(&path) {
                    if !matches!(kind, 13 | 22 | 25) || !seen.insert(n.clone()) {
                        continue;
                    }
                    let it = Json::obj(vec![("label", Json::Str(n.clone())), ("kind", Json::int(kind)), ("detail", Json::Str(format!("from {}", path.file_name().and_then(|f| f.to_str()).unwrap_or("")))),
                    ]);
                    // the file does not say which parameters a generic type has here: one placeholder
                    let it = if generic { with_type_snippet(it, &n, "T") } else { it };
                    items.push(with_sort(it, SORT_IMPORTED));
                }
            }
        }
        Some(items)
    }

    /// the `as alias` clause of this document named `alias`, if it has one
    fn alias_clause(&self, uri: &str, alias: &str) -> Option<crate::navigate::AliasClause> {
        let (tokens, _) = self.lex_doc(uri)?;
        crate::navigate::alias_clauses(&tokens).into_iter().find(|c| c.alias == alias)
    }

    /// the function `alias.name` names, when `alias` is a `use ... from "x.dll" as alias` of this document
    fn native_function_of(&self, uri: &str, alias: &str, name: &str) -> Option<spg_modules::native::NativeFunction> {
        let clause = self.alias_clause(uri, alias)?;
        if !spg_modules::native::is_native_path(&clause.file) {
            return None;
        }
        if clause.names.as_ref().map_or(false, |ns| !ns.iter().any(|n| n == name)) {
            return None;
        }
        let dir = self.docs.get(uri)?.path.as_ref()?.parent()?.to_path_buf();
        let (_, library) = spg_modules::native::open_cached(&dir.join(&clause.file)).ok()?;
        library.manifest.functions.iter().find(|f| f.name == name).cloned()
    }

    /// `g.`: the public names of the file `g` is an alias of (only the listed ones, for
    /// `use (a, b) from "x" as g`), each with its `///` doc
    fn alias_members(&self, uri: &str, alias: &str, for_type: bool) -> Vec<Json> {
        use crate::navigate::{declarations, describe, Kind};
        use spg_lexer::TokenKind as T;
        let Some(clause) = self.alias_clause(uri, alias) else {
            return Vec::new();
        };
        let Some(dir) = self.docs.get(uri).and_then(|d| d.path.as_ref()).and_then(|p| p.parent()) else {
            return Vec::new();
        };
        // `use (sum) from "x.dll" as g`: a binary has no source, so its names come from the manifest
        if spg_modules::native::is_native_path(&clause.file) {
            return native_alias_members(&dir.join(&clause.file), clause.names.as_deref());
        }
        // `./util.spg` joins as `dir/./util.spg`: drop the `.` as `locate` does
        let path: PathBuf = dir.join(&clause.file).components().filter(|c| !matches!(c, std::path::Component::CurDir)).collect();
        let Some(text) = self.source_of(&path) else {
            return Vec::new();
        };
        let Ok(tokens) = spg_lexer::Lexer::new(&text).tokenize() else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for d in declarations(&tokens) {
            let callable_or_value = matches!(d.kind, Kind::Function | Kind::Struct | Kind::Enum | Kind::Let);
            // a top-level name, marked `public` in front of its keyword
            let is_public = d.index >= 2 && tokens[d.index - 2].kind == T::Public;
            if d.owner.is_some() || !callable_or_value || !is_public {
                continue;
            }
            if clause.names.as_ref().map_or(false, |ns| !ns.contains(&d.name)) {
                continue;
            }
            let kind = match d.kind {
                Kind::Function => 3,
                Kind::Struct => 7,
                Kind::Enum => 13,
                _ => 6,
            };
            let mut it = Json::obj(vec![
                ("label", Json::Str(d.name.clone())),
                ("kind", Json::int(kind)),
                ("detail", Json::Str(describe(&d))),
            ]);
            if let Some(md) = crate::docs::item_doc(&text, d.line) {
                it = with_markdown_doc(it, md);
            }
            // in a type position a generic struct or enum takes its `<>`
            if for_type && matches!(d.kind, Kind::Struct | Kind::Enum) {
                it = with_type_snippet(it, &d.name, &d.ty);
            }
            let generic = d.kind == Kind::Function && tokens.get(d.index + 1).map(|t| &t.kind) == Some(&T::Lt);
            items.push(with_sort(export_insert(it, &d.name, kind, generic), SORT_OWN));
        }
        items
    }

    /// whether this document has `attach #name` for a native library
    fn installs_native(&self, uri: &str, name: &str) -> bool {
        use spg_lexer::TokenKind as T;
        let Some(doc) = self.docs.get(uri) else { return false };
        let Ok(tokens) = spg_lexer::Lexer::new(&doc.text).tokenize() else { return false };
        tokens.iter().enumerate().any(|(i, t)| {
            t.kind == T::Attach && tokens.get(i + 1).is_some_and(|u| u.kind == T::StdLib(name.to_string()))
        })
    }

    /// the variants of `enum <name> { .. }` declared in this document, found by
    /// lexing it (`None` when there's no such enum or the text doesn't lex)
    fn enum_variants(&self, uri: &str, name: &str) -> Option<Vec<String>> {
        Some(self.enum_variant_infos(uri, name)?.into_iter().map(|v| v.name).collect())
    }

    /// the variants of the enum, with the types of their fields when they have any (`Circle(float)`)
    fn enum_variant_infos(&self, uri: &str, name: &str) -> Option<Vec<VariantInfo>> {
        let doc = self.docs.get(uri)?;
        let tokens = spg_lexer::Lexer::new(&doc.text).tokenize().ok()?;
        if let Some(variants) = variant_infos_in(&doc.text, &tokens, name) {
            return Some(variants);
        }
        // an enum of an installed native library (`Key` of `attach #ui`) is declared in the
        // library's struct text, not in this document
        for module in spg_libs::modules().iter().filter(|m| self.installs_native(uri, m.name)) {
            for source in module.structs {
                if let Ok(lib_tokens) = spg_lexer::Lexer::new(source).tokenize() {
                    if let Some(variants) = variant_infos_in(source, &lib_tokens, name) {
                        return Some(variants);
                    }
                }
            }
        }
        None
    }

    /// (start column, end column) of the word being typed, widened by one to
    /// swallow a directly preceding `@`. that's what a namespace completion
    /// must replace, because editors don't treat `@` as part of a word
    fn namespace_edit_range(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<(usize, usize, usize)> {
        let (line, col) = pos?;
        let before = self.line_before_cursor(uri, pos)?;
        let chars: Vec<char> = before.chars().collect();
        let mut start = chars.len();
        while start > 0 && (chars[start - 1].is_ascii_alphanumeric() || chars[start - 1] == '_') {
            start -= 1;
        }
        if start > 0 && chars[start - 1] == '@' {
            start -= 1;
        }
        Some((line, start, col))
    }

    /// `#> name` being typed: offers the file directives the file doesn't use
    /// yet, each replacing the partial name already written (so the `-` of
    /// `no-jit` doesn't break the word). `None` when the cursor is
    /// not there
    fn directive_completion(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<Vec<Json>> {
        let (line, col) = pos?;
        let before = self.line_before_cursor(uri, pos)?;
        let chars: Vec<char> = before.chars().collect();
        let hash = chars.iter().position(|c| !c.is_whitespace())?;
        if chars.get(hash) != Some(&'#') || chars.get(hash + 1) != Some(&'>') {
            return None;
        }
        let mut start = hash + 2;
        while start < chars.len() && chars[start] == ' ' {
            start += 1;
        }
        // an arg (`#> timeout 5`) or a comment is being written. no names,
        // and not the global list either (nothing of it fits on a directive line)
        if !chars[start..].iter().all(|c| c.is_ascii_alphanumeric() || *c == '-') {
            return Some(Vec::new());
        }
        let doc = self.docs.get(uri)?;
        let used: Vec<String> = doc
            .text
            .split('\n')
            .enumerate()
            .filter(|(i, _)| *i != line)
            .filter_map(|(_, l)| {
                let rest = l.trim_start().strip_prefix("#>")?;
                Some(rest.split_whitespace().next().unwrap_or("").to_string())
            })
            .collect();
        let at = |c: usize| Json::obj(vec![("line", Json::int(line as i64)), ("character", Json::int(c as i64))]);
        Some(
            DIRECTIVE_DOCS
                .iter()
                .filter(|(name, _, _)| !used.iter().any(|u| u == name))
                .map(|(name, insert, help)| {
                    Json::obj(vec![
                        ("label", Json::str(name)),
                        ("kind", Json::int(14)),
                        ("detail", Json::str(help)),
                        (
                            "textEdit",
                            Json::obj(vec![
                                ("range", Json::obj(vec![("start", at(start)), ("end", at(col))])),
                                ("newText", Json::str(insert)),
                            ]),
                        ),
                    ])
                })
                .collect(),
        )
    }

    fn completion(&self, uri: &str, pos: Option<(usize, usize)>) -> Vec<Json> {
        if let Some(items) = self.directive_completion(uri, pos) {
            return items;
        }
        if let Some(items) = self.std_lib_completion(uri, pos) {
            return items;
        }
        if let Some(items) = self.type_completion(uri, pos) {
            return items;
        }
        const KEYWORDS: &[&str] = &[
            "let", "const", "fn", "return", "if", "else", "while", "do", "for", "in", "step", "try", "catch", "throw", "break",
            "continue", "when", "elif", "guard", "use", "public", "from", "attach", "as", "type", "struct", "enum", "namespace", "true", "false", "none", "then", "and", "or", "not",
        ];
        const TYPES: &[&str] = TYPE_NAMES;
        let edit_range = self.namespace_edit_range(uri, pos);

        let item = |label: &str, kind: i64, detail: Option<String>, doc: Option<&str>| {
            let mut f = vec![("label", Json::str(label)), ("kind", Json::int(kind))];
            if let Some(d) = detail {
                f.push(("detail", Json::Str(d)));
            }
            if let Some(d) = doc {
                f.push(("documentation", Json::str(d)));
            }
            Json::obj(f)
        };
        // a namespace entry: picking it inserts `@ns.` (replacing the `@` and
        // the partial name already typed) and immediately reopens the
        // suggestion list, which then shows the members of that namespace
        let namespace_item = |ns: &str| {
            let label = format!("@{}", ns);
            let mut f = vec![
                ("label", Json::Str(label.clone())),
                ("kind", Json::int(9)),
                ("detail", Json::Str(format!("namespace {}", label))),
                ("documentation", Json::str(spg_typecheck::docs::namespace_doc(ns).unwrap_or(""))),
                ("insertText", Json::Str(format!("{}.", label))),
                ("filterText", Json::Str(label.clone())),
                (
                    "command",
                    Json::obj(vec![
                        ("title", Json::str("Show namespace members")),
                        ("command", Json::str("editor.action.triggerSuggest")),
                    ]),
                ),
            ];
            if let Some((line, start, end)) = edit_range {
                let p = |c: usize| Json::obj(vec![("line", Json::int(line as i64)), ("character", Json::int(c as i64))]);
                f.push((
                    "textEdit",
                    Json::obj(vec![
                        ("range", Json::obj(vec![("start", p(start)), ("end", p(end))])),
                        ("newText", Json::Str(format!("{}.", label))),
                    ]),
                ));
            }
            Json::obj(f)
        };

        let member_item = |m: &crate::members::Member| {
            // fields first, then methods: the editor orders by this, then by name
            let group = if m.kind == crate::members::KIND_FIELD { "0" } else { "1" };
            let mut f = vec![
                ("label", Json::Str(m.name.clone())),
                ("kind", Json::int(m.kind)),
                ("detail", Json::Str(m.detail.clone())),
                ("sortText", Json::str(group)),
            ];
            if let Some(ins) = &m.insert {
                f.push(("insertText", Json::Str(ins.clone())));
            }
            if let Some(d) = m.doc {
                f.push(("documentation", Json::str(d)));
            }
            let it = Json::obj(f);
            if m.kind == crate::members::KIND_METHOD {
                with_call_snippet(it, &m.name, false)
            } else {
                it
            }
        };

        let mut items: Vec<Json> = Vec::new();
        for k in KEYWORDS {
            items.push(with_sort(item(k, 14, Some("keyword".to_string()), keyword_doc(k)), SORT_KEYWORD));
        }
        for t in TYPES {
            items.push(with_sort(item(t, 25, None, None), SORT_TYPE));
        }

        let mut builtins: Vec<(String, String)> = spg_typecheck::builtins::public_builtin_signatures()
            .into_iter()
            .map(|(name, sigs)| {
                let detail = sigs
                    .iter()
                    .map(|s| {
                        let ps: Vec<String> = s.params.iter().map(|p| p.to_string()).collect();
                        format!("{}({}) -> {}", name, ps.join(", "), s.return_type)
                    })
                    .collect::<Vec<_>>()
                    .join("  |  ");
                (name, detail)
            })
            .collect();
        // the builtins the checker handles by name are not in the table, but they exist
        builtins.extend(
            spg_typecheck::builtins::checker_builtins()
                .into_iter()
                .map(|(name, detail)| (name.to_string(), detail.to_string())),
        );
        builtins.sort();

        // right after a `.`: only namespace members make sense. after
        // `@math.` (or `@time.`, ...) offer that namespace's members, inserted
        // without the prefix already typed. after any other dot (a struct
        // field, a float literal, a string), offer nothing instead of
        // dumping the global list. while the name after an `@` is being
        // typed, only the namespaces themselves are offered.
        match self.dot_context(uri, pos) {
            DotContext::TypeProp(ty) => {
                // `int::`: its constants and `methods`, with the value printed as detail
                return spg_typecheck::docs::type_properties(&ty)
                    .into_iter()
                    .map(|(name, value, doc)| item(name, 21, Some(value.to_string()), Some(doc)))
                    .collect();
            }
            DotContext::NamespaceName => {
                return spg_lexer::namespaces().iter().map(|ns| namespace_item(ns)).collect();
            }
            DotContext::TypeMethods(ty) => {
                // `int::methods.`: `add` inserts a whole declaration, with the cursor in the name
                let snippet = format!("add(fn ${{1:name}}() -> {} {{\n\t$0\n}})", ty);
                return vec![Json::obj(vec![
                    ("label", Json::str("add")),
                    ("kind", Json::int(2)),
                    ("detail", Json::Str(format!("add(fn name(...) -> R {{ ... }}): a method of {}", ty))),
                    (
                        "documentation",
                        Json::Str(format!(
                            "declares a method of {ty} for every {ty} value: `me` is the value it is called on. only at the top level of the file, and a private method stays in its own file unless it is `public`ed",
                            ty = ty
                        )),
                    ),
                    ("insertText", Json::Str(snippet)),
                    ("insertTextFormat", Json::int(2)),
                ])];
            }
            DotContext::Namespace(ns) => {
                let prefix = format!("@{}.", ns);
                let mut items: Vec<Json> = builtins
                    .into_iter()
                    .filter_map(|(name, detail)| {
                        let member = name.strip_prefix(&prefix)?.to_string();
                        let doc = spg_typecheck::docs::builtin_doc(&name);
                        Some(with_call_snippet(item(&member, 3, Some(detail), doc), &member, false))
                    })
                    .collect();
                // the user's methods that join this namespace (`@string.greet`), visible in this file
                if let Some((_, _, decls)) = self.member_context(uri, pos) {
                    items.extend(
                        crate::members::namespace_methods(&decls, &ns)
                            .into_iter()
                            .map(|(name, sig)| with_call_snippet(item(&name, 3, Some(sig), None), &name, false)),
                    );
                }
                return items;
            }
            DotContext::StdNamespace(ns) => return self.std_namespace_members(uri, &ns),
            DotContext::Alias(alias) => return self.alias_members(uri, &alias, false),
            DotContext::Native(ns) => {
                let prefix = format!("@{}.", ns);
                // a function that is a method of one of the library's objects (`w.clear(...)`, `mesh.kill()`) is
                // not offered as `gl.clear`: the docs write those as methods. it still compiles where it is used
                let method_targets: Vec<&str> = spg_libs::module(&ns)
                    .map(|m| m.objects.iter().flat_map(|o| o.methods.iter().map(|(_, f)| *f)).collect())
                    .unwrap_or_default();
                return builtins
                    .into_iter()
                    .filter_map(|(name, detail)| {
                        let member = name.strip_prefix(&prefix)?.to_string();
                        // `_name` functions are the internals of native objects (`win.width`): not for the program
                        if member.starts_with('_') || method_targets.contains(&member.as_str()) {
                            return None;
                        }
                        let doc = spg_typecheck::docs::builtin_doc(&name);
                        Some(with_call_snippet(item(&member, 3, Some(detail), doc), &member, false))
                    })
                    .collect();
            }
            DotContext::Enum(name) => {
                // `Color.`: its variants, then the functions declared as `fn Color.name(...)`
                // a variant with fields inserts `Circle(` and shows its field types: `Shape.Circle(float)`
                let mut items: Vec<Json> = self
                    .enum_variant_infos(uri, &name)
                    .unwrap_or_default()
                    .iter()
                    .map(|v| match &v.fields {
                        Some(fields) => {
                            let f = vec![
                                ("label", Json::str(&v.name)),
                                ("kind", Json::int(20)),
                                ("detail", Json::Str(format!("{}.{}({})", name, v.name, fields))),
                                ("insertText", Json::Str(format!("{}(", v.name))),
                            ];
                            Json::obj(f)
                        }
                        None => item(&v.name, 20, Some(format!("{}.{}", name, v.name)), None),
                    })
                    .collect();
                if let Some((_, _, decls)) = self.member_context(uri, pos) {
                    items.extend(crate::members::associated_of(&decls, &name).iter().map(member_item));
                }
                return items;
            }
            DotContext::Other => {
                // `p.` / `a.pos.`: the fields and methods of the struct `p` was
                // declared as (or `value` for an enum), found on the tokens
                // a name chain (`p.`, `a.pos.`) is resolved on the names; anything else
                // (`"text".`, `42.`, `f().`, `xs[0].`, `Point { }.`) on the tokens
                let Some((tokens, at, decls)) = self.member_context(uri, pos) else {
                    return Vec::new();
                };
                let members = match self.receiver_chain(uri, pos) {
                    Some(chain) => crate::members::after_dot(&tokens, at, &chain, &decls),
                    None => crate::members::after_dot_expr(&tokens, at, &decls),
                };
                return members.iter().map(member_item).collect();
            }
            DotContext::None => {
                // `Point { `: the fields of the literal that aren't written yet
                if let Some((tokens, at, decls)) = self.member_context(uri, pos) {
                    if let Some(fields) = crate::members::literal_fields(&tokens, at, &decls) {
                        return fields.iter().map(member_item).collect();
                    }
                }
            }
        }

        // `me` is the struct a method is called on: offered inside a struct body, with the names of this file
        if let Some((tokens, at, _)) = self.member_context(uri, pos) {
            if inside_struct_body(&tokens, at) || crate::members::value_method_body_type(&tokens, at).is_some() {
                let detail = if inside_struct_body(&tokens, at) {
                    "the struct this method is called on"
                } else {
                    "the value this method is called on"
                };
                items.push(with_sort(item("me", 6, Some(detail.to_string()), None), SORT_OWN));
            }
        }

        for (name, detail) in builtins {
            // namespaced members only show up after `ns.`. globally we
            // offer just the un-namespaced builtins (print, len, ...)
            if !name.contains('.') {
                let it = item(&name, 3, Some(detail), spg_typecheck::docs::builtin_doc(&name));
                items.push(with_sort(with_call_snippet(it, &name, false), SORT_BUILTIN));
            }
        }
        // the namespaces themselves
        for ns in spg_lexer::namespaces() {
            items.push(with_sort(namespace_item(ns), SORT_NAMESPACE));
        }
        // the namespaces of the standard modules this document attaches: `attach #cmp` gives `cmp.`
        let mut seen_std: std::collections::HashSet<String> = std::collections::HashSet::new();
        for n in self.std_namespaces(uri) {
            if !seen_std.insert(n.name.clone()) {
                continue;
            }
            let mut it = Json::obj(vec![
                ("label", Json::Str(n.name.clone())),
                ("kind", Json::int(9)),
                ("detail", Json::Str(format!("namespace {}", n.name))),
                ("insertText", Json::Str(format!("{}.", n.name))),
                (
                    "command",
                    Json::obj(vec![
                        ("title", Json::str("Show namespace members")),
                        ("command", Json::str("editor.action.triggerSuggest")),
                    ]),
                ),
            ]);
            if let Some(md) = n.doc {
                it = with_markdown_doc(it, md);
            }
            items.push(with_sort(it, SORT_NAMESPACE));
        }

        // names the user declared in this document, found by lexing it
        // (a lex error just means we offer no user symbols)
        if let Some(doc) = self.docs.get(uri) {
            if let Ok(tokens) = spg_lexer::Lexer::new(&doc.text).tokenize() {
                use spg_lexer::TokenKind as T;
                let mut seen = std::collections::HashSet::new();
                // the signature of each callable, shown as the completion detail
                let labels: HashMap<String, String> = crate::signature::label_by_name(&tokens).into_iter().collect();
                // the inferred type of each `let` (the same one the inlay hint shows), for its detail
                let mut let_types: HashMap<String, String> = crate::navigate::declarations(&tokens)
                    .into_iter()
                    .filter(|d| d.kind == crate::navigate::Kind::Let && !d.ty.is_empty())
                    .map(|d| (d.name, d.ty))
                    .collect();
                // `let r = dobro(2)` with `dobro` from an imported file: that file's return type
                let local_fns: std::collections::HashSet<String> = crate::signature::declared(&tokens).into_iter().map(|s| s.name).collect();
                let folder = doc.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()));
                let imports = import_paths(folder, &tokens);
                for w in tokens.windows(5) {
                    if let [a, b, c, d, e] = w {
                        if let (T::Let, T::Ident(n), T::Eq, T::Ident(f), T::LParen) = (&a.kind, &b.kind, &c.kind, &d.kind, &e.kind) {
                            if !let_types.contains_key(n) && !local_fns.contains(f) {
                                let ret = imports.iter().find_map(|p| {
                                    let text = self.source_of(p)?;
                                    let ft = spg_lexer::Lexer::new(&text).tokenize().ok()?;
                                    Some(crate::navigate::call_return_type(&ft, f)).filter(|r| !r.is_empty())
                                });
                                if let Some(ret) = ret {
                                    let_types.insert(n.clone(), ret);
                                }
                            }
                        }
                    }
                }
                // a `function` inside a `struct { .. }` body is a METHOD. it is
                // only callable as `value.name()`, so it must not be offered
                // as a free name. track brace depth to know when we're in one.
                let mut depth: i64 = 0;
                let mut struct_body: Option<i64> = None;
                for (i, w) in tokens.windows(2).enumerate() {
                    match w[0].kind {
                        T::LBrace => {
                            depth += 1;
                            // the body of a struct, or of a `namespace`: its members are not free names
                            let opens_struct = i >= 2
                                && matches!(tokens[i - 1].kind, T::Ident(_))
                                && (tokens[i - 2].kind == T::Struct || tokens[i - 2].kind == T::NamespaceKw);
                            if opens_struct && struct_body.is_none() {
                                struct_body = Some(depth);
                            }
                        }
                        T::RBrace => {
                            if struct_body == Some(depth) {
                                struct_body = None;
                            }
                            depth -= 1;
                        }
                        _ => {}
                    }
                    let kind = match w[0].kind {
                        _ if struct_body == Some(depth) => continue,
                        T::Function => 3,
                        T::Struct => 22,
                        T::Enum => 13,
                        // `namespace som { ... }`: a namespace, offered as `som.`
                        T::NamespaceKw => 9,
                        T::Let => 6,
                        T::Const => 21,
                        _ => continue,
                    };
                    if let T::Ident(name) = &w[1].kind {
                        if seen.insert(name.clone()) {
                            // `fn name<T>`: the cursor goes into the `<>` first
                            let generic = kind == 3 && tokens.get(i + 2).map(|t| &t.kind) == Some(&T::Lt);
                            // a let bound to a function (`let f = fn(..)`) is called like one; its detail is the signature
                            let callable = kind != 3 && kind != 9 && labels.contains_key(name);
                            let detail = labels.get(name).or_else(|| let_types.get(name)).cloned();
                            let base = item(name, kind, detail, None);
                            let mut it = if callable { with_call_snippet(base, name, false) } else { export_insert(base, name, kind, generic) };
                            if let Some(md) = crate::docs::item_doc(&doc.text, w[1].line) {
                                it = with_markdown_doc(it, md);
                            }
                            items.push(with_sort(it, SORT_OWN));
                        }
                    }
                }

                // names that come from OTHER files: `use (a, b) from "x"`
                // offers exactly a and b. `attach "x"` offers every export of x.
                // read from the files' own tokens, so it works while the buffer
                // is half-typed (no full resolve needed).
                let dir = doc.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()));
                // both forms: `use (a, b) from "x"` and `from "x" use (a, b)`
                for (names, path) in crate::navigate::use_clauses(&tokens) {
                    let from = Some(path);
                    let known = match (&dir, &from) {
                        (Some(d), Some(f)) => self.exports_of(&d.join(f)),
                        _ => Vec::new(),
                    };
                    for n in names {
                        if seen.insert(n.clone()) {
                            let (kind, generic) = known.iter().find(|(k, _, _)| *k == n).map(|(_, k, g)| (*k, *g)).unwrap_or((3, false));
                            let it = item(&n, kind, from.as_ref().map(|f| format!("from {}", f)), None);
                            items.push(with_sort(export_insert(it, &n, kind, generic), SORT_IMPORTED));
                        }
                    }
                }
                let mut i = 0;
                while i < tokens.len() {
                    match &tokens[i].kind {
                        T::Attach => {
                            // `attach #name`: a native library (ps, http) is offered by its
                            // own name, and a standard module offers what it exports (`terminal`)
                            if let Some(T::StdLib(lib)) = tokens.get(i + 1).map(|t| &t.kind) {
                                if spg_lexer::is_install_namespace(lib) {
                                    if seen.insert(lib.clone()) {
                                        // `ps.` / `ui.`: the library's namespace, like the others
                                        items.push(with_namespace_insert(item(lib, 9, Some("installed library".to_string()), None), lib));
                                    }
                                    // its types and enums (`Align`, `Key`, `Window`) are names of the program too
                                    for (n, kind) in native_type_names(lib) {
                                        if seen.insert(n.clone()) {
                                            items.push(with_sort(item(&n, kind, Some(format!("from attach #{}", lib)), None), SORT_IMPORTED));
                                        }
                                    }
                                } else if let Ok(file) = spg_modules::standard_module(lib) {
                                    for (n, kind, generic) in self.exports_of(&file) {
                                        if seen.insert(n.clone()) {
                                            let it = item(&n, kind, Some(format!("installed from {}", lib)), None);
                                            items.push(with_sort(export_insert(it, &n, kind, generic), SORT_IMPORTED));
                                        }
                                    }
                                }
                            }
                            if let (Some(d), Some(T::Str(f))) = (&dir, tokens.get(i + 1).map(|t| &t.kind)) {
                                for (n, kind, generic) in self.exports_of(&d.join(f)) {
                                    if seen.insert(n.clone()) {
                                        let it = item(&n, kind, Some(format!("installed from {}", f)), None);
                                        items.push(with_sort(export_insert(it, &n, kind, generic), SORT_IMPORTED));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }

                // the aliases of this file: `use (...) from "x" as m` and `attach "x" as g` make `m` and
                // `g` namespaces. picking one inserts `m.` and reopens the list on its members
                for clause in crate::navigate::alias_clauses(&tokens) {
                    if seen.insert(clause.alias.clone()) {
                        let it = Json::obj(vec![
                            ("label", Json::Str(clause.alias.clone())),
                            ("kind", Json::int(9)),
                            ("detail", Json::Str(format!("namespace of \"{}\"", clause.file))),
                        ]);
                        let it = with_namespace_insert(it, &clause.alias);
                        items.push(with_sort(it, SORT_IMPORTED));
                    }
                }

                // params of every function and lambda in the file. offered
                // everywhere in the file (like the other names here), typed
                for (name, ty) in crate::signature::all_params(&tokens) {
                    if seen.insert(name.clone()) {
                        let it = item(&name, 6, Some(format!("parameter: {}", ty)), None);
                        // a parameter of function type (`g: fn(int) -> int`) is called: `g($1)`
                        let it = if ty.starts_with("fn(") { with_call_snippet(it, &name, false) } else { it };
                        items.push(it);
                    }
                }
            }
        }
        items
    }

    /// the name under the cursor, resolved to what it refers to: the token
    /// list, the declaration (in this file, or in the file it's imported from)
    fn resolve_at(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<(crate::navigate::Target, Vec<spg_lexer::Token>)> {
        let (line, col) = pos?;
        let doc = self.docs.get(uri)?;
        let tokens = spg_lexer::Lexer::new(&doc.text).tokenize().ok()?;
        let at = crate::navigate::word_at(&tokens, line, col)?;
        let decls = crate::navigate::declarations(&tokens);
        let target = crate::navigate::target(&tokens, &decls, at)?;
        Some((target, tokens))
    }

    /// the declaration a target points at, and the file that holds it
    fn locate(&self, uri: &str, target: &crate::navigate::Target) -> Option<(String, crate::navigate::Decl)> {
        use crate::navigate::{declarations, Target};
        match target {
            Target::Local(d) => Some((uri.to_string(), d.clone())),
            Target::Imported { name, file } => {
                let dir = self.docs.get(uri)?.path.as_ref()?.parent()?.to_path_buf();
                // `./util.spg` joins as `dir/./util.spg`. drop the `.` so the URI is clean
                let path: PathBuf = dir.join(file).components().filter(|c| !matches!(c, std::path::Component::CurDir)).collect();
                let text = self.source_of(&path)?;
                let tokens = spg_lexer::Lexer::new(&text).tokenize().ok()?;
                let found = declarations(&tokens)
                    .into_iter()
                    .find(|d| d.name == *name && d.owner.is_none() && matches!(d.kind, crate::navigate::Kind::Function | crate::navigate::Kind::Struct | crate::navigate::Kind::Enum | crate::navigate::Kind::Let))?;
                Some((crate::uri::path_to_uri(&path), found))
            }
        }
    }

    /// `textDocument/formatting`: one edit that replaces the whole document with
    /// its canonical layout, or none when it's already formatted or `spg_fmt`
    /// refuses it (the file doesn't lex, or the result failed its safety proofs)
    fn formatting(&self, uri: &str) -> Option<Json> {
        let text = &self.docs.get(uri)?.text;
        let formatted = spg_fmt::check(text).ok()?;
        if formatted == *text {
            return Some(Json::Arr(Vec::new()));
        }
        // the range ends where the document does. LSP counts UTF-16 units
        let last_line = text.split('\n').count() - 1;
        let end_character: usize = text.split('\n').last().unwrap_or("").chars().map(char::len_utf16).sum();
        let point = |line: usize, character: usize| Json::obj(vec![("line", Json::int(line as i64)), ("character", Json::int(character as i64))]);
        Some(Json::Arr(vec![Json::obj(vec![
            ("range", Json::obj(vec![("start", point(0, 0)), ("end", point(last_line, end_character))])),
            ("newText", Json::Str(formatted)),
        ])]))
    }

    /// the files a name can be used in, from `uri`: the open documents, the files the
    /// document attaches, and every .spg of the project folder (open or not). each as
    /// (uri, tokens, text). one entry per file: the same file can come in under two
    /// URIs (the editor's and ours), so the canonical path decides, and an open document keeps its own URI
    fn name_scope(&self, uri: &str) -> Vec<(String, Vec<spg_lexer::Token>, String)> {
        let mut candidates: Vec<String> = self.docs.keys().cloned().collect();
        candidates.sort();
        if let Some((tokens, _)) = self.lex_doc(uri) {
            if let Some(dir) = self.docs.get(uri).and_then(|d| d.path.as_ref()).and_then(|p| p.parent()) {
                candidates.extend(linked_paths(&tokens, dir).iter().map(|p| crate::uri::path_to_uri(p)));
            }
        }
        if let Some(root) = &self.root {
            candidates.extend(project_spg_files(root).iter().map(|p| crate::uri::path_to_uri(p)));
        }
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut scope = Vec::new();
        for u in candidates {
            let path = crate::uri::uri_to_path(&u);
            let key = path
                .as_ref()
                .and_then(|p| spg_modules::canon(p).ok())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| u.clone());
            if !seen.insert(key) {
                continue;
            }
            let text = match self.docs.get(&u) {
                Some(d) => d.text.clone(),
                None => match path.as_deref().and_then(|p| self.source_of(p)) {
                    Some(t) => t,
                    None => continue,
                },
            };
            if let Ok(tokens) = spg_lexer::Lexer::new(&text).tokenize() {
                scope.push((u, tokens, text));
            }
        }
        scope
    }

    /// the identifier under the cursor: its name and where it sits (1-based line
    /// and column, and its length in characters)
    fn ident_under(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<(String, usize, usize, usize)> {
        let (line, col) = pos?;
        let (tokens, _) = self.lex_doc(uri)?;
        let at = crate::navigate::word_at(&tokens, line, col)?;
        let t = &tokens[at];
        match &t.kind {
            spg_lexer::TokenKind::Ident(n) => Some((n.clone(), t.line, t.col, t.len)),
            _ => None,
        }
    }

    /// `textDocument/references`: every use of the name under the cursor, in the scope.
    /// empty when the name is not declared by any file of the scope
    fn references(&self, uri: &str, pos: Option<(usize, usize)>, include_declaration: bool) -> Json {
        let Some((name, ..)) = self.ident_under(uri, pos) else {
            return Json::Arr(Vec::new());
        };
        let scope = self.name_scope(uri);
        if !declared_in(&scope, &name) {
            return Json::Arr(Vec::new());
        }
        let mut out = Vec::new();
        for (u, tokens, text) in &scope {
            for r in crate::refs::occurrences(tokens, text, &name, !include_declaration) {
                out.push(Json::obj(vec![("uri", Json::str(u)), ("range", r)]));
            }
        }
        Json::Arr(out)
    }

    /// `textDocument/prepareRename`: the range of the name under the cursor, when the
    /// program declares it. None when there is nothing to rename there
    fn prepare_rename(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<Json> {
        let (name, line, col, len) = self.ident_under(uri, pos)?;
        if !declared_in(&self.name_scope(uri), &name) {
            return None;
        }
        let text = &self.docs.get(uri)?.text;
        let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
        let r = crate::outline::range(crate::outline::position(&lines, line, col), crate::outline::position(&lines, line, col + len));
        Some(Json::obj(vec![("range", r), ("placeholder", Json::Str(name))]))
    }

    /// `textDocument/typeDefinition`: the struct or enum the name under the cursor has as its
    /// type. a struct or enum name is its own type. the search is the project's, like references
    fn type_definition(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<Json> {
        let (target, _) = self.resolve_at(uri, pos)?;
        let (_, decl) = self.locate(uri, &target)?;
        let type_name = match decl.kind {
            crate::navigate::Kind::Struct | crate::navigate::Kind::Enum => decl.name.clone(),
            _ => type_base(&decl.ty)?.to_string(),
        };
        for (u, tokens, _) in self.name_scope(uri) {
            let found = crate::navigate::declarations(&tokens).into_iter().find(|d| {
                d.owner.is_none() && d.name == type_name && matches!(d.kind, crate::navigate::Kind::Struct | crate::navigate::Kind::Enum)
            });
            if let Some(d) = found {
                let (line0, col0) = (d.line - 1, d.col - 1);
                let point = |c: usize| Json::obj(vec![("line", Json::int(line0 as i64)), ("character", Json::int(c as i64))]);
                let end = col0 + d.name.chars().count();
                return Some(Json::obj(vec![
                    ("uri", Json::str(&u)),
                    ("range", Json::obj(vec![("start", point(col0)), ("end", point(end))])),
                ]));
            }
        }
        None
    }

    /// `textDocument/codeAction`: a quick fix for each "did you mean" the diagnostics carry.
    /// the fix is only offered when the text under the diagnostic is the misspelled name,
    /// so an error that lives in another file (pinned to line 0) is never "fixed" here
    fn quick_fixes(&self, uri: &str, params: &Json) -> Vec<Json> {
        let mut out = Vec::new();
        let diagnostics = params
            .get("context")
            .and_then(|c| c.get("diagnostics"))
            .and_then(Json::as_array)
            .cloned()
            .unwrap_or_default();
        let Some((_, text)) = self.lex_doc(uri) else {
            return out;
        };
        let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end_matches('\r')).collect();
        for d in &diagnostics {
            let message = d.get("message").and_then(Json::as_str).unwrap_or("");
            if message.starts_with("in ") {
                continue;
            }
            let (Some(suggestion), Some(name), Some(range)) = (did_you_mean(message), misspelled_name(message), d.get("range")) else {
                continue;
            };
            if range_text(&lines, range).as_deref() != Some(name) {
                continue;
            }
            let replace = Json::obj(vec![("range", range.clone()), ("newText", Json::Str(suggestion.to_string()))]);
            out.push(Json::obj(vec![
                ("title", Json::Str(format!("Change to '{}'", suggestion))),
                ("kind", Json::str("quickfix")),
                ("diagnostics", Json::Arr(vec![d.clone()])),
                ("isPreferred", Json::Bool(true)),
                ("edit", Json::obj(vec![("changes", Json::Obj(vec![(uri.to_string(), Json::Arr(vec![replace]))]))])),
            ]));
        }
        out
    }

    /// `textDocument/rename`: one edit per file of the scope, on every use of the name.
    /// Err carries the message to show when the rename can't happen
    fn rename(&self, uri: &str, pos: Option<(usize, usize)>, new_name: &str) -> Result<Json, String> {
        if !crate::refs::is_identifier(new_name) {
            return Err(format!("`{}` is not a valid name", new_name));
        }
        let Some((name, ..)) = self.ident_under(uri, pos) else {
            return Err("there is nothing to rename here".to_string());
        };
        let scope = self.name_scope(uri);
        if !declared_in(&scope, &name) {
            return Err(format!("`{}` is not declared in this program", name));
        }
        if new_name == name {
            return Ok(Json::obj(vec![("changes", Json::Obj(Vec::new()))]));
        }
        if declared_in(&scope, new_name) {
            return Err(format!("`{}` is already declared", new_name));
        }
        let mut changes: Vec<(String, Json)> = Vec::new();
        for (u, tokens, text) in &scope {
            let edits: Vec<Json> = crate::refs::occurrences(tokens, text, &name, false)
                .into_iter()
                .map(|r| Json::obj(vec![("range", r), ("newText", Json::str(new_name))]))
                .collect();
            if !edits.is_empty() {
                changes.push((u.clone(), Json::Arr(edits)));
            }
        }
        Ok(Json::obj(vec![("changes", Json::Obj(changes))]))
    }

    /// the document's tokens and its text, or None when it doesn't lex
    fn lex_doc(&self, uri: &str) -> Option<(Vec<spg_lexer::Token>, String)> {
        let text = self.docs.get(uri)?.text.clone();
        let tokens = spg_lexer::Lexer::new(&text).tokenize().ok()?;
        Some((tokens, text))
    }

    fn hover(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<Json> {
        // `mod.sum` where `mod` is a native binary: the function's signature and `///` text
        if let Some(pos) = pos {
            let text = self.docs.get(uri).map(|d| d.text.clone()).unwrap_or_default();
            if let Some((alias, name)) = native_member_under(&text, pos) {
                if let Some(function) = self.native_function_of(uri, &alias, &name) {
                    return Some(Json::obj(vec![(
                        "contents",
                        Json::obj(vec![("kind", Json::str("markdown")), ("value", Json::Str(native_function_markdown(&function)))]),
                    )]));
                }
                // `ps.run` of an attached library: its signature and doc from the library's registry
                if let Some(function) = attached_function(&text, &alias, &name) {
                    let mut md = format!("```spg\n{}.{}{}\n```", alias, function.name, function.sig);
                    if !function.doc.is_empty() {
                        md.push_str("\n\n");
                        md.push_str(function.doc);
                    }
                    return Some(Json::obj(vec![(
                        "contents",
                        Json::obj(vec![("kind", Json::str("markdown")), ("value", Json::Str(md))]),
                    )]));
                }
            }
        }
        // a file name (attach, from, font, image) explains the file it names, through its `//!` doc
        let value = match self.file_name_hover(uri, pos) {
            Some(md) => md,
            None => match self.resolve_at(uri, pos).and_then(|(target, _)| self.locate(uri, &target)) {
                // a declaration of this program (or an import) wins, with its `///` doc under it
                Some((decl_uri, decl)) => {
                    let mut md = format!("```spg\n{}\n```", crate::navigate::describe(&decl));
                    if let Some(doc) = self.text_of(&decl_uri).and_then(|t| crate::docs::item_doc(&t, decl.line)) {
                        md.push_str("\n\n");
                        md.push_str(&doc);
                    }
                    md
                }
                // otherwise a builtin (`@math.sqrt`) or a keyword (`then`) explains itself
                None => self.builtin_or_keyword_hover(uri, pos)?,
            },
        };
        Some(Json::obj(vec![(
            "contents",
            Json::obj(vec![("kind", Json::str("markdown")), ("value", Json::Str(value))]),
        )]))
    }

    /// the source of a document: its open buffer, or the file on disk
    fn text_of(&self, uri: &str) -> Option<String> {
        match self.docs.get(uri) {
            Some(d) => Some(d.text.clone()),
            None => crate::uri::uri_to_path(uri).and_then(|p| self.source_of(&p)),
        }
    }

    /// the hover for a file name under the cursor: the file's name and its `//!` doc.
    /// None when the cursor is not on a file name, or the file does not exist
    fn file_name_hover(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<String> {
        let (line, col) = pos?;
        let (tokens, _) = self.lex_doc(uri)?;
        let dir = self.docs.get(uri)?.path.as_ref()?.parent()?.to_path_buf();
        let cursor = (line + 1, col + 1);
        let (_, path) = crate::links::file_literals(&tokens)
            .into_iter()
            .find(|(t, _)| (t.line, t.col) <= cursor && cursor < (t.line, t.col + t.len))?;
        let target = dir.join(path.as_str());
        if !target.is_file() {
            return None;
        }
        let name = target.file_name()?.to_string_lossy().into_owned();
        let mut md = format!("**{}**", name);
        if let Some(doc) = self.text_of(&crate::uri::path_to_uri(&target)).and_then(|t| crate::docs::file_doc(&t)) {
            md.push_str("\n\n");
            md.push_str(&doc);
        }
        Some(md)
    }

    /// the markdown for the word under the cursor when it is a builtin (`@math.sqrt`,
    /// looked up with its namespace) or a keyword. None for anything else
    fn builtin_or_keyword_hover(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<String> {
        let (line, col) = pos?;
        let text_line = self.docs.get(uri)?.text.split('\n').nth(line)?.trim_end_matches('\r').to_string();
        let chars: Vec<char> = text_line.chars().collect();
        let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '@';
        let col = col.min(chars.len());
        let mut start = col;
        while start > 0 && is_word(chars[start - 1]) {
            start -= 1;
        }
        let mut end = col;
        while end < chars.len() && is_word(chars[end]) {
            end += 1;
        }
        if start == end {
            return None;
        }
        let word: String = chars[start..end].iter().collect();
        // `@math.sqrt`: the namespace before the dot is part of the name
        let name = if start >= 2 && chars[start - 1] == '.' {
            let mut ns_start = start - 1;
            while ns_start > 0 && is_word(chars[ns_start - 1]) {
                ns_start -= 1;
            }
            let ns: String = chars[ns_start..start - 1].iter().collect();
            format!("{}.{}", ns, word)
        } else {
            word.clone()
        };
        if let Some(doc) = spg_typecheck::docs::builtin_doc(&name) {
            return Some(format!("```spg\n{}\n```\n\n{}", name, doc));
        }
        keyword_doc(&word).map(|doc| format!("```spg\n{}\n```\n\n{}", word, doc))
    }

    fn definition(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<Json> {
        let (target, _) = self.resolve_at(uri, pos)?;
        let (file_uri, decl) = self.locate(uri, &target)?;
        // the name's span. LSP counts UTF-16 units, so convert the lexer's columns
        let line0 = decl.line.saturating_sub(1);
        let text = if file_uri == uri {
            self.docs.get(uri)?.text.clone()
        } else {
            let path = crate::uri::uri_to_path(&file_uri)?;
            self.source_of(&path)?
        };
        let line_text = text.split('\n').nth(line0)?;
        let utf16 = |chars: usize| -> usize { line_text.chars().take(chars).map(char::len_utf16).sum() };
        let start = utf16(decl.col.saturating_sub(1));
        let end = utf16(decl.col.saturating_sub(1) + decl.name.chars().count());
        let point = |line: usize, character: usize| Json::obj(vec![("line", Json::int(line as i64)), ("character", Json::int(character as i64))]);
        Some(Json::obj(vec![
            ("uri", Json::str(&file_uri)),
            ("range", Json::obj(vec![("start", point(line0, start)), ("end", point(line0, end))])),
        ]))
    }

    /// `textDocument/signatureHelp`: the call around the cursor, its signature,
    /// and which arg the cursor is on
    fn signature_help(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<Json> {
        if let Some(pos) = pos {
            let text = self.docs.get(uri).map(|d| d.text.clone()).unwrap_or_default();
            if let Some((alias, name, active)) = native_call_around(&text, pos) {
                if let Some(function) = attached_function(&text, &alias, &name) {
                    let parameters: Vec<Json> = attached_params(function.sig)
                        .into_iter()
                        .map(|t| Json::obj(vec![("label", Json::Str(t))]))
                        .collect();
                    return Some(Json::obj(vec![
                        ("signatures", Json::Arr(vec![Json::obj(vec![
                            ("label", Json::Str(format!("{}.{}{}", alias, function.name, function.sig))),
                            ("parameters", Json::Arr(parameters)),
                        ])])),
                        ("activeSignature", Json::int(0)),
                        ("activeParameter", Json::int(active as i64)),
                    ]));
                }
                if let Some(function) = self.native_function_of(uri, &alias, &name) {
                    let parameters: Vec<Json> = function
                        .params
                        .iter()
                        .map(|p| Json::obj(vec![("label", Json::Str(format!("{}: {}", p.name, if matches!(p.ty, spg_modules::native::NativeType::Int) { "int" } else if matches!(p.ty, spg_modules::native::NativeType::Float) { "float" } else { "bool" })))]))
                        .collect();
                    return Some(Json::obj(vec![
                        ("signatures", Json::Arr(vec![Json::obj(vec![
                            ("label", Json::Str(spg_modules::native::display(&function))),
                            ("parameters", Json::Arr(parameters)),
                        ])])),
                        ("activeSignature", Json::int(0)),
                        ("activeParameter", Json::int(active as i64)),
                    ]));
                }
            }
        }
        let (tokens, at, _) = self.member_context(uri, pos)?;
        // `recv.f(`: the method of the receiver's struct wins over a free name `f`
        let decls = crate::navigate::declarations(&tokens);
        let (sig, active) = crate::navigate::method_signature(&tokens, &decls, at)
            .or_else(|| crate::signature::signature_help(&tokens, at))?;
        let parameters: Vec<Json> = sig
            .params
            .iter()
            .map(|(name, ty)| {
                let label = if name.is_empty() { ty.clone() } else { format!("{}: {}", name, ty) };
                Json::obj(vec![("label", Json::Str(label))])
            })
            .collect();
        Some(Json::obj(vec![
            (
                "signatures",
                Json::Arr(vec![Json::obj(vec![
                    ("label", Json::Str(sig.label())),
                    ("parameters", Json::Arr(parameters)),
                ])]),
            ),
            ("activeSignature", Json::int(0)),
            ("activeParameter", Json::int(active as i64)),
        ]))
    }

    /// the text of a source file: an open buffer wins over the disk
    fn source_of(&self, path: &std::path::Path) -> Option<String> {
        let canonical = spg_modules::canon(path).ok()?;
        self.docs
            .values()
            .find(|d| d.path.as_ref() == Some(&canonical))
            .map(|d| d.text.clone())
            .or_else(|| self.read_cached(&canonical))
    }

    /// the text of a file on disk, read again only when its modification time changed
    fn read_cached(&self, path: &std::path::Path) -> Option<String> {
        let mtime = std::fs::metadata(path).ok()?.modified().ok()?;
        let mut cache = self.disk_cache.borrow_mut();
        if let Some((seen, text)) = cache.get(path) {
            if *seen == mtime {
                return Some(text.clone());
            }
        }
        let text = std::fs::read_to_string(path).ok()?;
        cache.insert(path.to_path_buf(), (mtime, text.clone()));
        Some(text)
    }

    /// the dotted names right before a `.` being completed: `p.` -> [p],
    /// `a.pos.na` -> [a, pos]. `None` when the receiver isn't a plain name
    /// chain (a call, an index, a number, a namespace).
    fn receiver_chain(&self, uri: &str, pos: Option<(usize, usize)>) -> Option<Vec<String>> {
        let before = self.line_before_cursor(uri, pos)?;
        let word_free = before.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '_');
        let chars: Vec<char> = word_free.strip_suffix('.')?.chars().collect();
        let mut start = chars.len();
        while start > 0 && (chars[start - 1].is_ascii_alphanumeric() || chars[start - 1] == '_' || chars[start - 1] == '.') {
            start -= 1;
        }
        if start > 0 && matches!(chars[start - 1], ')' | ']' | '@') {
            return None;
        }
        let chain: String = chars[start..].iter().collect();
        let parts: Vec<String> = chain.split('.').map(String::from).collect();
        let name_like = |p: &String| p.chars().next().map_or(false, |c| c.is_ascii_alphabetic() || c == '_');
        if parts.iter().all(name_like) { Some(parts) } else { None }
    }

    /// what the token-based member completion needs: the tokens of this
    /// document, how many of them come before the word being typed, and the
    /// struct/enum/function declarations of this file plus the files it
    /// imports or installs
    fn member_context(
        &self,
        uri: &str,
        pos: Option<(usize, usize)>,
    ) -> Option<(Vec<spg_lexer::Token>, usize, crate::members::Decls)> {
        let (line, col) = pos?;
        let doc = self.docs.get(uri)?;
        let tokens = spg_lexer::Lexer::new(&doc.text).tokenize().ok()?;
        let before = self.line_before_cursor(uri, pos)?;
        let word_len = before.chars().rev().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').count();
        let word_start = col.saturating_sub(word_len);
        let at = tokens.iter().filter(|t| (t.line.saturating_sub(1), t.col.saturating_sub(1)) < (line, word_start)).count();
        let mut decls = crate::members::Decls::from_tokens(&tokens);
        if let Some(dir) = doc.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
            // every file this one reaches through `attach` and `use`, and the files those reach in turn:
            // a struct declared two files away (a helper that a namespace file attaches) is still a type here
            let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
            let mut queue: Vec<PathBuf> = linked_paths(&tokens, &dir);
            while let Some(path) = queue.pop() {
                if !seen.insert(path.clone()) {
                    continue;
                }
                let Some(text) = self.source_of(&path) else { continue };
                let Ok(other) = spg_lexer::Lexer::new(&text).tokenize() else { continue };
                decls.merge(crate::members::Decls::from_tokens(&other));
                let base = path.parent().map(|d| d.to_path_buf()).unwrap_or_else(|| dir.clone());
                queue.extend(linked_paths(&other, &base));
            }
        }
        Some((tokens, at, decls))
    }

    /// every name `path` exports, with its completion kind: `export function/
    /// struct/enum/let/const NAME` and `public (a, b) from ".."` (kind
    /// unknown there, so function). an open buffer wins over the disk.
    /// the public names of a file: (name, completion kind, generic). a generic function is
    /// `public fn name<T>(...)`, and a namespace is kind 9
    fn exports_of(&self, path: &std::path::Path) -> Vec<(String, i64, bool)> {
        use spg_lexer::TokenKind as T;
        let Some(text) = self.source_of(path) else { return Vec::new() };
        let Ok(tokens) = spg_lexer::Lexer::new(&text).tokenize() else { return Vec::new() };
        let mut out = Vec::new();
        for (i, t) in tokens.iter().enumerate() {
            if t.kind != T::Public {
                continue;
            }
            let kind = match tokens.get(i + 1).map(|t| &t.kind) {
                Some(T::Function) => 3,
                Some(T::Struct) => 22,
                Some(T::Enum) => 13,
                Some(T::Let) => 6,
                Some(T::Const) => 21,
                Some(T::NamespaceKw) => 9,
                // `public type Name = T`: an alias is a type name (kind 25)
                Some(T::Ident(k)) if k == "type" => 25,
                // `public (a, b) from "x"` or `public a, b from "x"`: a re-export list
                Some(T::LParen) | Some(T::Ident(_)) => {
                    if let Some((names, end)) = crate::navigate::name_list(&tokens, i + 1) {
                        if tokens.get(end).map(|t| &t.kind) == Some(&T::From) {
                            out.extend(names.into_iter().map(|n| (n, 3, false)));
                        }
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(T::Ident(n)) = tokens.get(i + 2).map(|t| &t.kind) {
                // a generic function, struct or enum: its name is followed by `<`
                let generic = matches!(kind, 3 | 13 | 22) && tokens.get(i + 3).map(|t| &t.kind) == Some(&T::Lt);
                out.push((n.clone(), kind, generic));
            }
        }
        out
    }
}

/// what precedes the cursor in a completion request (see `dot_context`)
enum DotContext {
    None,
    /// right after `@` (plus any partial name): a namespace is being typed
    NamespaceName,
    Namespace(String),
    /// right after `int::` or `float::` (any name before `::`): a type's property
    TypeProp(String),
    /// right after `int::methods.` (any name before `::`): the only member is `add`
    TypeMethods(String),
    /// right after `Name.` where `Name` is an enum declared in the document
    Enum(String),
    /// right after `ps.` in a document that runs `attach #powershell`
    Native(String),
    /// right after `g.` where `g` is an alias of a file (`attach "x" as g`)
    Alias(String),
    /// right after `cmp.` where `cmp` is a namespace of a standard module the document attaches
    StdNamespace(String),
    Other,
}

/// the variants of `enum <name> { .. }` in a token stream (`None` when it isn't declared there)
/// the types a native library declares in its text (`struct Window`, `enum Key`, `enum Align`),
/// with their completion kinds: 22 for a struct, 13 for an enum
fn native_type_names(lib: &str) -> Vec<(String, i64)> {
    use spg_lexer::TokenKind as T;
    let mut out = Vec::new();
    let Some(module) = spg_libs::module(lib) else { return out };
    for source in module.structs {
        let Ok(tokens) = spg_lexer::Lexer::new(source).tokenize() else { continue };
        for w in tokens.windows(2) {
            let kind = match w[0].kind {
                T::Struct => 22,
                T::Enum => 13,
                _ => continue,
            };
            if let T::Ident(name) = &w[1].kind {
                out.push((name.clone(), kind));
            }
        }
    }
    out
}

/// one variant of an enum, as the editor needs it: its name, and the text of its field types
/// (`float, string` for `Pair(float, string)`), `None` for a variant without fields
pub struct VariantInfo {
    pub name: String,
    pub fields: Option<String>,
}

/// the variants of `enum <name> { .. }`, read from the tokens. a variant may carry its field types in
/// parentheses (`Circle(float)`): those are copied from the source text, so the editor shows them as written
fn variant_infos_in(text: &str, tokens: &[spg_lexer::Token], name: &str) -> Option<Vec<VariantInfo>> {
    use spg_lexer::TokenKind as T;
    for (i, w) in tokens.windows(3).enumerate() {
        if w[0].kind == T::Enum && w[1].kind == T::Ident(name.to_string()) && w[2].kind == T::LBrace {
            let mut out = Vec::new();
            let mut j = i + 3;
            while j < tokens.len() {
                match &tokens[j].kind {
                    T::Ident(v) => {
                        let mut info = VariantInfo { name: v.clone(), fields: None };
                        j += 1;
                        if tokens.get(j).map(|t| &t.kind) == Some(&T::LParen) {
                            let open = j;
                            let close = (open + 1..tokens.len()).find(|&k| tokens[k].kind == T::RParen).unwrap_or(tokens.len() - 1);
                            let fields = if close > open + 1 {
                                let (start, end) = (&tokens[open + 1], &tokens[close - 1]);
                                let raw = text_between(text, (start.line, start.col), (end.line, end.col + end.len));
                                raw.split_whitespace().collect::<Vec<_>>().join(" ")
                            } else {
                                String::new()
                            };
                            info.fields = Some(fields);
                            j = close + 1;
                        }
                        out.push(info);
                    }
                    T::Comma | T::Newline => j += 1,
                    _ => break,
                }
            }
            return Some(out);
        }
    }
    None
}

/// the source text from (line, col) up to, not including, (end_line, end_col); both 1-based, columns in characters
fn text_between(text: &str, from: (usize, usize), to: (usize, usize)) -> String {
    let mut out = String::new();
    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        if line_no < from.0 || line_no > to.0 {
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let start = if line_no == from.0 { from.1.saturating_sub(1) } else { 0 };
        let end = if line_no == to.0 { to.1.saturating_sub(1).min(chars.len()) } else { chars.len() };
        if start < end {
            out.extend(&chars[start..end]);
        }
        if line_no != to.0 {
            out.push(' ');
        }
    }
    out
}

/// true when some line of the buffer is exactly the `// [ShowErrors-Off]`
/// marker (surrounding spaces ignored, case ignored). whole-line only, so the
/// text can't trigger it by accident inside a string.
fn hides_errors(text: &str) -> bool {
    text.lines().any(|l| l.trim().eq_ignore_ascii_case("// [ShowErrors-Off]"))
}

/// the sort group of a global completion item. the editor orders items by this, then by name, so
/// the names of the file come first, then the imports, the builtins, the namespaces, the keywords
/// and the types
/// a completion item whose documentation is markdown (what a `///` doc is). other items
/// keep their plain-text documentation
fn with_markdown_doc(item: Json, md: String) -> Json {
    match item {
        Json::Obj(mut pairs) => {
            pairs.retain(|(k, _)| k != "documentation");
            pairs.push(("documentation".to_string(), Json::obj(vec![("kind", Json::str("markdown")), ("value", Json::Str(md))])));
            Json::Obj(pairs)
        }
        other => other,
    }
}

/// a generic type in a type position: `Box<${1:T}>`, with the cursor in the `<>` on its first
/// parameter. `params` is the parameter list as declared (`A,B` for `struct Pair<A, B>`); nothing
/// is changed for a type without parameters
fn with_type_snippet(item: Json, name: &str, params: &str) -> Json {
    let names: Vec<&str> = params.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    if names.is_empty() {
        return item;
    }
    let args: Vec<String> = names.iter().enumerate().map(|(i, p)| format!("${{{}:{}}}", i + 1, p)).collect();
    match item {
        Json::Obj(mut pairs) => {
            pairs.retain(|(k, _)| k != "insertText" && k != "insertTextFormat");
            pairs.push(("insertText".to_string(), Json::Str(format!("{}<{}>", name, args.join(", ")))));
            pairs.push(("insertTextFormat".to_string(), Json::int(2)));
            Json::Obj(pairs)
        }
        other => other,
    }
}

/// a namespace name in a list: picking it inserts `name.` and reopens the list on its members
fn with_namespace_insert(item: Json, name: &str) -> Json {
    match item {
        Json::Obj(mut pairs) => {
            pairs.push(("insertText".to_string(), Json::Str(format!("{}.", name))));
            pairs.push((
                "command".to_string(),
                Json::obj(vec![
                    ("title", Json::str("Show namespace members")),
                    ("command", Json::str("editor.action.triggerSuggest")),
                ]),
            ));
            Json::Obj(pairs)
        }
        other => other,
    }
}

/// a function is inserted with its call parentheses and the cursor inside them: `print($1)`.
/// a generic one also gets its `<>`, with the cursor first in it: `add<$1>($2)`. the parameter
/// hints open right after, so the signature shows as soon as the call is started
fn with_call_snippet(item: Json, name: &str, generic: bool) -> Json {
    match item {
        Json::Obj(mut pairs) => {
            pairs.retain(|(k, _)| k != "insertText" && k != "insertTextFormat" && k != "command");
            let snippet = if generic { format!("{}<$1>($2)", name) } else { format!("{}($1)", name) };
            pairs.push(("insertText".to_string(), Json::Str(snippet)));
            pairs.push(("insertTextFormat".to_string(), Json::int(2)));
            pairs.push((
                "command".to_string(),
                Json::obj(vec![
                    ("title", Json::str("Show signature")),
                    ("command", Json::str("editor.action.triggerParameterHints")),
                ]),
            ));
            Json::Obj(pairs)
        }
        other => other,
    }
}

/// the insert text of a name that comes from a file or a library: a function gets its call,
/// a namespace its dot, anything else is inserted as written
fn export_insert(item: Json, name: &str, kind: i64, generic: bool) -> Json {
    match kind {
        3 => with_call_snippet(item, name, generic),
        9 => with_namespace_insert(item, name),
        _ => item,
    }
}

/// the builtin type names, in the order the completion offers them after a `:`
const TYPE_NAMES: &[&str] = &[
    "int", "i64", "i8", "i16", "i32", "u8", "u16", "u32", "u64", "float", "f64", "f32", "bool", "string", "void", "array", "map", "task", "tuple",
];

/// true when a type name is what belongs at the cursor, judged from the text before the word being typed:
/// after `->`, after `array<` / `map<` / `task<`, after the `:` of a `let`, `const`, `public`, `fn` line or a
/// parameter, and right of `=` in `type Name =`. a map literal's `:` or a comparison's `<` are not type slots
fn is_type_slot(before: &str) -> bool {
    let t = before.trim_end();
    if ["->", "array<", "map<", "task<"].iter().any(|k| t.ends_with(*k)) {
        return true;
    }
    if t.ends_with('=') && !["==", "!=", "<=", ">="].iter().any(|k| t.ends_with(*k)) {
        return t.trim_start().starts_with("type ");
    }
    if t.ends_with(':') && !t.ends_with("::") {
        // `let m = {"a": ` is a map literal's value: the `{` opened on this line after a `=`
        if let Some(open) = t.rfind('{') {
            if !t[open..].contains('}') && t[..open].trim_end().ends_with('=') {
                return false;
            }
        }
        let line = t.trim_start();
        return ["let ", "const ", "public ", "fn "].iter().any(|k| line.starts_with(k)) || line.contains("fn ");
    }
    false
}

/// the type names a document declares: its structs, enums and `type Name = ...` aliases
fn declared_type_items(tokens: &[spg_lexer::Token], text: &str) -> Vec<Json> {
    use spg_lexer::TokenKind as T;
    use crate::navigate::{declarations, Kind};
    let mut out = Vec::new();
    for d in declarations(tokens) {
        if d.owner.is_some() {
            continue;
        }
        let kind = match d.kind {
            Kind::Struct => 22,
            Kind::Enum => 13,
            _ => continue,
        };
        let mut it = Json::obj(vec![("label", Json::Str(d.name.clone())), ("kind", Json::int(kind)), ("detail", Json::Str(format!("type {}", d.name)))]);
        if let Some(md) = crate::docs::item_doc(text, d.line) {
            it = with_markdown_doc(it, md);
        }
        // a generic struct or enum: `Box<T>`, the cursor in its `<>`
        out.push(with_type_snippet(it, &d.name, &d.ty));
    }
    for (i, w) in tokens.windows(3).enumerate() {
        if let [a, b, c] = w {
            if let (T::Ident(kw), T::Ident(name), T::Eq) = (&a.kind, &b.kind, &c.kind) {
                if kw == "type" {
                    // the alias shows what it stands for: `type Id = int`
                    let target = crate::signature::read_type(tokens, i + 3).0;
                    let mut it = Json::obj(vec![
                        ("label", Json::Str(name.clone())),
                        ("kind", Json::int(25)),
                        ("detail", Json::Str(format!("type {} = {}", name, target))),
                    ]);
                    if let Some(md) = crate::docs::item_doc(text, b.line) {
                        it = with_markdown_doc(it, md);
                    }
                    out.push(it);
                }
            }
        }
    }
    out
}

/// the files a document imports from: `use (...) from "x"` and `attach "x"` (a native library has no
/// source here, so it reads as nothing), resolved from the document's folder
fn import_paths(dir: Option<PathBuf>, tokens: &[spg_lexer::Token]) -> Vec<PathBuf> {
    use spg_lexer::TokenKind as T;
    let Some(dir) = dir else { return Vec::new() };
    let mut out: Vec<PathBuf> = crate::navigate::use_clauses(tokens).into_iter().map(|(_, path)| dir.join(path)).collect();
    for w in tokens.windows(2) {
        if let [a, b] = w {
            if let (T::Attach, T::Str(f)) = (&a.kind, &b.kind) {
                out.push(dir.join(f));
            }
        }
    }
    out
}

const SORT_OWN: &str = "0";
const SORT_IMPORTED: &str = "1";
const SORT_BUILTIN: &str = "2";
const SORT_NAMESPACE: &str = "3";
const SORT_KEYWORD: &str = "4";
const SORT_TYPE: &str = "5";

fn with_sort(item: Json, group: &str) -> Json {
    match item {
        Json::Obj(mut pairs) => {
            pairs.push(("sortText".to_string(), Json::str(group)));
            Json::Obj(pairs)
        }
        other => other,
    }
}

/// true when the token at `at` sits inside a `struct { .. }` body: the braces before it are
/// tracked, and the one that opened a struct counts
fn inside_struct_body(tokens: &[spg_lexer::Token], at: usize) -> bool {
    use spg_lexer::TokenKind as T;
    let mut stack: Vec<bool> = Vec::new();
    for (i, t) in tokens.iter().enumerate().take(at) {
        match t.kind {
            T::LBrace => {
                let opens_struct = i >= 2 && matches!(tokens[i - 1].kind, T::Ident(_)) && tokens[i - 2].kind == T::Struct;
                stack.push(opens_struct);
            }
            T::RBrace => {
                stack.pop();
            }
            _ => {}
        }
    }
    stack.iter().any(|&s| s)
}

/// every .spg under the project folder: at most four levels deep and 2000 files, and
/// `target`, `node_modules` and hidden folders are skipped
fn project_spg_files(root: &std::path::Path) -> Vec<PathBuf> {
    fn walk(dir: &std::path::Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth > 4 || out.len() >= 2000 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if p.is_dir() {
                if !name.starts_with('.') && name != "target" && name != "node_modules" {
                    walk(&p, depth + 1, out);
                }
            } else if p.extension().and_then(|e| e.to_str()) == Some("spg") {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, 0, &mut out);
    out
}

/// the base name of a type as the declarations spell it: `Box` for `Box<float>`.
/// None for anything else (a union, a function type, a builtin with a space)
fn type_base(ty: &str) -> Option<&str> {
    let ty = ty.trim();
    let end = ty.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(ty.len());
    let (name, rest) = ty.split_at(end);
    if name.is_empty() || !(rest.is_empty() || rest.starts_with('<')) {
        return None;
    }
    Some(name)
}

/// the name a compiler "did you mean 'x'?" suggests, if the message has one
fn did_you_mean(message: &str) -> Option<&str> {
    let rest = message.split("did you mean '").nth(1)?;
    rest.split("'?").next()
}

/// the identifier an "undefined variable 'x'" or "undefined function 'x'" message names
fn misspelled_name(message: &str) -> Option<&str> {
    let rest = message.split("undefined ").nth(1)?;
    rest.split_once('\'')?.1.split('\'').next()
}

/// the text under a single-line LSP range (its columns count UTF-16 units)
fn range_text(lines: &[&str], range: &Json) -> Option<String> {
    let start = range.get("start")?;
    let end = range.get("end")?;
    if start.get("line")?.as_f64()? != end.get("line")?.as_f64()? {
        return None;
    }
    let line = lines.get(start.get("line")?.as_f64()? as usize)?;
    // turn a UTF-16 column into a char index of this line
    let char_at = |units: usize| {
        let mut acc = 0;
        for (i, c) in line.chars().enumerate() {
            if acc >= units {
                return i;
            }
            acc += c.len_utf16();
        }
        line.chars().count()
    };
    let s = char_at(start.get("character")?.as_f64()? as usize);
    let e = char_at(end.get("character")?.as_f64()? as usize);
    Some(line.chars().skip(s).take(e.saturating_sub(s)).collect())
}

/// true when some file of the scope declares `name`
fn declared_in(scope: &[(String, Vec<spg_lexer::Token>, String)], name: &str) -> bool {
    scope.iter().any(|(_, tokens, _)| crate::refs::declares(tokens, name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn frame(v: &Json) -> String {
        let s = v.to_string();
        format!("Content-Length: {}\r\n\r\n{}", s.len(), s)
    }

    /// drives the server with `msgs`, returns every JSON message it wrote
    fn session(msgs: Vec<Json>) -> (i32, Vec<Json>) {
        let input: String = msgs.iter().map(frame).collect();
        let mut out: Vec<u8> = Vec::new();
        let code = run(Cursor::new(input.into_bytes()), &mut out);
        let text = String::from_utf8(out).unwrap();
        let mut replies = Vec::new();
        let mut rest = text.as_str();
        while let Some(i) = rest.find("\r\n\r\n") {
            let len: usize = rest[..i].trim_start_matches("Content-Length:").trim().parse().unwrap();
            let body = &rest[i + 4..i + 4 + len];
            replies.push(Json::parse(body).unwrap());
            rest = &rest[i + 4 + len..];
        }
        (code, replies)
    }

    fn req(id: i64, method: &str, params: Json) -> Json {
        Json::obj(vec![("jsonrpc", Json::str("2.0")), ("id", Json::int(id)), ("method", Json::str(method)), ("params", params)])
    }
    fn note(method: &str, params: Json) -> Json {
        Json::obj(vec![("jsonrpc", Json::str("2.0")), ("method", Json::str(method)), ("params", params)])
    }

    #[test]
    fn handshake_and_clean_exit() {
        let (code, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            req(2, "shutdown", Json::Null),
            note("exit", Json::Null),
        ]);
        assert_eq!(code, 0);
        assert_eq!(out[0].get("id").unwrap().as_f64(), Some(1.0));
        assert!(out[0].get("result").unwrap().get("capabilities").is_some());
    }

    #[test]
    fn exit_without_shutdown_is_error_code() {
        let (code, _) = session(vec![note("exit", Json::Null)]);
        assert_eq!(code, 1);
    }

    #[test]
    fn unknown_request_gets_method_not_found() {
        let (_, out) = session(vec![req(7, "nope/nada", Json::Null), note("exit", Json::Null)]);
        assert_eq!(out[0].get("error").unwrap().get("code").unwrap().as_f64(), Some(-32601.0));
    }

    #[test]
    fn members_of_a_struct_two_files_away_are_offered() {
        // main attaches eui.spg, which attaches math.spg: EuiMath is declared two files away
        let (f, uri) = tmp_file("two_files", "");
        let lib = f.parent().unwrap().join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join("math.spg"), "public struct EuiMath {\n    fn spin() -> int { return 42 }\n}\n").unwrap();
        std::fs::write(
            lib.join("eui.spg"),
            "attach \"./math.spg\"\npublic struct Eui {\n    math: EuiMath\n}\npublic const eui: Eui = Eui { math: EuiMath {} }\n",
        )
        .unwrap();
        let buffer = "attach \"./lib/eui.spg\"\neui.math.\n";
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(buffer)), ("version", Json::int(1))]))])),
            req(9, "textDocument/completion", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(1)), ("character", Json::int(9))])),
            ])),
            note("exit", Json::Null),
        ]);
        let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(9.0)).unwrap();
        let labels: Vec<&str> = resp.get("result").unwrap().as_array().unwrap().iter()
            .filter_map(|i| i.get("label").and_then(Json::as_str)).collect();
        assert!(labels.contains(&"spin"), "eui.math. should offer spin, got {:?}", labels);
    }

    #[test]
    fn outline_folding_and_highlight_answer_over_the_wire() {
        let uri = "file:///outline_wired.spg";
        let text = "struct P {\n    x: int\n}\nfn main() -> int {\n    let v = 1\n    return v\n}\n";
        let doc = Json::obj(vec![("uri", Json::str(uri))]);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(2, "textDocument/documentSymbol", Json::obj(vec![("textDocument", doc.clone())])),
            req(3, "textDocument/foldingRange", Json::obj(vec![("textDocument", doc.clone())])),
            // line 5 (0-based 5) is `    return v`; character 11 is on the `v`
            req(4, "textDocument/documentHighlight", Json::obj(vec![
                ("textDocument", doc.clone()),
                ("position", Json::obj(vec![("line", Json::int(5)), ("character", Json::int(11))])),
            ])),
            note("exit", Json::Null),
        ]);
        let result = |id: f64| out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(id)).unwrap().get("result").unwrap().clone();

        let symbols = result(2.0);
        let names: Vec<&str> = symbols.as_array().unwrap().iter().filter_map(|s| s.get("name").and_then(Json::as_str)).collect();
        assert_eq!(names, vec!["P", "main"], "{:?}", names);

        assert_eq!(result(3.0).as_array().unwrap().len(), 2, "struct P and fn main both span lines");

        let highlights = result(4.0);
        assert_eq!(highlights.as_array().unwrap().len(), 2, "`v` is declared and used: {:?}", highlights);
    }

    #[test]
    fn inlay_hints_and_workspace_symbols_answer_over_the_wire() {
        let uri = "file:///inlay_wired.spg";
        let text = "struct P {\n    x: int\n}\nfn main() -> int {\n    let v = 1\n    return v\n}\n";
        let doc = Json::obj(vec![("uri", Json::str(uri))]);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(2, "textDocument/inlayHint", Json::obj(vec![
                ("textDocument", doc.clone()),
                ("range", Json::obj(vec![
                    ("start", Json::obj(vec![("line", Json::int(0)), ("character", Json::int(0))])),
                    ("end", Json::obj(vec![("line", Json::int(10)), ("character", Json::int(0))])),
                ])),
            ])),
            req(3, "workspace/symbol", Json::obj(vec![("query", Json::str("ma"))])),
            note("exit", Json::Null),
        ]);
        let result = |id: f64| out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(id)).unwrap().get("result").unwrap().clone();

        let hints = result(2.0);
        let labels: Vec<&str> = hints.as_array().unwrap().iter().filter_map(|h| h.get("label").and_then(Json::as_str)).collect();
        assert_eq!(labels, vec![": int"], "`let v = 1` gets its type: {:?}", labels);

        let symbols = result(3.0);
        let names: Vec<&str> = symbols.as_array().unwrap().iter().filter_map(|s| s.get("name").and_then(Json::as_str)).collect();
        assert_eq!(names, vec!["main"], "the query matches `main` only: {:?}", names);
    }

    #[test]
    fn references_and_rename_reach_every_open_file_of_the_scope() {
        let a = "file:///refs_a.spg";
        let b = "file:///refs_b.spg";
        let text_a = "fn helper() -> int {\n    return 1\n}\n";
        let text_b = "fn other() -> int {\n    return helper()\n}\n";
        let open = |uri: &str, text: &str| note("textDocument/didOpen", Json::obj(vec![(
            "textDocument", Json::obj(vec![("uri", Json::str(uri)), ("text", Json::str(text)), ("version", Json::int(1))]))]));
        // the cursor sits on `helper` in its declaration: line 0, character 3
        let at = |uri: &str| Json::obj(vec![
            ("textDocument", Json::obj(vec![("uri", Json::str(uri))])),
            ("position", Json::obj(vec![("line", Json::int(0)), ("character", Json::int(3))])),
        ]);
        let rename = |id: i64, new_name: &str| req(id, "textDocument/rename", Json::obj(vec![
            ("textDocument", Json::obj(vec![("uri", Json::str(a))])),
            ("position", Json::obj(vec![("line", Json::int(0)), ("character", Json::int(3))])),
            ("newName", Json::str(new_name)),
        ]));
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            open(a, text_a),
            open(b, text_b),
            req(2, "textDocument/references", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(a))])),
                ("position", Json::obj(vec![("line", Json::int(0)), ("character", Json::int(3))])),
                ("context", Json::obj(vec![("includeDeclaration", Json::Bool(true))])),
            ])),
            req(3, "textDocument/prepareRename", at(a)),
            rename(4, "assist"),
            rename(5, "let"),
            note("exit", Json::Null),
        ]);
        let result = |id: f64| out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(id)).unwrap().clone();

        let refs = result(2.0).get("result").unwrap().clone();
        assert_eq!(refs.as_array().unwrap().len(), 2, "the declaration in a and the call in b: {:?}", refs);

        let prepared = result(3.0).get("result").unwrap().clone();
        assert_eq!(prepared.get("placeholder").and_then(Json::as_str), Some("helper"));

        let edit = result(4.0).get("result").unwrap().clone();
        let changes = edit.get("changes").unwrap();
        match changes {
            Json::Obj(files) => assert_eq!(files.len(), 2, "both open files change: {:?}", files),
            other => panic!("changes should be an object, got {:?}", other),
        }

        let refused = result(5.0);
        assert!(refused.get("error").is_some(), "`let` is a keyword and must be refused: {:?}", refused);
    }

    #[test]
    fn references_and_workspace_symbols_see_project_files_that_are_not_open() {
        let dir = std::env::temp_dir().join(format!("spg_lsp_project_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.spg");
        let b = dir.join("b.spg");
        std::fs::write(&a, "fn helper() -> int {\n    return 1\n}\n").unwrap();
        std::fs::write(&b, "fn other() -> int {\n    return helper()\n}\n").unwrap();
        let a_uri = crate::uri::path_to_uri(&a);
        let root_uri = crate::uri::path_to_uri(&dir);
        let a_text = std::fs::read_to_string(&a).unwrap();
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![("rootUri", Json::str(&root_uri))])),
            // only a.spg is open: b.spg is found through the project folder
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&a_uri)), ("text", Json::str(&a_text)), ("version", Json::int(1))]))])),
            req(2, "textDocument/references", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&a_uri))])),
                ("position", Json::obj(vec![("line", Json::int(0)), ("character", Json::int(3))])),
                ("context", Json::obj(vec![("includeDeclaration", Json::Bool(true))])),
            ])),
            req(3, "workspace/symbol", Json::obj(vec![("query", Json::str("other"))])),
            note("exit", Json::Null),
        ]);
        let _ = std::fs::remove_dir_all(&dir);
        let result = |id: f64| out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(id)).unwrap().get("result").unwrap().clone();

        let refs = result(2.0);
        let list = refs.as_array().unwrap();
        assert_eq!(list.len(), 2, "the declaration in a and the call in the unopened b: {:?}", refs);
        let in_b = list.iter().any(|r| r.get("uri").and_then(Json::as_str).unwrap_or("").ends_with("b.spg"));
        assert!(in_b, "b.spg is not open, but it must be in the references: {:?}", refs);

        let symbols = result(3.0);
        let names: Vec<&str> = symbols.as_array().unwrap().iter().filter_map(|s| s.get("name").and_then(Json::as_str)).collect();
        assert_eq!(names, vec!["other"], "the search reaches the project too: {:?}", names);
    }

    #[test]
    fn a_file_name_in_attach_links_to_the_file() {
        // both files share one folder, so `attach "lib.spg"` names a real neighbour
        let dir = std::env::temp_dir().join(format!("spg-lsp-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("lib.spg"), "let v = 1\n").unwrap();
        let main = dir.join("main.spg");
        let text = "attach \"lib.spg\"\n";
        std::fs::write(&main, text).unwrap();
        let main_uri = crate::uri::path_to_uri(&main);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&main_uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(2, "textDocument/documentLink", Json::obj(vec![("textDocument", Json::obj(vec![("uri", Json::str(&main_uri))]))])),
            note("exit", Json::Null),
        ]);
        let _ = std::fs::remove_dir_all(&dir);
        let links = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(2.0)).unwrap().get("result").unwrap().clone();
        let list = links.as_array().unwrap();
        assert_eq!(list.len(), 1, "one link for the attached file: {:?}", links);
        let target = list[0].get("target").and_then(Json::as_str).unwrap();
        assert!(target.ends_with("lib.spg"), "{}", target);
    }

    #[test]
    fn did_you_mean_reaches_the_editor_and_becomes_a_quick_fix() {
        // the analysis needs a real path, like the other diagnostic tests
        let text = "let total = 1\nprint(totl)\n";
        let (_f, uri_owned) = tmp_file("quickfix", text);
        let uri = uri_owned.as_str();
        let pos = |line: i64, character: i64| Json::obj(vec![("line", Json::int(line)), ("character", Json::int(character))]);
        let span = |line: i64, from: i64, to: i64| Json::obj(vec![("start", pos(line, from)), ("end", pos(line, to))]);
        let doc = Json::obj(vec![("uri", Json::str(uri))]);
        // the diagnostic as the editor echoes it back: `totl` on line 1, characters 6 to 10
        let diagnostic = Json::obj(vec![
            ("range", span(1, 6, 10)),
            ("message", Json::str("undefined variable 'totl'\n= help: did you mean 'total'?")),
            ("severity", Json::int(1)),
            ("source", Json::str("spg")),
        ]);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(2, "textDocument/codeAction", Json::obj(vec![
                ("textDocument", doc.clone()),
                ("range", span(1, 6, 10)),
                ("context", Json::obj(vec![("diagnostics", Json::Arr(vec![diagnostic.clone()]))])),
            ])),
            // the same diagnostic over `print` (characters 0 to 5): not the misspelled name, so no fix
            req(3, "textDocument/codeAction", Json::obj(vec![
                ("textDocument", doc.clone()),
                ("range", span(1, 0, 5)),
                ("context", Json::obj(vec![("diagnostics", Json::Arr(vec![Json::obj(vec![
                    ("range", span(1, 0, 5)),
                    ("message", Json::str("undefined variable 'totl'\n= help: did you mean 'total'?")),
                ])]))])),
            ])),
            note("exit", Json::Null),
        ]);
        let result = |id: f64| out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(id)).unwrap().get("result").unwrap().clone();

        // the compiler's help line reaches the editor inside the published diagnostic
        let published = out.iter().find(|m| m.get("method").and_then(Json::as_str) == Some("textDocument/publishDiagnostics")).unwrap();
        let message = published.get("params").unwrap().get("diagnostics").unwrap().as_array().unwrap()[0].get("message").and_then(Json::as_str).unwrap().to_string();
        assert!(message.contains("did you mean 'total'"), "{}", message);

        let fixes = result(2.0);
        let list = fixes.as_array().unwrap();
        assert_eq!(list.len(), 1, "one quick fix: {:?}", fixes);
        assert_eq!(list[0].get("title").and_then(Json::as_str), Some("Change to 'total'"));
        let edit = list[0].get("edit").and_then(|e| e.get("changes")).and_then(|c| c.get(uri)).and_then(Json::as_array).unwrap();
        assert_eq!(edit[0].get("newText").and_then(Json::as_str), Some("total"));

        assert!(result(3.0).as_array().unwrap().is_empty(), "the range is not the misspelled name");
    }

    fn hover_of(out: &[Json], id: f64) -> String {
        let result = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(id)).unwrap().get("result").unwrap().clone();
        result.get("contents").and_then(|c| c.get("value")).and_then(Json::as_str).unwrap_or("").to_string()
    }

    #[test]
    fn hover_on_a_call_shows_the_item_doc_under_its_signature() {
        let text = "/// Adds two numbers.\nfn add(a: int, b: int) -> int { return a + b }\nlet r = add(1, 2)\n";
        let (_f, uri) = tmp_file("docitem", text);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            // `add` in the call on line 3 (0-based 2), character 8
            req(2, "textDocument/hover", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(2)), ("character", Json::int(8))])),
            ])),
            note("exit", Json::Null),
        ]);
        let md = hover_of(&out, 2.0);
        assert!(md.contains("Adds two numbers."), "the `///` doc is shown: {}", md);
        assert!(md.contains("add("), "the signature is still there: {}", md);
    }

    #[test]
    fn hover_on_an_attached_file_name_shows_that_files_doc() {
        let dir = std::env::temp_dir().join(format!("spg-lsp-docs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("lib.spg"), "//! Helpers for math.\n\nfn twice(n: int) -> int { return n * 2 }\n").unwrap();
        let main = dir.join("main.spg");
        let text = "attach \"lib.spg\"\n";
        std::fs::write(&main, text).unwrap();
        let main_uri = crate::uri::path_to_uri(&main);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&main_uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            // the file name inside the quotes: line 0, character 9
            req(2, "textDocument/hover", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&main_uri))])),
                ("position", Json::obj(vec![("line", Json::int(0)), ("character", Json::int(9))])),
            ])),
            note("exit", Json::Null),
        ]);
        let _ = std::fs::remove_dir_all(&dir);
        let md = hover_of(&out, 2.0);
        assert!(md.contains("lib.spg"), "{}", md);
        assert!(md.contains("Helpers for math."), "the file's `//!` doc is shown: {}", md);
    }

    #[test]
    fn completion_of_a_user_function_carries_its_doc_as_markdown() {
        let text = "/// Adds two numbers.\nfn add(a: int, b: int) -> int { return a + b }\nad\n";
        let (_f, uri) = tmp_file("completiondoc", text);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            // the cursor is at the end of `ad` on line 3 (0-based 2)
            req(2, "textDocument/completion", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(2)), ("character", Json::int(2))])),
            ])),
            note("exit", Json::Null),
        ]);
        let result = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(2.0)).unwrap().get("result").unwrap().clone();
        let items = result.as_array().unwrap();
        let add = items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("add")).expect("add is offered");
        let doc = add.get("documentation").expect("the user function has a doc");
        assert_eq!(doc.get("kind").and_then(Json::as_str), Some("markdown"));
        assert!(doc.get("value").and_then(Json::as_str).unwrap_or("").contains("Adds two numbers."));
    }

    #[test]
    fn type_definition_goes_from_a_value_to_its_struct() {
        let text = "struct Point {\n    x: int\n}\nfn show(p: Point) -> int { return p.x }\n";
        let (_f, uri) = tmp_file("typedef", text);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            // `p` in `p.x` on line 4 (0-based 3), character 34: its type is `Point`
            req(2, "textDocument/typeDefinition", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(3)), ("character", Json::int(34))])),
            ])),
            // `Point` in its own declaration is its own type
            req(3, "textDocument/typeDefinition", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(0)), ("character", Json::int(8))])),
            ])),
            note("exit", Json::Null),
        ]);
        let result = |id: f64| out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(id)).unwrap().get("result").unwrap().clone();
        let start_of = |r: &Json| r.get("range").and_then(|x| x.get("start")).and_then(|p| p.get("line")).and_then(Json::as_f64).unwrap();
        let col_of = |r: &Json| r.get("range").and_then(|x| x.get("start")).and_then(|p| p.get("character")).and_then(Json::as_f64).unwrap();

        let from_value = result(2.0);
        assert_eq!((start_of(&from_value), col_of(&from_value)), (0.0, 7.0), "the struct `Point` on line 1: {:?}", from_value);
        let from_struct = result(3.0);
        assert_eq!((start_of(&from_struct), col_of(&from_struct)), (0.0, 7.0), "a struct is its own type: {:?}", from_struct);
    }

    #[test]
    fn type_base_reads_the_name_and_skips_unions() {
        assert_eq!(type_base("Box<float>"), Some("Box"));
        assert_eq!(type_base("Point"), Some("Point"));
        assert_eq!(type_base("int | string"), None);
        assert_eq!(type_base("fn(int) -> int"), None);
        assert_eq!(type_base(""), None);
    }

    #[test]
    fn a_type_error_underlines_the_whole_expression_like_the_cli() {
        // the CLI puts `^~~~~~` under `"dois"` (6 characters, quotes included)
        let text = "fn add(a: int, b: int) -> int { return a + b }\nlet r = add(1, \"dois\")\n";
        let (_f, uri) = tmp_file("span", text);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            note("exit", Json::Null),
        ]);
        let published = out.iter().find(|m| m.get("method").and_then(Json::as_str) == Some("textDocument/publishDiagnostics")).unwrap();
        let diags = published.get("params").unwrap().get("diagnostics").unwrap().as_array().unwrap();
        let arg = diags.iter().find(|d| d.get("message").and_then(Json::as_str).unwrap_or("").contains("argument")).expect("the argument error is published");
        let range = arg.get("range").unwrap();
        let ch = |k: &str| range.get(k).and_then(|p| p.get("character")).and_then(Json::as_f64).unwrap();
        // line 2 (0-based 1): `"dois"` runs from character 15 to 21
        assert_eq!((ch("start"), ch("end")), (15.0, 21.0), "{:?}", range);
    }

    #[test]
    fn attached_standard_namespaces_are_offered_and_only_public_members_after_the_dot() {
        std::env::set_var("SPG_STD", concat!(env!("CARGO_MANIFEST_DIR"), "/../../stdlib"));
        let text = "attach #cmp\ncm\ncmp.\n";
        let (_f, uri) = tmp_file("stdns", text);
        let at = |line: i64, character: i64| Json::obj(vec![
            ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
            ("position", Json::obj(vec![("line", Json::int(line)), ("character", Json::int(character))])),
        ]);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            // `cm` on line 2: the namespace of the attached module is among the names
            req(2, "textDocument/completion", at(1, 2)),
            // right after `cmp.` on line 3: the public functions, not the private ones
            req(3, "textDocument/completion", at(2, 4)),
            note("exit", Json::Null),
        ]);
        let items = |id: f64| out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(id)).unwrap().get("result").unwrap().as_array().unwrap().clone();
        let label = |i: &Json| i.get("label").and_then(Json::as_str).unwrap_or("").to_string();

        let names = items(2.0);
        let ns = names.iter().find(|i| label(i) == "cmp").unwrap_or_else(|| panic!("cmp is offered among the names"));
        assert_eq!(ns.get("kind").and_then(Json::as_f64), Some(9.0), "a namespace is kind 9");

        let members = items(3.0);
        let labels: Vec<String> = members.iter().map(label).collect();
        assert!(labels.contains(&"nearInt".to_string()), "a public function is offered: {:?}", labels);
        assert!(!labels.contains(&"matchFrom".to_string()), "a private function is not: {:?}", labels);
    }

    /// the completion items at a position of a document with this text, sent over the wire
    #[test]
    fn keywords_carry_their_one_line_doc() {
        let items = completion_of("snip-kw", "let a = 1\n\n", 1, 0);
        let w = item_labeled(&items, "while").expect("while is offered");
        assert_eq!(w.get("detail").and_then(Json::as_str), Some("keyword"));
        assert!(w.get("documentation").and_then(Json::as_str).unwrap_or("").contains("repeats"));
    }

    #[test]
    fn a_let_shows_its_inferred_type_as_detail() {
        let items = completion_of("snip-let-ty", "fn add(a: int, b: int) -> int { return a + b }\nlet n = 5\nlet r = add(1, 2)\nlet s = \"a\"\n\n", 4, 0);
        assert_eq!(item_labeled(&items, "n").and_then(|i| i.get("detail")).and_then(Json::as_str), Some("int"));
        assert_eq!(item_labeled(&items, "r").and_then(|i| i.get("detail")).and_then(Json::as_str), Some("int"));
        assert_eq!(item_labeled(&items, "s").and_then(|i| i.get("detail")).and_then(Json::as_str), Some("string"));
        let n = item_labeled(&items, "n").unwrap();
        assert!(insert_of(n).is_none(), "a plain variable is inserted as its name");
    }

    #[test]
    fn a_let_bound_to_a_lambda_is_called_with_its_signature_as_detail() {
        let items = completion_of("snip-let-fn", "let f = fn(x: int) -> int { return x }\n\n", 1, 0);
        let f = item_labeled(&items, "f").expect("f is offered");
        assert_eq!(insert_of(f).as_deref(), Some("f($1)"));
        assert_eq!(f.get("detail").and_then(Json::as_str), Some("f(x: int) -> int"));
    }

    #[test]
    fn a_parameter_of_function_type_is_called_and_a_plain_one_is_not() {
        let items = completion_of("snip-param-fn", "fn apply(g: fn(int) -> int, n: int) -> int { return n }\n\n", 1, 0);
        let g = item_labeled(&items, "g").expect("g is offered");
        assert_eq!(insert_of(g).as_deref(), Some("g($1)"));
        let n = item_labeled(&items, "n").expect("n is offered");
        assert!(insert_of(n).is_none());
    }

    /// the completion items of a document that imports `lib.spg` (written next to it)
    fn completion_with_lib(name: &str, main: &str, lib: &str, line: i64, character: i64) -> Vec<Json> {
        let (f, uri) = tmp_file(name, main);
        std::fs::write(f.parent().unwrap().join("lib.spg"), lib).unwrap();
        let at = Json::obj(vec![
            ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
            ("position", Json::obj(vec![("line", Json::int(line)), ("character", Json::int(character))])),
        ]);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(main)), ("version", Json::int(1))]))])),
            req(2, "textDocument/completion", at),
            note("exit", Json::Null),
        ]);
        out.iter()
            .find(|m| m.get("id").and_then(Json::as_f64) == Some(2.0))
            .unwrap()
            .get("result")
            .unwrap()
            .as_array()
            .unwrap()
            .clone()
    }

    #[test]
    fn a_generic_struct_or_enum_in_a_type_slot_gets_its_angle_brackets_with_the_cursor_in_them() {
        let text = "struct Box<T> {\n    value: T\n}\nstruct Pair<A, B> {\n    a: A\n}\nstruct Plain {\n    x: int\n}\nlet p: \n";
        let items = completion_of("snip-type-generic", text, 9, 7);
        assert_eq!(insert_of(item_labeled(&items, "Box").unwrap()).as_deref(), Some("Box<${1:T}>"));
        assert_eq!(insert_of(item_labeled(&items, "Pair").unwrap()).as_deref(), Some("Pair<${1:A}, ${2:B}>"));
        assert!(insert_of(item_labeled(&items, "Plain").unwrap()).is_none(), "no parameters, no brackets");
    }

    #[test]
    fn a_type_alias_shows_what_it_stands_for_and_its_doc() {
        let text = "/// an identifier\ntype Id = int\n\nlet p: \n";
        let items = completion_of("snip-alias", text, 3, 7);
        let id = item_labeled(&items, "Id").expect("the alias is offered in a type slot");
        assert_eq!(id.get("detail").and_then(Json::as_str), Some("type Id = int"));
        assert!(id.get("documentation").and_then(|d| d.get("value")).and_then(Json::as_str).unwrap_or("").contains("identifier"));
    }

    #[test]
    fn an_imported_generic_struct_and_alias_are_offered_in_a_type_slot() {
        let lib = "public struct Box<T> {\n    value: T\n}\npublic type Num = int\n";
        let items = completion_with_lib("snip-type-import", "attach \"lib.spg\"\nlet p: \n", lib, 1, 7);
        assert_eq!(insert_of(item_labeled(&items, "Box").expect("Box is offered")).as_deref(), Some("Box<${1:T}>"));
        let num = item_labeled(&items, "Num").expect("the alias is offered");
        assert_eq!(num.get("kind").and_then(Json::as_f64), Some(25.0));
    }

    #[test]
    fn a_block_doc_shows_in_completion_like_a_line_doc() {
        let text = "/**\n * Adds two numbers.\n */\nfn add(a: int, b: int) -> int { return a + b }\n\n";
        let items = completion_of("snip-block-doc", text, 4, 0);
        let add = item_labeled(&items, "add").expect("add is offered");
        let doc = add.get("documentation").and_then(|d| d.get("value")).and_then(Json::as_str).unwrap_or("");
        assert_eq!(doc, "Adds two numbers.");
    }

    #[test]
    fn a_generic_type_of_an_alias_in_a_type_slot_gets_its_brackets() {
        let lib = "public struct Box<T> {\n    value: T\n}\n";
        let items = completion_with_lib("snip-alias-type", "attach \"lib.spg\" as g\nlet p: g.\n", lib, 1, 9);
        let b = item_labeled(&items, "Box").expect("g.Box is offered after g.");
        assert_eq!(insert_of(b).as_deref(), Some("Box<${1:T}>"));
    }

    #[test]
    fn a_let_takes_the_return_type_of_a_function_of_an_imported_file() {
        let lib = "public fn dobro(x: int) -> int { return x }\n";
        let items = completion_with_lib("snip-import-ret", "attach \"lib.spg\"\nlet r = dobro(2)\n\n", lib, 2, 0);
        let r = item_labeled(&items, "r").expect("r is offered");
        assert_eq!(r.get("detail").and_then(Json::as_str), Some("int"));
    }

    fn completion_of(name: &str, text: &str, line: i64, character: i64) -> Vec<Json> {
        let (_f, uri) = tmp_file(name, text);
        let at = Json::obj(vec![
            ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
            ("position", Json::obj(vec![("line", Json::int(line)), ("character", Json::int(character))])),
        ]);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(2, "textDocument/completion", at),
            note("exit", Json::Null),
        ]);
        out.iter()
            .find(|m| m.get("id").and_then(Json::as_f64) == Some(2.0))
            .unwrap()
            .get("result")
            .unwrap()
            .as_array()
            .unwrap()
            .clone()
    }

    fn item_labeled<'a>(items: &'a [Json], label: &str) -> Option<&'a Json> {
        items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some(label))
    }

    fn insert_of(item: &Json) -> Option<String> {
        item.get("insertText").and_then(Json::as_str).map(|s| s.to_string())
    }

    #[test]
    fn a_function_is_inserted_with_its_parentheses_and_the_cursor_inside() {
        let text = "fn add(a: int, b: int) -> int { return a + b }\n\n";
        let items = completion_of("snip-fn", text, 1, 0);
        let add = item_labeled(&items, "add").expect("add is offered");
        assert_eq!(insert_of(add).as_deref(), Some("add($1)"));
        assert_eq!(add.get("insertTextFormat").and_then(Json::as_f64), Some(2.0), "a snippet");
        let cmd = add.get("command").and_then(|c| c.get("command")).and_then(Json::as_str);
        assert_eq!(cmd, Some("editor.action.triggerParameterHints"), "the signature opens right after");
        let print = item_labeled(&items, "print").expect("print is offered");
        assert_eq!(insert_of(print).as_deref(), Some("print($1)"), "a builtin gets its call too");
    }

    #[test]
    fn a_generic_function_is_inserted_with_its_angle_brackets_then_the_call() {
        let text = "fn twice<T: Numeric>(n: T) -> T { return n }\n\n";
        let items = completion_of("snip-generic", text, 1, 0);
        let twice = item_labeled(&items, "twice").expect("twice is offered");
        assert_eq!(insert_of(twice).as_deref(), Some("twice<$1>($2)"));
    }

    #[test]
    fn a_namespace_of_this_file_is_offered_with_its_dot_and_its_members_are_not_free_names() {
        let text = "public namespace util {\n    public fn inside() -> int { return 1 }\n}\n\n";
        let items = completion_of("snip-ns-own", text, 3, 0);
        let util = item_labeled(&items, "util").expect("the public namespace is offered");
        assert_eq!(util.get("kind").and_then(Json::as_f64), Some(9.0));
        assert_eq!(insert_of(util).as_deref(), Some("util."));
        assert!(item_labeled(&items, "inside").is_none(), "a namespace member is only after `util.`");
    }

    #[test]
    fn a_namespace_and_a_generic_function_of_an_attached_file_are_offered() {
        let (f, uri) = tmp_file("snip-ns-file", "attach \"lib.spg\"\n\n");
        let dir = f.parent().unwrap().to_path_buf();
        std::fs::write(
            dir.join("lib.spg"),
            "public namespace mathx {\n    public fn sq(n: int) -> int { return n * n }\n}\npublic fn dobro<T>(x: T) -> T { return x }\n",
        )
        .unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        let at = Json::obj(vec![
            ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
            ("position", Json::obj(vec![("line", Json::int(1)), ("character", Json::int(0))])),
        ]);
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(&text)), ("version", Json::int(1))]))])),
            req(2, "textDocument/completion", at),
            note("exit", Json::Null),
        ]);
        let items = out.iter()
            .find(|m| m.get("id").and_then(Json::as_f64) == Some(2.0))
            .unwrap()
            .get("result")
            .unwrap()
            .as_array()
            .unwrap()
            .clone();
        let ns = item_labeled(&items, "mathx").expect("the namespace of the file is offered");
        assert_eq!(ns.get("kind").and_then(Json::as_f64), Some(9.0));
        assert_eq!(insert_of(ns).as_deref(), Some("mathx."), "it takes its dot");
        let dobro = item_labeled(&items, "dobro").expect("the generic function is offered");
        assert_eq!(insert_of(dobro).as_deref(), Some("dobro<$1>($2)"));
    }

    #[test]
    fn a_method_after_the_dot_is_inserted_with_its_call() {
        let text = "struct Point {\n    x: int\n\n    fn len() -> int { return me.x }\n}\nlet p: Point = Point { x: 1 }\np.\n";
        let items = completion_of("snip-method", text, 6, 2);
        let len = item_labeled(&items, "len").expect("the method is offered");
        assert_eq!(insert_of(len).as_deref(), Some("len($1)"));
        let x = item_labeled(&items, "x").expect("the field is offered");
        assert!(insert_of(x).is_none(), "a field is inserted as its name");
    }

    fn tmp_file(name: &str, body: &str) -> (PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("spg-lsp-test-{}-{}", std::process::id(), name));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("main.spg");
        std::fs::write(&f, body).unwrap();
        let u = uri::path_to_uri(&f);
        (f, u)
    }

    fn diagnostics_of(out: &[Json], uri: &str) -> Vec<Json> {
        // last publish for that uri wins
        out.iter()
            .filter(|m| m.get("method").and_then(Json::as_str) == Some("textDocument/publishDiagnostics"))
            .filter(|m| m.get("params").unwrap().get("uri").unwrap().as_str() == Some(uri))
            .last()
            .unwrap()
            .get("params").unwrap().get("diagnostics").unwrap().as_array().unwrap().clone()
    }

    #[test]
    fn reports_type_error_with_exact_range_using_unsaved_text() {
        // disk is fine. the BUFFER has the error -> overlay must win
        let (_f, uri) = tmp_file("typeerr", "let x = 1\n");
        let buffer = "let ação: int = 1\nlet y: int = \"texto\"\n";
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(buffer)), ("version", Json::int(3))]))])),
            note("exit", Json::Null),
        ]);
        let ds = diagnostics_of(&out, &uri);
        assert_eq!(ds.len(), 1, "exactly one diagnostic, got {:?}", ds.iter().map(|d| d.to_string()).collect::<Vec<_>>());
        let d = &ds[0];
        assert_eq!(d.get("severity").unwrap().as_f64(), Some(1.0));
        assert!(d.get("message").unwrap().as_str().unwrap().contains("declared type is int but value is string"));
        let start = d.get("range").unwrap().get("start").unwrap();
        assert_eq!(start.get("line").unwrap().as_f64(), Some(1.0)); // second line, 0-based
    }

    #[test]
    fn a_mismatched_annotation_is_underlined_at_its_value() {
        // the squiggle lands on `"texto"` (column 13, 0-based), not on the `let` in front of it
        let (_f, uri) = tmp_file("annrange", "let x = 1\n");
        let buffer = "let y: int = \"texto\"\n";
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(buffer)), ("version", Json::int(1))]))])),
            note("exit", Json::Null),
        ]);
        let ds = diagnostics_of(&out, &uri);
        assert_eq!(ds.len(), 1, "one diagnostic: {:?}", ds.iter().map(|d| d.to_string()).collect::<Vec<_>>());
        let start = ds[0].get("range").unwrap().get("start").unwrap();
        assert_eq!(start.get("character").unwrap().as_f64(), Some(13.0), "starts at the value");
    }

    #[test]
    fn a_library_namespace_does_not_offer_its_window_methods() {
        // `gl.window` and the presets are functions of the namespace; `clear`, `draw` and `pixel` are
        // methods of the window (`w.clear(...)`), so `gl.` does not offer them
        let labels = labels_of(&complete_at("compl_gl_namespace", "attach #gl\ngl.\n", 1, 3));
        assert!(labels.iter().any(|l| l == "window"), "missing window in {:?}", labels);
        assert!(labels.iter().any(|l| l == "lookPsx"), "missing lookPsx in {:?}", labels);
        for method in ["clear", "draw", "pixel", "nextFrame"] {
            assert!(!labels.iter().any(|l| l == method), "{} is a method, offered as a namespace function: {:?}", method, labels);
        }
    }

    /// a document that is not saved: its path is in a folder that exists, but the file itself is never written
    fn unsaved(name: &str) -> (PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("spg-lsp-test-{}-{}", std::process::id(), name));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("unsaved.spg");
        let _ = std::fs::remove_file(&f);
        let u = uri::path_to_uri(&f);
        (f, u)
    }

    /// the messages of the last diagnostics published for `uri`, after opening it with `text`
    fn messages_for_open(uri: &str, text: &str) -> Vec<String> {
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note(
                "textDocument/didOpen",
                Json::obj(vec![(
                    "textDocument",
                    Json::obj(vec![("uri", Json::str(uri)), ("text", Json::str(text)), ("version", Json::int(1))]),
                )]),
            ),
            note("exit", Json::Null),
        ]);
        diagnostics_of(&out, uri)
            .iter()
            .filter_map(|d| d.get("message").and_then(Json::as_str).map(String::from))
            .collect()
    }

    #[test]
    fn an_unsaved_document_reports_an_uninhabited_type() {
        let (file, uri) = unsaved("unsaved_e0211");
        let msgs = messages_for_open(&uri, "struct Node {\n    value: int,\n    next: Node\n}\n");
        assert!(msgs.iter().any(|m| m.contains("'Node' cannot be built")), "{:?}", msgs);
        assert!(!file.exists(), "the file is not created on disk");
    }

    #[test]
    fn an_unsaved_document_reports_a_common_type_error() {
        let (file, uri) = unsaved("unsaved_type");
        let msgs = messages_for_open(&uri, "let x: int = \"a\"\n");
        assert!(msgs.iter().any(|m| m.contains("declared type is int but value is string")), "{:?}", msgs);
        assert!(!file.exists());
    }

    #[test]
    fn a_saved_document_with_an_error_still_reports_it() {
        let (_, uri) = tmp_file("saved_type_error", "let x: int = \"a\"\n");
        let msgs = messages_for_open(&uri, "let x: int = \"a\"\n");
        assert!(msgs.iter().any(|m| m.contains("declared type is int but value is string")), "{:?}", msgs);
    }

    #[test]
    fn an_unsaved_clean_document_has_no_diagnostics() {
        let (file, uri) = unsaved("unsaved_clean");
        let msgs = messages_for_open(&uri, "struct Point {\n    x: int\n}\nlet p = Point { x: 1 }\nprint(p.x)\n");
        assert!(msgs.is_empty(), "{:?}", msgs);
        assert!(!file.exists());
    }

    #[test]
    fn enum_fields_errors_are_reported_with_their_messages() {
        // a wrong number of values, a wrong type, and a pattern that names a value: each is one error
        let (_f, uri) = tmp_file("enumfields", "let x = 1\n");
        let buffer = "enum Shape { Dot, Circle(float) }\nlet a = Shape.Circle(1.0, 2.0)\nlet b = Shape.Circle(\"big\")\nlet c = Shape.Dot(1.0)\n";
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(buffer)), ("version", Json::int(1))]))])),
            note("exit", Json::Null),
        ]);
        let messages: Vec<String> = diagnostics_of(&out, &uri)
            .iter()
            .filter_map(|d| d.get("message").and_then(Json::as_str).map(String::from))
            .collect();
        assert!(messages.iter().any(|m| m.contains("takes 1 field(s), but 2 given")), "arity: {:?}", messages);
        assert!(messages.iter().any(|m| m.contains("expects float, got string")), "type: {:?}", messages);
        assert!(messages.iter().any(|m| m.contains("takes 0 field(s), but 1 given")), "unit call: {:?}", messages);
    }

    #[test]
    fn clean_buffer_clears_and_close_publishes_empty() {
        let (_f, uri) = tmp_file("clean", "let x: int = \"bad\"\n");
        let open = |text: &str| note("textDocument/didOpen", Json::obj(vec![(
            "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))]));
        let change = note("textDocument/didChange", Json::obj(vec![
            ("textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("version", Json::int(2))])),
            ("contentChanges", Json::Arr(vec![Json::obj(vec![("text", Json::str("let x: int = 5\n"))])])),
        ]));
        let close = note("textDocument/didClose", Json::obj(vec![("textDocument", Json::obj(vec![("uri", Json::str(&uri))]))]));
        let (_, out) = session(vec![open("let x: int = \"bad\"\n"), change, close, note("exit", Json::Null)]);
        let pubs: Vec<usize> = out.iter()
            .filter(|m| m.get("method").and_then(Json::as_str) == Some("textDocument/publishDiagnostics"))
            .map(|m| m.get("params").unwrap().get("diagnostics").unwrap().as_array().unwrap().len())
            .collect();
        assert_eq!(pubs, vec![1, 0, 0], "error, then fixed, then cleared on close");
    }

    #[test]
    fn a_burst_of_keystrokes_is_analysed_once_for_the_latest_text() {
        let (_f, uri) = tmp_file("burst", "let x: int = 1\n");
        let open = note("textDocument/didOpen", Json::obj(vec![(
            "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str("let x: int = 1\n")), ("version", Json::int(1))]))]));
        // four keystrokes, each one a full-text change, all waiting in the queue at once
        let change = |version: i64, text: &str| note("textDocument/didChange", Json::obj(vec![
            ("textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("version", Json::int(version))])),
            ("contentChanges", Json::Arr(vec![Json::obj(vec![("text", Json::str(text))])])),
        ]));
        let msgs = vec![
            open,
            change(2, "let x: int = \"a\"\n"),
            change(3, "let x: int = \"ab\"\n"),
            change(4, "let x: int = \"abc\"\n"),
            change(5, "let x: int = 2\n"),
            note("exit", Json::Null),
        ];
        let (_, out) = session(msgs);
        let versions: Vec<i64> = out.iter()
            .filter(|m| m.get("method").and_then(Json::as_str) == Some("textDocument/publishDiagnostics"))
            .map(|m| m.get("params").unwrap().get("version").unwrap().as_f64().unwrap() as i64)
            .collect();
        // the open is analysed on its own. the keystrokes are analysed when the reader thread has nothing
        // queued, and on a slow scheduler (the Windows runner) that can happen between two of them: a publish
        // for an intermediate version is harmless. what must hold is that the last publish is the latest text
        // and that the versions only go up
        assert_eq!(versions.last(), Some(&5), "the last publish is always the latest version: {:?}", versions);
        assert!(versions.windows(2).all(|w| w[0] < w[1]), "versions only go up: {:?}", versions);
    }

    #[test]
    fn type_and_as_are_offered_as_keywords() {
        let labels = labels_of(&complete_at("compl_kw_type", "let a = 1\n\n", 1, 0));
        assert!(labels.iter().any(|l| l == "type"), "missing type in {:?}", labels);
        assert!(labels.iter().any(|l| l == "as"), "missing as in {:?}", labels);
    }

    #[test]
    fn a_type_slot_offers_type_names_and_not_functions() {
        let text = "struct Point {}\nfn helper() {}\nlet p: \n";
        let labels = labels_of(&complete_after_colon_typed("compl_type_slot", text, 2, 7));
        assert!(labels.iter().any(|l| l == "int"), "builtin missing in {:?}", labels);
        assert!(labels.iter().any(|l| l == "Point"), "struct missing in {:?}", labels);
        assert!(!labels.iter().any(|l| l == "helper"), "a function is not a type: {:?}", labels);
    }

    #[test]
    fn a_type_alias_is_offered_where_a_type_is_expected() {
        let text = "type Id = int\nlet x: \n";
        let labels = labels_of(&complete_after_colon_typed("compl_alias_slot", text, 1, 7));
        assert!(labels.iter().any(|l| l == "Id"), "alias missing in {:?}", labels);
    }

    #[test]
    fn type_slot_rules_are_exact() {
        assert!(is_type_slot("let x: "));
        assert!(is_type_slot("public fn f(a: "));
        assert!(is_type_slot("fn f() -> "));
        assert!(is_type_slot("let a: array<"));
        assert!(is_type_slot("type Id = "));
        // not types: a map literal's value, a comparison, an equality, a plain expression
        assert!(!is_type_slot("let m = {\"a\": "));
        assert!(!is_type_slot("let c = a < "));
        assert!(!is_type_slot("let c = a == "));
        assert!(!is_type_slot("let c = 1 + "));
    }

    #[test]
    fn show_errors_off_marker_hides_diagnostics() {
        let bad = "let a: int = \"oops\"\n";
        let (_f, uri) = tmp_file("marker", bad);
        let buffer = format!("// [showerrors-off]\n{}", bad);
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(&buffer)), ("version", Json::int(1))]))])),
            note("exit", Json::Null),
        ]);
        assert!(diagnostics_of(&out, &uri).is_empty(), "marker must hide every error");
        assert!(hides_errors("x\n  // [ShowErrors-Off]  \ny"));
        assert!(!hides_errors("let s = \"// [ShowErrors-Off]\""));
    }

    #[test]
    fn syntax_error_is_positioned() {
        let (_f, uri) = tmp_file("syntax", "let x = 1\n");
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str("let a = 1\nlet b = = 2\n")), ("version", Json::int(1))]))])),
            note("exit", Json::Null),
        ]);
        let ds = diagnostics_of(&out, &uri);
        assert_eq!(ds.len(), 1);
        assert_eq!(ds[0].get("range").unwrap().get("start").unwrap().get("line").unwrap().as_f64(), Some(1.0));
    }

    #[test]
    fn completion_offers_keywords_builtins_and_user_symbols() {
        let (_f, uri) = tmp_file("compl", "let x = 1\n");
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str("fn somaTudo(a: int) -> int { return a }\n")), ("version", Json::int(1))]))])),
            req(9, "textDocument/completion", Json::obj(vec![("textDocument", Json::obj(vec![("uri", Json::str(&uri))]))])),
            note("exit", Json::Null),
        ]);
        let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(9.0)).unwrap();
        let labels: Vec<&str> = resp.get("result").unwrap().as_array().unwrap().iter()
            .filter_map(|i| i.get("label").and_then(Json::as_str)).collect();
        for want in ["fn", "int", "print", "somaTudo"] {
            assert!(labels.contains(&want), "missing {} in completion", want);
        }
    }

    #[test]
    fn struct_methods_are_not_offered_as_free_names() {
        let (_f, uri) = tmp_file("compl_methods", "let x = 1\n");
        let text = "struct Point {\n    x: int\n\n    fn secretMethod() -> int { return me.x }\n}\nfn freeFn() -> int { return 1 }\n";
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(9, "textDocument/completion", Json::obj(vec![("textDocument", Json::obj(vec![("uri", Json::str(&uri))]))])),
            note("exit", Json::Null),
        ]);
        let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(9.0)).unwrap();
        let labels: Vec<&str> = resp.get("result").unwrap().as_array().unwrap().iter()
            .filter_map(|i| i.get("label").and_then(Json::as_str)).collect();
        assert!(labels.contains(&"Point") && labels.contains(&"freeFn"), "real declarations must still be offered");
        assert!(!labels.contains(&"secretMethod"), "a method leaked into the free-name list");
    }

    #[test]
    fn hover_explains_builtins_and_keywords() {
        let (_f, uri) = tmp_file("hover_builtin", "let x = 1\n");
        let text = "let r = @math.sqrt(4.0)\nlet t = 1 then\n";
        let at = |id: i64, line: i64, character: i64| {
            req(id, "textDocument/hover", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(line)), ("character", Json::int(character))])),
            ]))
        };
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            at(9, 0, 16),
            at(10, 1, 11),
            note("exit", Json::Null),
        ]);
        let value = |id: f64| -> String {
            let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(id)).unwrap();
            resp.get("result").unwrap().get("contents").unwrap().get("value").unwrap().as_str().unwrap().to_string()
        };
        assert!(value(9.0).contains("square root"), "builtin hover: {}", value(9.0));
        assert!(value(10.0).contains("pipe"), "keyword hover: {}", value(10.0));
    }

    #[test]
    fn completion_after_enum_dot_lists_variants_and_associated_functions() {
        let text = "enum Cor { Vermelho, Verde }\nfn Cor.padrao() -> Cor {\n    return Cor.Verde\n}\nlet c = Cor.\n";
        let items = complete_at("compl_enum", text, 4, 12);
        let labels: Vec<String> = items.iter().filter_map(|i| i.get("label").and_then(Json::as_str).map(String::from)).collect();
        assert!(labels.iter().any(|l| l == "Verde"), "variants missing: {:?}", labels);
        assert!(labels.iter().any(|l| l == "padrao"), "associated function missing: {:?}", labels);
    }

    #[test]
    fn completion_after_enum_dot_shows_the_field_types_of_variants() {
        let text = "enum Shape { Dot, Circle(float), Rect(float, string) }\nlet s = Shape.\n";
        let items = complete_at("compl_enum_fields", text, 1, 14);
        let labels = labels_of(&items);
        for v in ["Dot", "Circle", "Rect"] {
            assert!(labels.iter().any(|l| l == v), "variant {} missing: {:?}", v, labels);
        }
        let circle = items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("Circle")).expect("Circle");
        assert_eq!(circle.get("detail").and_then(Json::as_str), Some("Shape.Circle(float)"));
        assert_eq!(circle.get("insertText").and_then(Json::as_str), Some("Circle("));
        let rect = items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("Rect")).expect("Rect");
        assert_eq!(rect.get("detail").and_then(Json::as_str), Some("Shape.Rect(float, string)"));
        let dot = items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("Dot")).expect("Dot");
        assert_eq!(dot.get("detail").and_then(Json::as_str), Some("Shape.Dot"));
    }

    #[test]
    fn type_properties_offer_bits_and_array_methods() {
        let int_items = complete_at("compl_int_bits", "let x = int::\n", 0, 13);
        assert!(labels_of(&int_items).iter().any(|l| l == "bits"), "int:: lacks bits: {:?}", labels_of(&int_items));
        let arr_items = complete_at("compl_array_prop", "let a = array::\n", 0, 15);
        assert!(labels_of(&arr_items).iter().any(|l| l == "methods"), "array:: lacks methods: {:?}", labels_of(&arr_items));
    }

    #[test]
    fn methods_after_a_type_dot_offers_add_as_a_snippet() {
        let items = complete_at("compl_methods_add", "int::methods.\n", 0, 13);
        let add = items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("add"))
            .expect("int::methods. should offer add");
        assert_eq!(add.get("insertTextFormat").and_then(Json::as_f64), Some(2.0), "add is a snippet");
        let text = add.get("insertText").and_then(Json::as_str).unwrap();
        assert!(text.starts_with("add(fn ${1:name}() -> int {"), "snippet opens the declaration: {}", text);
    }

    /// needs the test binary built by native-sum: set SPG_TEST_NATIVE_SUM to its path
    #[test]
    fn completion_after_a_native_alias_lists_the_binary_functions_with_signatures() {
        let Ok(original) = std::env::var("SPG_TEST_NATIVE_SUM") else { return };
        let (f, uri) = tmp_file("compl_native", "let x = 1\n");
        std::fs::copy(&original, f.parent().unwrap().join("libnative_sum.so")).unwrap();
        // `use (sum) from "x.so" as mod`: the names of the manifest, under `mod.`
        let text = "use (sum) from \"./libnative_sum.so\" as mod\nprint(mod.)\n";
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(9, "textDocument/completion", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(1)), ("character", Json::int(10))])),
            ])),
            note("exit", Json::Null),
        ]);
        let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(9.0)).unwrap();
        let items = resp.get("result").unwrap().as_array().unwrap();
        let sum = items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("sum"))
            .unwrap_or_else(|| panic!("missing sum: {:?}", labels_of(items)));
        assert_eq!(sum.get("detail").and_then(Json::as_str), Some("sum(a: int, b: int) -> int"));
        assert_eq!(
            sum.get("documentation").and_then(Json::as_str),
            Some("adds two integers, wrapping on overflow"),
        );
    }

    /// `@string.` lists the user's methods that join the namespace, with `me` as the target,
    /// next to the builtins of the namespace
    #[test]
    fn namespace_completion_offers_the_user_methods_of_that_namespace() {
        let text = "string::methods.add(fn greet() -> string {\n    return \"hi ${me}\"\n})\nprint(@string.)\n";
        let labels = complete_at("ns_user_methods", text, 3, 14);
        let greet = labels
            .iter()
            .find(|i| i.get("label").and_then(Json::as_str) == Some("greet"))
            .unwrap_or_else(|| panic!("missing greet: {:?}", labels_of(&labels)));
        assert_eq!(greet.get("detail").and_then(Json::as_str), Some("(me: string) -> string"));
        assert!(labels.iter().any(|i| i.get("label").and_then(Json::as_str) == Some("trim")), "the builtins stay");
    }

    /// `@string.greet(...)` resolves like the method it is: hover shows its signature, and
    /// go-to-definition lands on the `fn greet` inside `string::methods.add`
    #[test]
    fn namespace_call_hover_and_definition_reach_the_user_method() {
        let text = "string::methods.add(fn greet() -> string {\n    return \"hi ${me}\"\n})\nprint(@string.greet(\"x\"))\n";
        let (_f, uri) = tmp_file("ns_hover_def", text);
        let at = |id: i64, method: &str| req(id, method, Json::obj(vec![
            ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
            // `greet` on line 4 (0-based 3), character 15
            ("position", Json::obj(vec![("line", Json::int(3)), ("character", Json::int(15))])),
        ]));
        let (_, out) = session(vec![
            req(1, "initialize", Json::obj(vec![])),
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            at(2, "textDocument/hover"),
            at(3, "textDocument/definition"),
            note("exit", Json::Null),
        ]);
        let md = hover_of(&out, 2.0);
        assert!(md.contains("greet("), "hover shows the method: {}", md);
        let def = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(3.0)).unwrap();
        let line = def.get("result").and_then(|r| r.get("range")).and_then(|r| r.get("start")).and_then(|s| s.get("line")).and_then(Json::as_f64);
        assert_eq!(line, Some(0.0), "definition is the fn greet on line 1: {:?}", def);
    }

    /// the functions of a standard library written in Spaghetti (`attach #cmp`) carry their `///` docs
    /// into the completion, like the native libraries do. needs SPG_STD (the folder with cmp.spg)
    #[test]
    fn a_standard_library_function_offers_its_doc_in_completion() {
        if std::env::var("SPG_STD").is_err() {
            return;
        }
        let labels = complete_at("std_doc_cmp", "attach #cmp\ncmp.\n", 1, 4);
        let near = labels
            .iter()
            .find(|i| i.get("label").and_then(Json::as_str) == Some("nearFloat"))
            .unwrap_or_else(|| panic!("missing nearFloat: {:?}", labels_of(&labels)));
        let doc = near.get("documentation").and_then(|d| d.get("value")).and_then(Json::as_str).unwrap_or("");
        assert_eq!(doc, "true when a and b differ by at most tol");
    }

    /// the namespace names themselves are offered while typing a name: a `namespace` of the file,
    /// and an alias made with `as`. both insert `name.` and reopen the members
    #[test]
    fn a_namespace_and_an_alias_are_offered_by_name_not_only_their_members() {
        let (_f, uri) = tmp_file("compl_namespace_names", "let x = 1\n");
        let text = "namespace tool {\n    fn f() -> int {\n        return 1\n    }\n}\n\
                    use (sum) from \"./libnative_sum.so\" as mod\n\
                    print(mo)\n\
                    print(to)\n";
        let at = |line: i64, character: i64| Json::obj(vec![
            ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
            ("position", Json::obj(vec![("line", Json::int(line)), ("character", Json::int(character))])),
        ]);
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(7, "textDocument/completion", at(6, 8)),
            req(8, "textDocument/completion", at(7, 8)),
            note("exit", Json::Null),
        ]);
        let items_of = |id: f64| -> Vec<Json> {
            out.iter()
                .find(|m| m.get("id").and_then(Json::as_f64) == Some(id))
                .unwrap()
                .get("result")
                .unwrap()
                .as_array()
                .unwrap()
                .clone()
        };
        let find = |items: &[Json], label: &str| -> Json {
            items.iter()
                .find(|i| i.get("label").and_then(Json::as_str) == Some(label))
                .cloned()
                .unwrap_or_else(|| panic!("missing {}: {:?}", label, labels_of(items)))
        };

        let for_alias = items_of(7.0);
        let alias = find(&for_alias, "mod");
        assert_eq!(alias.get("kind").and_then(Json::as_f64), Some(9.0));
        assert_eq!(alias.get("insertText").and_then(Json::as_str), Some("mod."));

        let for_namespace = items_of(8.0);
        let namespace = find(&for_namespace, "tool");
        assert_eq!(namespace.get("kind").and_then(Json::as_f64), Some(9.0));
        assert_eq!(namespace.get("insertText").and_then(Json::as_str), Some("tool."));
    }

    /// every function of the binary is offered under `mod.`, with its types in the detail
    #[test]
    fn completion_after_a_native_alias_offers_every_type_of_the_binary() {
        let Ok(original) = std::env::var("SPG_TEST_NATIVE_SUM") else { return };
        let (f, uri) = tmp_file("compl_all_types", "let x = 1\n");
        std::fs::copy(&original, f.parent().unwrap().join("libnative_sum.so")).unwrap();
        let text = "use (sum, half, is_even, tick, greet) from \"./libnative_sum.so\" as mod\nprint(mod.)\n";
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(9, "textDocument/completion", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(1)), ("character", Json::int(10))])),
            ])),
            note("exit", Json::Null),
        ]);
        let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(9.0)).unwrap();
        let items = resp.get("result").unwrap().as_array().unwrap();
        let detail = |label: &str| {
            items.iter()
                .find(|i| i.get("label").and_then(Json::as_str) == Some(label))
                .and_then(|i| i.get("detail").and_then(Json::as_str).map(str::to_string))
                .unwrap_or_else(|| panic!("missing {}: {:?}", label, labels_of(items)))
        };
        assert_eq!(detail("sum"), "sum(a: int, b: int) -> int");
        assert_eq!(detail("half"), "half(x: float) -> float");
        assert_eq!(detail("is_even"), "is_even(n: int) -> bool");
        assert_eq!(detail("tick"), "tick(n: int) -> void");
        assert_eq!(detail("greet"), "greet(name: string) -> string");
    }

    /// hover and signature help for `mod.sum` on a native binary. needs SPG_TEST_NATIVE_SUM
    #[test]
    fn hover_and_signature_help_explain_a_native_function() {
        let Ok(original) = std::env::var("SPG_TEST_NATIVE_SUM") else { return };
        let (f, uri) = tmp_file("hover_native", "let x = 1\n");
        std::fs::copy(&original, f.parent().unwrap().join("libnative_sum.so")).unwrap();
        let text = "use (sum) from \"./libnative_sum.so\" as mod\nprint(mod.sum(2, 3))\n";
        let open = note("textDocument/didOpen", Json::obj(vec![(
            "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))]));
        let at = |line: i64, character: i64| Json::obj(vec![
            ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
            ("position", Json::obj(vec![("line", Json::int(line)), ("character", Json::int(character))])),
        ]);
        let (_, out) = session(vec![
            open,
            // on `sum` in `mod.sum`
            req(8, "textDocument/hover", at(1, 11)),
            // after `mod.sum(2, ` : the second argument is active
            req(9, "textDocument/signatureHelp", at(1, 17)),
            note("exit", Json::Null),
        ]);
        let result = |id: f64| out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(id)).unwrap().get("result").unwrap().clone();

        let hover = result(8.0);
        let value = hover.get("contents").and_then(|c| c.get("value")).and_then(Json::as_str).unwrap().to_string();
        assert!(value.contains("sum(a: int, b: int) -> int"), "hover: {}", value);
        assert!(value.contains("adds two integers, wrapping on overflow"), "hover: {}", value);

        let help = result(9.0);
        let sig = &help.get("signatures").unwrap().as_array().unwrap()[0];
        assert_eq!(sig.get("label").and_then(Json::as_str), Some("sum(a: int, b: int) -> int"));
        assert_eq!(help.get("activeParameter").and_then(Json::as_f64), Some(1.0));
    }

    #[test]
    fn completion_after_alias_dot_lists_the_public_names_of_the_file() {
        let (f, uri) = tmp_file("compl_alias", "let x = 1\n");
        std::fs::write(
            f.parent().unwrap().join("util.spg"),
            "public fn dobro(n: int) -> int { return n * 2 }\nfn secret() -> int { return 1 }\npublic let limite: int = 5\n",
        )
        .unwrap();
        // `attach "util.spg" as g`: every public name, under `g.`
        let text = "attach \"util.spg\" as g\nprint(g.)\n";
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(9, "textDocument/completion", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(1)), ("character", Json::int(8))])),
            ])),
            note("exit", Json::Null),
        ]);
        let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(9.0)).unwrap();
        let labels: Vec<String> = resp.get("result").unwrap().as_array().unwrap().iter()
            .filter_map(|i| i.get("label").and_then(Json::as_str).map(String::from)).collect();
        assert!(labels.iter().any(|l| l == "dobro"), "missing dobro: {:?}", labels);
        assert!(labels.iter().any(|l| l == "limite"), "missing limite: {:?}", labels);
        assert!(!labels.iter().any(|l| l == "secret"), "leaked a private name: {:?}", labels);
    }

    #[test]
    fn completion_after_namespace_dot_lists_only_members() {
        let (_f, uri) = tmp_file("compl_ns", "let x = 1\n");
        let text = "let a: float = @math.\n";
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(9, "textDocument/completion", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(0)), ("character", Json::int(21))])),
            ])),
            req(10, "textDocument/completion", Json::obj(vec![("textDocument", Json::obj(vec![("uri", Json::str(&uri))]))])),
            note("exit", Json::Null),
        ]);
        let labels = |id: f64| -> Vec<String> {
            let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(id)).unwrap();
            resp.get("result").unwrap().as_array().unwrap().iter()
                .filter_map(|i| i.get("label").and_then(Json::as_str).map(String::from)).collect()
        };
        let after_dot = labels(9.0);
        for want in ["sqrt", "abs", "random", "pi", "e"] {
            assert!(after_dot.iter().any(|l| l == want), "missing {} after '@math.'", want);
        }
        assert!(!after_dot.iter().any(|l| l == "print" || l == "toUpper" || l == "now"), "leaked non-math items");
        let global = labels(10.0);
        for want in ["print", "len", "@math", "@time", "@array", "@into", "@string"] {
            assert!(global.iter().any(|l| l == want), "missing {} in global completion", want);
        }
        assert!(!global.iter().any(|l| l.contains('.')), "qualified names must not be offered globally");
    }

    #[test]
    fn completion_after_type_colons_lists_its_properties() {
        // `int::` offers its constants, with the value as detail; no global names leak in
        let items = complete_at("compl_int_prop", "let x = int::\n", 0, 13);
        let labels = labels_of(&items);
        assert!(labels.iter().any(|l| l == "max") && labels.iter().any(|l| l == "min"), "{:?}", labels);
        assert!(!labels.iter().any(|l| l == "print"), "global names leaked: {:?}", labels);
        let max = items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("max")).unwrap();
        assert_eq!(max.get("detail").and_then(Json::as_str), Some("9223372036854775807"));
        // `float::` has three
        let labels = labels_of(&complete_at("compl_float_prop", "let x = float::\n", 0, 15));
        for want in ["max", "min", "epsilon"] {
            assert!(labels.iter().any(|l| l == want), "missing {want}: {:?}", labels);
        }
        // every value type offers `methods`, and only that: no global names leak in
        assert!(labels_of(&items).iter().any(|l| l == "methods"), "int:: lacks methods");
        let labels = labels_of(&complete_at("compl_string_prop", "let x = string::\n", 0, 16));
        for want in ["methods", "newline", "tab", "empty", "digits", "lower", "upper"] {
            assert!(labels.iter().any(|l| l == want), "string:: lacks {}: {:?}", want, labels);
        }
        assert_eq!(labels.len(), 7, "string:: offers exactly its properties: {:?}", labels);
    }

    #[test]
    fn builtins_carry_a_one_line_description() {
        let items = complete_at("doc_math", "@math.\n", 0, 6);
        let abs = items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("abs")).expect("@math.abs is offered");
        let doc = abs.get("documentation").and_then(Json::as_str).expect("abs has a description");
        assert!(doc.contains("absolute value"), "{}", doc);
        let ns = complete_at("doc_ns", "@\n", 0, 1);
        let math = ns.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("@math")).expect("@math is offered");
        assert!(math.get("documentation").and_then(Json::as_str).is_some_and(|d| !d.is_empty()));
    }

    /// completion result items for `text` with the cursor at (line, col)
    #[test]
    fn installed_libraries_are_offered_as_names() {
        std::env::set_var("SPG_STD", concat!(env!("CARGO_MANIFEST_DIR"), "/../../stdlib"));
        let text = "attach #http\nattach #ps\nattach #terminal\n\n";
        let labels = labels_of(&complete_at("inst_names_on", text, 3, 0));
        // a native library is offered by its name; a standard module offers what it exports
        for want in ["http", "ps", "askString", "rule", "box"] {
            assert!(labels.iter().any(|l| l == want), "missing {want}: {:?}", labels);
        }
        let labels = labels_of(&complete_at("inst_names_off", "\n", 0, 0));
        assert!(!labels.iter().any(|l| l == "http" || l == "ps" || l == "askString"), "{:?}", labels);
    }

    #[test]
    fn ps_dot_lists_the_native_members() {
        // `ps` is an installed library: with the install line its members show up after `ps.`
        let labels = labels_of(&complete_at("ps_dot_on", "attach #ps\nps.\n", 1, 3));
        for member in ["run", "runFile", "version", "isAvailable"] {
            assert!(labels.iter().any(|l| l == member), "missing {member}: {:?}", labels);
        }
        // without the install line `ps.` offers nothing, and `@ps.` is not a namespace anymore
        let labels = labels_of(&complete_at("ps_dot_off", "ps.\n", 0, 3));
        assert!(!labels.iter().any(|l| l == "run"), "{:?}", labels);
        let labels = labels_of(&complete_at("ps_dot_at", "@ps.\n", 0, 4));
        assert!(!labels.iter().any(|l| l == "run"), "{:?}", labels);
    }

    #[test]
    fn me_is_offered_only_inside_a_struct_body() {
        let inside = complete_at("compl_me_in", "struct Pt {\n    x: int\n    fn len() {\n        \n    }\n}\n", 3, 8);
        assert!(labels_of(&inside).iter().any(|l| l == "me"));
        let outside = complete_at("compl_me_out", "let a = 1\n\n", 1, 0);
        assert!(!labels_of(&outside).iter().any(|l| l == "me"));
    }

    #[test]
    fn sized_and_f32_types_offer_their_properties_after_colons() {
        // every type that takes methods offers its constants and `methods` after `::`; the aliases
        // `i64` and `f64` are the same types as `int` and `float`, so they offer the same list
        let cases: [(&str, &[&str]); 7] = [
            ("i8", &["max", "min", "bits", "methods"]),
            ("u64", &["max", "min", "bits", "methods"]),
            ("u16", &["max", "min", "bits", "methods"]),
            ("f32", &["max", "min", "epsilon", "inf", "nan", "methods"]),
            ("i64", &["max", "min", "bits", "methods"]),
            ("f64", &["max", "epsilon", "methods"]),
            ("bool", &["methods"]),
        ];
        for (ty, wants) in cases {
            let text = format!("let x = {}::\n", ty);
            let col = (text.find("::").unwrap() + 2) as i64;
            let labels = labels_of(&complete_at(&format!("compl_prop_{}", ty), &text, 0, col));
            for want in wants {
                assert!(labels.iter().any(|l| l == want), "{}:: lacks {}: {:?}", ty, want, labels);
            }
        }
    }

    #[test]
    fn a_sized_method_body_offers_me_and_the_method_after_a_value() {
        // inside `i8::methods.add(fn ...) { }` the value itself is `me`
        let inside = complete_at("compl_me_sized", "i8::methods.add(fn lol() -> i8 {\n    \n})\n", 1, 4);
        assert!(labels_of(&inside).iter().any(|l| l == "me"), "me missing in an i8 method: {:?}", labels_of(&inside));
        // and the method is offered after a value of that type, as the user's own method
        let after = complete_at(
            "compl_sized_dot",
            "i8::methods.add(fn lol() -> i8 { return me })\nlet x: i8 = 5\nx.\n",
            2,
            2,
        );
        assert!(labels_of(&after).iter().any(|l| l == "lol"), "i8 value lacks lol: {:?}", labels_of(&after));
    }

    #[test]
    fn an_int_value_offers_its_f32_and_f64_conversions() {
        // `x.f32()` and `x.f64()` sit with the other conversions of an int, like `u8()`
        let items = complete_at("compl_int_into", "let a: int = 5\na.\n", 1, 2);
        let labels = labels_of(&items);
        for want in ["f32", "f64", "float", "u8"] {
            assert!(labels.iter().any(|l| l == want), "int. lacks {}: {:?}", want, labels);
        }
    }

    #[test]
    fn me_dot_in_a_string_method_offers_the_string_methods() {
        // `me` in `string::methods.add(...)` has the type of the method's value
        let items = complete_at(
            "compl_me_dot_string",
            "string::methods.add(fn shout() -> string {\n    return me.\n})\n",
            1,
            14,
        );
        assert!(labels_of(&items).iter().any(|l| l == "trim"), "me. in a string method lacks trim: {:?}", labels_of(&items));
    }

    #[test]
    fn global_items_come_in_groups() {
        let items = complete_at("compl_groups", "let mine = 1\n\n", 1, 0);
        let group = |label: &str| {
            items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some(label)).and_then(|i| i.get("sortText")).and_then(Json::as_str).map(String::from)
        };
        assert_eq!(group("mine").as_deref(), Some(SORT_OWN));
        assert_eq!(group("print").as_deref(), Some(SORT_BUILTIN));
        assert_eq!(group("while").as_deref(), Some(SORT_KEYWORD));
        assert_eq!(group("@math").as_deref(), Some(SORT_NAMESPACE));
    }

    fn complete_at(name: &str, text: &str, line: i64, col: i64) -> Vec<Json> {
        let (_f, uri) = tmp_file(name, "let x = 1\n");
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(9, "textDocument/completion", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(line)), ("character", Json::int(col))])),
            ])),
            note("exit", Json::Null),
        ]);
        let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(9.0)).unwrap();
        resp.get("result").unwrap().as_array().unwrap().to_vec()
    }

    /// the completion request an editor sends when the user types `:` as a trigger character
    fn complete_after_colon_typed(name: &str, text: &str, line: i64, col: i64) -> Vec<Json> {
        let (_f, uri) = tmp_file(name, "let x = 1\n");
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(9, "textDocument/completion", Json::obj(vec![
                ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                ("position", Json::obj(vec![("line", Json::int(line)), ("character", Json::int(col))])),
                ("context", Json::obj(vec![("triggerKind", Json::int(2)), ("triggerCharacter", Json::str(":"))])),
            ])),
            note("exit", Json::Null),
        ]);
        let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(9.0)).unwrap();
        resp.get("result").unwrap().as_array().unwrap().to_vec()
    }

    #[test]
    fn a_tuple_offers_its_positions_after_the_dot() {
        let text = "let t: (int, string) = (1, \"a\")\nt.\n";
        let labels = labels_of(&complete_at("compl_tuple_pos", text, 1, 2));
        assert!(labels.iter().any(|l| l == "0") && labels.iter().any(|l| l == "1"), "positions missing: {:?}", labels);
        assert!(!labels.iter().any(|l| l == "2"), "no position past the last: {:?}", labels);
    }

    #[test]
    fn a_nested_tuple_offers_the_inner_positions_after_the_second_dot() {
        let text = "let n: ((int, string), bool) = ((1, \"a\"), true)\nn.0.\n";
        let labels = labels_of(&complete_at("compl_tuple_nested", text, 1, 4));
        assert!(labels.iter().any(|l| l == "0") && labels.iter().any(|l| l == "1"), "inner positions missing: {:?}", labels);
        assert!(!labels.iter().any(|l| l == "2"), "the inner pair has two positions: {:?}", labels);
    }

    #[test]
    fn a_tuple_parameter_offers_its_positions_inside_the_function() {
        let text = "fn f(p: (int, float)) -> int {\n    p.\n    return 0\n}\n";
        let labels = labels_of(&complete_at("compl_tuple_param", text, 1, 6));
        assert!(labels.iter().any(|l| l == "0") && labels.iter().any(|l| l == "1"), "positions missing: {:?}", labels);
        assert!(!labels.iter().any(|l| l == "2"), "no position past the last: {:?}", labels);
    }

    #[test]
    fn struct_fields_and_array_members_are_unchanged_by_tuple_positions() {
        // a struct's fields are still its names, and an array gains no numbered entries
        let text = "struct P { x: int, y: int }\nlet p = P { x: 1, y: 2 }\nlet a: array<int> = [1]\np.\na.\n";
        let fields = labels_of(&complete_at("compl_struct_regress", text, 3, 2));
        assert!(fields.iter().any(|l| l == "x") && fields.iter().any(|l| l == "y"), "struct fields lost: {:?}", fields);
        assert!(!fields.iter().any(|l| l == "0"), "a struct has no positions: {:?}", fields);
        let arr = labels_of(&complete_at("compl_array_regress", text, 4, 2));
        assert!(arr.iter().any(|l| l == "copy"), "array members lost: {:?}", arr);
        assert!(!arr.iter().any(|l| l == "0"), "an array has no positions: {:?}", arr);
    }

    #[test]
    fn second_colon_opens_the_type_property_list_at_once() {
        // the text the editor holds right after the second `:` of `int::`
        let items = complete_after_colon_typed("compl_colon_trigger", "let n = int::\n", 0, 14);
        let labels = labels_of(&items);
        assert!(labels.iter().any(|l| l == "methods"), "no list after `int::` typed: {:?}", labels);
    }

    #[test]
    fn after_a_dot_fields_come_before_methods() {
        let items = complete_at("compl_win_groups", "attach #ui\nlet win = ui.window(\"t\", 8, 8)\nwin.\n", 2, 4);
        let sort_of = |label: &str| -> String {
            items
                .iter()
                .find(|i| i.get("label").and_then(Json::as_str) == Some(label))
                .and_then(|i| i.get("sortText"))
                .and_then(Json::as_str)
                .map(String::from)
                .unwrap_or_else(|| panic!("no sortText for {}", label))
        };
        assert_eq!(sort_of("background"), "0", "a field goes in the first group");
        assert_eq!(sort_of("height"), "0", "a field goes in the first group");
        assert_eq!(sort_of("ellipse"), "1", "a method goes in the second group");
        assert_eq!(sort_of("close"), "1", "a method goes in the second group");
    }

    #[test]
    fn the_new_builtin_type_and_the_image_object_are_suggested() {
        // `type` is a global builtin: it comes from the typechecker's table, like `print`
        let globals = labels_of(&complete_at("compl_type_builtin", "let y = ty\n", 0, 11));
        assert!(globals.iter().any(|l| l == "type"), "missing type in {:?}", globals);
        // the `ui` window gets `image` as a method, and an image gets its fields and kill
        let window = labels_of(&complete_at("compl_win_image", "attach #ui\nlet win = ui.window(\"t\", 8, 8)\nwin.\n", 2, 4));
        assert!(window.iter().any(|l| l == "image"), "missing image in {:?}", window);
        let image = labels_of(&complete_at("compl_image_fields", "attach #ui\nlet win = ui.window(\"t\", 8, 8)\nlet pic = win.image(0.0, 0.0, \"a.png\", 0, 0)\npic.\n", 3, 4));
        for want in ["x", "y", "width", "height", "visible", "layer", "kill"] {
            assert!(image.iter().any(|l| l == want), "missing {} in {:?}", want, image);
        }
    }

    #[test]
    fn a_native_library_enum_lists_its_variants_after_its_name() {
        // `Key` is declared in the text of the `ui` library, not in this document
        let labels = labels_of(&complete_at("compl_native_enum", "attach #ui\nKey.\n", 1, 4));
        for want in ["Space", "Left", "A", "Num7", "F12"] {
            assert!(labels.iter().any(|l| l == want), "missing {} in {:?}", want, labels);
        }
        // only when the document installs it: without the install line there is no `Key`
        assert!(complete_at("compl_native_enum_off", "Key.\n", 0, 4).is_empty());
    }

    #[test]
    fn a_native_library_offers_its_enums_and_types_as_plain_names() {
        // `Align` is typed as a name (not after a dot) once the document installs `ui`
        let labels = labels_of(&complete_at("compl_native_type_name", "attach #ui\nAl\n", 1, 2));
        for want in ["Align", "Key", "Window", "Label"] {
            assert!(labels.iter().any(|l| l == want), "missing {} in {:?}", want, labels);
        }
        // without the install line those names do not exist for the program
        let off = labels_of(&complete_at("compl_native_type_name_off", "Al\n", 0, 2));
        assert!(!off.iter().any(|l| l == "Align"), "offered without install: {:?}", off);
    }

    #[test]
    fn the_members_of_a_native_library_hide_the_internals() {
        // `ui.` offers the functions, but not the `_get`/`_set` ones that serve the object fields
        let labels = labels_of(&complete_at("compl_ui_members", "attach #ui\nui.\n", 1, 3));
        assert!(labels.iter().any(|l| l == "window"), "missing window in {:?}", labels);
        // `rect` is a method of the objects (`win.rect(...)`), so `ui.` does not offer it: the docs write it that way
        assert!(!labels.iter().any(|l| l == "rect"), "a method offered as a namespace function: {:?}", labels);
        assert!(!labels.iter().any(|l| l.starts_with('_')), "internals offered: {:?}", labels);
    }

    #[test]
    fn a_native_object_lists_its_fields_and_methods_not_its_handle() {
        let text = "attach #ui\nlet win = ui.window(\"a\", 1, 1)\nwin.\n";
        let labels = labels_of(&complete_at("compl_native_obj", text, 2, 4));
        for want in ["background", "width", "height", "rect", "nextFrame", "isDown", "onClose"] {
            assert!(labels.iter().any(|l| l == want), "missing {} in {:?}", want, labels);
        }
        assert!(!labels.iter().any(|l| l == "id"), "the handle leaks: {:?}", labels);
    }

    #[test]
    fn a_shape_made_by_a_method_call_lists_its_fields_and_methods() {
        // `win.rect(...)` gives a Shape: its members come from the Shape's descriptor
        let text = "attach #ui\nlet win = ui.window(\"a\", 1, 1)\nlet red = win.rect(1.0, 1.0, 2.0, 2.0, 5)\nred.\n";
        let labels = labels_of(&complete_at("compl_native_shape", text, 3, 4));
        for want in ["x", "y", "width", "height", "color", "visible", "layer", "kill"] {
            assert!(labels.iter().any(|l| l == want), "missing {} in {:?}", want, labels);
        }
        assert!(!labels.iter().any(|l| l == "id" || l == "win"), "the handle leaks: {:?}", labels);
    }

    #[test]
    fn a_curly_of_strings_completes_with_string_members() {
        // `{"hi", "hello"}.`: the elements share the type string, so the list is the string's members
        let items = complete_at("compl_curly", "println({\"hi\", \"hello\"}.)\n", 0, 24);
        let labels = labels_of(&items);
        assert!(labels.iter().any(|l| l == "toUpper"), "missing toUpper in {:?}", labels);
        assert!(!labels.iter().any(|l| l == "let"), "keywords leak into a member list: {:?}", labels);
    }

    #[test]
    fn a_curly_of_mixed_types_offers_no_members() {
        // `{1, "a"}.`: the elements have no type in common, so there is no member list to offer
        let items = complete_at("compl_curly_mixed", "println({1, \"a\"}.)\n", 0, 17);
        let labels = labels_of(&items);
        assert!(!labels.iter().any(|l| l == "toUpper" || l == "contains"), "members of a mixed curly: {:?}", labels);
    }

    fn labels_of(items: &[Json]) -> Vec<String> {
        items.iter().filter_map(|i| i.get("label").and_then(Json::as_str).map(String::from)).collect()
    }

    #[test]
    fn hash_gt_offers_the_file_directives_not_yet_used() {
        let all = labels_of(&complete_at("compl_dir_all", "#> \nprint(1)\n", 0, 3));
        for d in spg_lexer::DIRECTIVES {
            assert!(all.iter().any(|l| l == d), "missing {} in {:?}", d, all);
        }
        assert_eq!(all.len(), spg_lexer::DIRECTIVES.len(), "only directives after '#>': {:?}", all);

        let rest = complete_at("compl_dir_rest", "#> strict\n#> st\n", 1, 5);
        let labels = labels_of(&rest);
        assert!(!labels.iter().any(|l| l == "strict") && labels.iter().any(|l| l == "timeout"), "{:?}", labels);
        // the edit replaces what was typed after '#>' (here "st": columns 3..5)
        let range = rest[0].get("textEdit").and_then(|e| e.get("range")).expect("a textEdit with a range");
        assert_eq!(range.get("start").unwrap().get("character").and_then(Json::as_f64), Some(3.0));
        assert_eq!(range.get("end").unwrap().get("character").and_then(Json::as_f64), Some(5.0));

        // an arg is being typed, or it's not a directive line at all
        assert!(complete_at("compl_dir_arg", "#> timeout 5\n", 0, 12).is_empty());
        let normal = labels_of(&complete_at("compl_dir_none", "let a = 1\n", 0, 3));
        assert!(!normal.iter().any(|l| l == "strict" || l == "timeout"), "{:?}", normal);
    }

    #[test]
    fn every_directive_has_its_completion_help() {
        for d in spg_lexer::DIRECTIVES {
            assert!(DIRECTIVE_DOCS.iter().any(|(n, _, _)| n == &d), "no completion entry for #> {}", d);
        }
    }

    #[test]
    fn at_map_dot_offers_the_map_members() {
        let items = complete_at("compl_map", "let a = @map.\n", 0, 13);
        let labels = labels_of(&items);
        for member in ["has", "get", "remove", "set", "len", "keys", "values", "keysOf", "map", "filter"] {
            assert!(labels.iter().any(|l| l == member), "missing {} in {:?}", member, labels);
        }
        assert_eq!(items.len(), 10, "{:?}", labels);
    }

    #[test]
    fn picking_a_namespace_inserts_the_dot_and_reopens_the_list() {
        let items = complete_at("compl_pick", "let a = @ma\n", 0, 11);
        // while the name after `@` is typed, only namespaces are offered
        assert_eq!(items.len(), spg_lexer::namespaces().len(), "{:?}", labels_of(&items));
        for ns in ["string", "array", "map", "into", "math", "time", "file", "sys", "json"] {
            let label = format!("@{}", ns);
            let it = items.iter()
                .find(|i| i.get("label").and_then(Json::as_str) == Some(label.as_str()) && i.get("kind").and_then(Json::as_f64) == Some(9.0))
                .unwrap_or_else(|| panic!("no namespace entry for {}", label));
            assert_eq!(it.get("insertText").and_then(Json::as_str), Some(format!("{}.", label).as_str()));
            // the edit swallows the `@` and the partial name: columns 8..11 of `let a = @ma`
            let edit = it.get("textEdit").expect("namespace entry must carry a textEdit");
            let range = edit.get("range").unwrap();
            assert_eq!(range.get("start").unwrap().get("character").and_then(Json::as_f64), Some(8.0));
            assert_eq!(range.get("end").unwrap().get("character").and_then(Json::as_f64), Some(11.0));
            assert_eq!(edit.get("newText").and_then(Json::as_str), Some(format!("{}.", label).as_str()));
            let cmd = it.get("command").expect("namespace entry must carry a command");
            assert_eq!(cmd.get("command").and_then(Json::as_str), Some("editor.action.triggerSuggest"));
        }
        // a plain word still gets the ordinary list. a function is inserted with its call,
        // never with a namespace dot, and the namespaces are still offered
        let items = complete_at("compl_pick_plain", "let a = pr\n", 0, 10);
        assert!(labels_of(&items).iter().any(|l| l == "@math"));
        let print = items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("print")).unwrap();
        assert_eq!(print.get("insertText").and_then(Json::as_str), Some("print($1)"));
        let kw = items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("while")).unwrap();
        assert!(kw.get("insertText").is_none() && kw.get("command").is_none());
    }

    #[test]
    fn string_is_only_a_type_now() {
        // `string` used to be both a type and a namespace. with `@string` it's just the type
        let items = complete_at("compl_str_only", "let a: st\n", 0, 9);
        let strings: Vec<&Json> = items.iter().filter(|i| i.get("label").and_then(Json::as_str) == Some("string")).collect();
        assert_eq!(strings.len(), 1);
        assert_eq!(strings[0].get("kind").and_then(Json::as_f64), Some(25.0));
        assert_eq!(strings[0].get("sortText").and_then(Json::as_str), Some(SORT_TYPE));
    }

    #[test]
    fn dot_after_a_namespace_lists_members_with_or_without_a_partial_name() {
        for (n, text, col) in [("a", "let a = @time.\n", 14), ("b", "let a = @time.no\n", 16), ("c", "  print(@string.\n", 16)] {
            let items = complete_at(&format!("compl_dot_{}", n), text, 0, col);
            let labels = labels_of(&items);
            assert!(!labels.is_empty(), "no members for {:?}", text);
            // a member inserts its own label, and a function member its call
            assert!(items.iter().all(|i| i.get("insertText").and_then(Json::as_str).map_or(true, |t| t.ends_with("($1)"))), "members must insert their label or their call");
            if text.contains("@time.") {
                for want in ["now", "unix", "elapsed", "sleep"] { assert!(labels.iter().any(|l| l == want), "missing {} in {:?}", want, text); }
                assert!(!labels.iter().any(|l| l == "run" || l == "sqrt" || l == "print"), "leak or stale member in {:?}", text);
            } else {
                for want in ["toUpper", "split", "trim"] { assert!(labels.iter().any(|l| l == want), "missing {} in {:?}", want, text); }
                assert!(!labels.iter().any(|l| l == "now"), "leak in {:?}", text);
            }
        }
        // `@into` has its conversions: the ones for float, int, string, f32, and each sized int with its `w` name
        // (`i64` is `int`, so there is no `@into.i64` of its own)
        let into = labels_of(&complete_at("compl_into", "let a = @into.\n", 0, 14));
        let mut sorted = into.clone();
        sorted.sort();
        assert_eq!(
            sorted,
            vec!["f32", "float", "i16", "i16w", "i32", "i32w", "i8", "i8w", "int", "string",
                 "u16", "u16w", "u32", "u32w", "u64", "u64w", "u8", "u8w"]
        );
    }

    #[test]
    fn completion_after_enum_dot_lists_only_its_variants() {
        let text = "enum Color { Red, Green,\n    Blue }\nstruct P { x: int }\nlet a = Color.\nlet b = P.\nlet c = Color.Gr\n";
        let items = complete_at("compl_enum_dot", text, 3, 14);
        assert_eq!(labels_of(&items), vec!["Red", "Green", "Blue"]);
        // a struct name, and a name that isn't an enum, still offer nothing
        assert!(complete_at("compl_enum_struct", text, 4, 10).is_empty());
        // `enum` is a keyword, and the enum's own name is offered as a symbol
        let plain = labels_of(&complete_at("compl_enum_plain", "enum Color { Red }\nlet a = \n", 1, 8));
        assert!(plain.iter().any(|l| l == "enum") && plain.iter().any(|l| l == "Color"));
    }

    #[test]
    fn dot_after_a_standard_module_lists_its_members() {
        // the standard library folder of this checkout (the compiler finds it the same way)
        std::env::set_var("SPG_STD", concat!(env!("CARGO_MANIFEST_DIR"), "/../../stdlib"));
        let labels = labels_of(&complete_at("compl_std_terminal", "attach #terminal\nterminal.\n", 1, 9));
        for want in ["box", "center", "rule", "askInt", "askYesNo"] {
            assert!(labels.iter().any(|l| l == want), "missing {} in {:?}", want, labels);
        }
        // typing the name after `attach #` offers the standard libraries
        let names = labels_of(&complete_at("compl_std_names", "attach #\n", 0, 9));
        for want in ["ps", "http", "terminal"] {
            assert!(names.iter().any(|l| l == want), "missing {} in {:?}", want, names);
        }
        // the same without the space (`attach#`), and another word that starts with install
        let tight = labels_of(&complete_at("compl_std_tight", "attach#\n", 0, 8));
        assert!(tight.iter().any(|l| l == "ps"), "missing ps in {:?}", tight);
        let word = labels_of(&complete_at("compl_std_word", "installer#\n", 0, 10));
        assert!(!word.iter().any(|l| l == "ps"), "library list offered for installer#: {:?}", word);
        // private members (`_v`, the struct's filler field) aren't offered
        assert!(!labels.iter().any(|l| l.starts_with('_')), "private member offered: {:?}", labels);
        // a name that isn't a standard module offers nothing (and doesn't crash)
        assert!(complete_at("compl_std_none", "attach #nope\nterminal.\n", 1, 9).is_empty());
    }

    #[test]
    fn completion_offers_the_array_and_map_loops() {
        let labels = labels_of(&complete_at("compl_array_fns", "let a = @array.\n", 0, 15));
        for want in ["map", "filter", "reduce", "first", "last"] {
            assert!(labels.iter().any(|l| l == want), "missing @array.{} in {:?}", want, labels);
        }
        let labels = labels_of(&complete_at("compl_map_fns", "let a = @map.\n", 0, 13));
        for want in ["map", "filter"] {
            assert!(labels.iter().any(|l| l == want), "missing @map.{} in {:?}", want, labels);
        }
    }

    #[test]
    fn completion_offers_names_from_import_and_install() {
        let (main, uri) = tmp_file("compl_imports", "let x = 1\n");
        let dir = main.parent().unwrap().to_path_buf();
        std::fs::write(dir.join("lib.spg"), "public fn libFn() -> int { return 1 }\npublic struct Pt { x: int }\npublic (viaFacade) from \"./o.spg\"\nfn hidden() -> int { return 2 }\n").unwrap();
        std::fs::write(dir.join("o.spg"), "public fn viaFacade() -> int { return 3 }\n").unwrap();
        let text = "use (other) from \"./o.spg\"\nattach \"./lib.spg\"\n";
        let (_, out) = session(vec![
            note("textDocument/didOpen", Json::obj(vec![(
                "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
            req(9, "textDocument/completion", Json::obj(vec![("textDocument", Json::obj(vec![("uri", Json::str(&uri))]))])),
            note("exit", Json::Null),
        ]);
        let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(9.0)).unwrap();
        let items = resp.get("result").unwrap().as_array().unwrap().to_vec();
        let labels = labels_of(&items);
        for want in ["other", "libFn", "Pt", "viaFacade"] {
            assert!(labels.iter().any(|l| l == want), "missing {} in {:?}", want, labels);
        }
        assert!(!labels.iter().any(|l| l == "hidden"), "a non-exported name leaked");
        // a struct from another file keeps the struct kind
        let pt = items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some("Pt")).unwrap();
        assert_eq!(pt.get("kind").and_then(Json::as_f64), Some(22.0));
    }

    #[test]
    fn struct_members_come_from_the_declaring_file_and_literals_offer_missing_fields() {
        let (main, uri) = tmp_file("compl_members", "let x = 1\n");
        let dir = main.parent().unwrap().to_path_buf();
        std::fs::write(
            dir.join("items.spg"),
            "public struct Item {\n    name: string,\n    qty: int\n    fn total(n: int) -> int { return me.qty * n }\n}\n",
        )
        .unwrap();
        let text = "use (Item) from \"./items.spg\"\nlet it = Item { name: \"x\", qty: 1 }\nit.\nlet z = Item { name: \"y\", \n";
        let at = |line: i64, col: i64| -> Vec<Json> {
            let (_, out) = session(vec![
                note("textDocument/didOpen", Json::obj(vec![(
                    "textDocument", Json::obj(vec![("uri", Json::str(&uri)), ("text", Json::str(text)), ("version", Json::int(1))]))])),
                req(9, "textDocument/completion", Json::obj(vec![
                    ("textDocument", Json::obj(vec![("uri", Json::str(&uri))])),
                    ("position", Json::obj(vec![("line", Json::int(line)), ("character", Json::int(col))])),
                ])),
                note("exit", Json::Null),
            ]);
            let resp = out.iter().find(|m| m.get("id").and_then(Json::as_f64) == Some(9.0)).unwrap();
            resp.get("result").unwrap().as_array().unwrap().to_vec()
        };
        // `it.` -> the fields and the method of the imported struct, with their kinds
        let items = at(2, 3);
        assert_eq!(labels_of(&items), ["name", "qty", "total", "string", "copy"]);
        let kind = |l: &str| items.iter().find(|i| i.get("label").and_then(Json::as_str) == Some(l)).unwrap().get("kind").and_then(Json::as_f64);
        assert_eq!((kind("name"), kind("total")), (Some(5.0), Some(2.0)));
        // `Item { name: "y", ` -> only the field not written yet, inserted as `qty: `
        let fields = at(4, 0);
        assert_eq!(labels_of(&fields), ["qty"]);
        assert_eq!(fields[0].get("insertText").and_then(Json::as_str), Some("qty: "));
    }

    #[test]
    fn dot_after_a_literal_or_a_call_offers_its_type_members() {
        // `"abc".` is a string, `f().` is what f returns: the same members as a variable of that type
        let lit = labels_of(&complete_at("compl_lit", "let a = \"abc\".\n", 0, 14));
        assert!(lit.iter().any(|l| l == "trim") && lit.iter().any(|l| l == "padStart"), "{:?}", lit);
        let call = labels_of(&complete_at("compl_call", "fn f() -> string { return \"x\" }\nlet a = f().\n", 1, 12));
        assert!(call.iter().any(|l| l == "trim"), "{:?}", call);
    }

    #[test]
    fn dot_after_anything_else_offers_nothing() {
        // struct field access, a call with no known result, and a dot inside a string must not
        // dump the global list now that `.` is a trigger character. (`1.`, `"a".`, `f().` offer
        // their type's members now, see members.rs)
        for (n, text, col) in [("a", "let a = p.\n", 10), ("b", "let a = p.xy\n", 12), ("d", "print(\"hi.\")\n", 10), ("e", "let a = f(x).\n", 14),
                               // a struct field named like a namespace is a field, and so is a plain
                               // variable: only the `@` spelling is a namespace
                               ("f", "let a = p.time.\n", 15), ("g", "let a = q.r.math.\n", 17), ("h", "let a = math.\n", 13)] {
            let items = complete_at(&format!("compl_other_{}", n), text, 0, col);
            assert!(items.is_empty(), "expected nothing for {:?}, got {:?}", text, labels_of(&items));
        }
        // ...and a plain identifier (no dot) still gets the full list
        let plain = labels_of(&complete_at("compl_plain", "let a = pr\n", 0, 10));
        assert!(plain.iter().any(|l| l == "print") && plain.iter().any(|l| l == "while"));
    }
}

/// one line on what each keyword does, for hover
fn keyword_doc(word: &str) -> Option<&'static str> {
    Some(match word {
        "let" => "declares a variable",
        "type" => "`type Name = <type>` gives a type a new name in this file: `type Id = int` then `let x: Id = 1`",
        "as" => "gives a file an alias: `attach \"x.spg\" as g`, then `g.name`. with `use (a, b) from \"x\" as g`, only those names",
        "const" => "declares a constant, fixed for the whole program",
        "fn" => "declares a function. `fn Type.name()` declares an associated function of a struct or enum",
        "return" => "leaves the function with a value",
        "if" => "runs a block when the condition holds (the condition goes in parentheses)",
        "elif" | "else" => "the other branches of an `if`",
        "while" => "repeats a block while the condition holds",
        "do" => "runs its block once, then repeats it while the condition holds: `do { } while (cond)`",
        "in" => "in a `for`: the item (or the index and item) of the array, map or string being walked",
        "step" => "in a range loop: how much each round moves, as in `for (i in 0..10 step 2)`",
        "me" => "inside a struct method or guard: the struct itself",
        "i8" => "signed 8-bit integer, from -128 to 127",
        "i16" => "signed 16-bit integer, from -32768 to 32767",
        "i32" => "signed 32-bit integer, from -2147483648 to 2147483647",
        "i64" => "signed 64-bit integer. the same type as `int`",
        "u8" => "unsigned 8-bit integer, from 0 to 255",
        "u16" => "unsigned 16-bit integer, from 0 to 65535",
        "u32" => "unsigned 32-bit integer, from 0 to 4294967295",
        "u64" => "unsigned 64-bit integer, from 0 to 18446744073709551615",
        "f32" => "32-bit float. rounds at each operation",
        "f64" => "64-bit float. the same type as `float`",
        "guard" => "inside a struct: a rule checked after every write to it. `guard (me.field as name) { }` for one field, `guard { }` for the whole struct. a `throw` refuses the write",
        "for" => "walks the items of an array, map or range",
        "try" => "runs a block and catches the error it may throw",
        "catch" => "receives the message of an error raised inside its `try`. always a string",
        "throw" => "raises an error with a message",
        "break" | "continue" => "leaves or skips the current loop iteration",
        "when" => "matches a value against cases",
        "use" | "from" | "public" => "shares names between files",
        "attach" => "brings another file or a standard module into the program",
        "struct" => "declares a record with named fields; its methods go inside the block",
        "enum" => "declares a type with a fixed set of variants",
        "namespace" => "groups functions and statics under one name, no instances: call them as Name.member()",
        "then" => "pipe: `x then f()` is `f(x)`. the same as `|>`",
        "and" => "logical and, the same as `&&`",
        "or" => "logical or, the same as `||`",
        "not" => "logical not, the same as `!`",
        "true" | "false" => "the boolean values",
        "none" => "the absence of a value",
        _ => return None,
    })
}

/// the files a file names with `attach` and `use`, resolved against that file's folder
fn linked_paths(tokens: &[spg_lexer::Token], dir: &std::path::Path) -> Vec<PathBuf> {
    use spg_lexer::TokenKind as T;
    let mut out = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        if let T::Attach = &t.kind {
            match tokens.get(i + 1).map(|t| &t.kind) {
                // `attach "path"`: relative to the file
                Some(T::Str(f)) => out.push(dir.join(f)),
                // `attach #name`: a standard module, the file the compiler resolves
                Some(T::StdLib(name)) => {
                    if let Ok(p) = spg_modules::standard_module(name) {
                        out.push(p);
                    }
                }
                _ => {}
            }
        }
    }
    for (_, path) in crate::navigate::use_clauses(tokens) {
        out.push(dir.join(path));
    }
    out
}

// fuck, this is getting large
