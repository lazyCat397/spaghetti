'use strict';
// Spaghetti extension for VSCode — no dependencies (no node_modules).
// The "LSP client" below is hand-written: it spawns `spg lsp`, speaks JSON-RPC
// over stdin/stdout and translates to the VSCode API.

const vscode = require('vscode');
const cp = require('child_process');
const fs = require('fs');
const path = require('path');

const LANG = 'spg';
const DEBOUNCE_MS = 150;
const REQUEST_TIMEOUT_MS = 10000;

// ───────────────────────── LSP client ─────────────────────────

class LspClient {
  constructor(command, cwd, log, trace) {
    this.command = command;
    this.cwd = cwd;
    this.log = log;
    this.trace = trace;
    this.nextId = 1;
    this.pending = new Map();
    this.buf = Buffer.alloc(0);
    this.handlers = new Map(); // method -> fn(params)
    this.proc = null;
    this.alive = false;
    this.onExit = () => {};
  }

  on(method, fn) { this.handlers.set(method, fn); }

  start() {
    return new Promise((resolve, reject) => {
      let settled = false;
      const proc = cp.spawn(this.command, ['lsp'], {
        cwd: this.cwd, stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true, env: stdlibEnv(this.command),
      });
      this.proc = proc;
      proc.on('error', (err) => {
        this.alive = false;
        if (!settled) { settled = true; reject(err); }
      });
      proc.on('spawn', () => {
        this.alive = true;
        if (!settled) { settled = true; resolve(); }
      });
      proc.stdout.on('data', (chunk) => this._onData(chunk));
      proc.stderr.on('data', (d) => this.log(`[stderr] ${d.toString('utf8').trimEnd()}`));
      proc.stdin.on('error', () => { /* the process died: 'exit' handles it */ });
      proc.on('exit', (code, signal) => {
        this.alive = false;
        for (const { reject: rj, timer } of this.pending.values()) { clearTimeout(timer); rj(new Error('server exited')); }
        this.pending.clear();
        this.onExit(code, signal);
      });
    });
  }

  _onData(chunk) {
    this.buf = Buffer.concat([this.buf, chunk]);
    for (;;) {
      const sep = this.buf.indexOf('\r\n\r\n');
      if (sep < 0) return;
      const header = this.buf.slice(0, sep).toString('ascii');
      const m = /content-length:\s*(\d+)/i.exec(header);
      if (!m) { this.buf = this.buf.slice(sep + 4); continue; } // invalid header: drop it
      const len = parseInt(m[1], 10);
      const end = sep + 4 + len;
      if (this.buf.length < end) return; // incomplete body: wait for more bytes
      const body = this.buf.slice(sep + 4, end).toString('utf8');
      this.buf = this.buf.slice(end);
      let msg;
      try { msg = JSON.parse(body); } catch (e) { this.log(`invalid JSON from server: ${e.message}`); continue; }
      if (this.trace) this.log(`<-- ${body}`);
      this._dispatch(msg);
    }
  }

  _dispatch(msg) {
    if (msg.id !== undefined && (msg.result !== undefined || msg.error !== undefined) && !msg.method) {
      const p = this.pending.get(msg.id);
      if (!p) return;
      this.pending.delete(msg.id);
      clearTimeout(p.timer);
      if (msg.error) p.reject(new Error(msg.error.message || 'server error'));
      else p.resolve(msg.result);
      return;
    }
    const h = this.handlers.get(msg.method);
    if (h) { try { h(msg.params); } catch (e) { this.log(`error in ${msg.method}: ${e.stack || e}`); } }
  }

  _send(obj) {
    if (!this.alive || !this.proc || !this.proc.stdin.writable) return false;
    const body = Buffer.from(JSON.stringify(obj), 'utf8');
    if (this.trace) this.log(`--> ${body.toString('utf8')}`);
    this.proc.stdin.write(Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, 'ascii'), body]));
    return true;
  }

  notify(method, params) { return this._send({ jsonrpc: '2.0', method, params }); }

  request(method, params) {
    return new Promise((resolve, reject) => {
      const id = this.nextId++;
      const timer = setTimeout(() => { this.pending.delete(id); reject(new Error(`timeout in ${method}`)); }, REQUEST_TIMEOUT_MS);
      this.pending.set(id, { resolve, reject, timer });
      if (!this._send({ jsonrpc: '2.0', id, method, params })) {
        clearTimeout(timer); this.pending.delete(id); reject(new Error('server is not running'));
      }
    });
  }

  async stop() {
    if (!this.proc) return;
    const proc = this.proc;
    try {
      if (this.alive) {
        await Promise.race([this.request('shutdown', null), new Promise((r) => setTimeout(r, 1500))]);
        this.notify('exit', null);
      }
    } catch (_) { /* we kill it anyway */ }
    await new Promise((resolve) => {
      if (proc.exitCode !== null) return resolve();
      const t = setTimeout(() => { try { proc.kill(); } catch (_) {} resolve(); }, 1500);
      proc.once('exit', () => { clearTimeout(t); resolve(); });
    });
  }
}

// ───────────────────────── extension state ─────────────────────────

let context = null;
let output = null;
let diagnostics = null;
let statusItem = null;
let client = null;
let starting = false;
let stopping = false;
const opened = new Set();             // uris (strings) already announced to the server
const debounce = new Map();           // uri -> timer
const restarts = [];                  // timestamps of automatic restarts

function log(msg) { if (output) output.appendLine(`[${new Date().toISOString().slice(11, 19)}] ${msg}`); }
function cfg() { return vscode.workspace.getConfiguration('spg'); }
function isSpg(doc) { return doc && doc.languageId === LANG && doc.uri.scheme === 'file'; }

/** setting > binary bundled with the extension > `spg` from PATH */
function resolveBinary() {
  const configured = (cfg().get('path') || '').trim();
  if (configured) return configured;
  const exe = process.platform === 'win32' ? 'spg.exe' : 'spg';
  const bundled = path.join(context.extensionPath, 'bin', exe);
  if (fs.existsSync(bundled)) return bundled;
  return 'spg';
}

/** the server lists `attach #name` from the stdlib folder, found next to its binary. a copy
 *  bundled with the extension has no stdlib beside it, so point SPG_STD at the installed one */
function stdlibEnv(command) {
  if (process.env.SPG_STD) return process.env;
  const candidates = [];
  if (path.isAbsolute(command)) {
    const dir = path.dirname(command);
    candidates.push(path.join(dir, 'stdlib'), path.join(dir, '..', 'stdlib'));
  }
  candidates.push(path.join(process.env.USERPROFILE || process.env.HOME || '', 'Spaghetti', 'stdlib'));
  const found = candidates.find((p) => fs.existsSync(p));
  return found ? { ...process.env, SPG_STD: found } : process.env;
}

function setStatus(state, detail) {
  if (!statusItem) return;
  const icons = { on: '$(check)', off: '$(circle-slash)', error: '$(error)', starting: '$(sync~spin)' };
  statusItem.text = `${icons[state] || ''} spg`;
  statusItem.tooltip = detail || '';
  statusItem.backgroundColor = state === 'error' ? new vscode.ThemeColor('statusBarItem.errorBackground') : undefined;
}

// ───────────────────────── document sync ─────────────────────────

function sendOpen(doc) {
  if (!client || !client.alive) return;
  const uri = doc.uri.toString();
  client.notify('textDocument/didOpen', {
    textDocument: { uri, languageId: LANG, version: doc.version, text: doc.getText() },
  });
  opened.add(uri);
}

/** an LSP range as a VS Code one */
function toRange(r) {
  return new vscode.Range(r.start.line, r.start.character, r.end.line, r.end.character);
}

/** a nested LSP SelectionRange (each node's parent is the next larger range) as a VS Code one */
function toSelectionRange(node) {
  const parent = node.parent ? toSelectionRange(node.parent) : undefined;
  return new vscode.SelectionRange(toRange(node.range), parent);
}

/** an LSP DocumentSymbol as a VS Code one; LSP kinds start at 1, VS Code's at 0 */
function toDocumentSymbol(s) {
  const sym = new vscode.DocumentSymbol(s.name, s.detail || '', s.kind - 1, toRange(s.range), toRange(s.selectionRange));
  sym.children = (s.children || []).map(toDocumentSymbol);
  return sym;
}

function flush(doc) {
  const uri = doc.uri.toString();
  const t = debounce.get(uri);
  if (t) { clearTimeout(t); debounce.delete(uri); }
  if (!client || !client.alive || !opened.has(uri)) return;
  client.notify('textDocument/didChange', {
    textDocument: { uri, version: doc.version },
    contentChanges: [{ text: doc.getText() }],
  });
}

function scheduleChange(doc) {
  const uri = doc.uri.toString();
  const old = debounce.get(uri);
  if (old) clearTimeout(old);
  debounce.set(uri, setTimeout(() => { debounce.delete(uri); flush(doc); }, DEBOUNCE_MS));
}

function toDiagnostic(d) {
  const r = d.range;
  const diag = new vscode.Diagnostic(
    new vscode.Range(r.start.line, r.start.character, r.end.line, r.end.character),
    d.message,
    d.severity === 2 ? vscode.DiagnosticSeverity.Warning
      : d.severity === 3 ? vscode.DiagnosticSeverity.Information
      : d.severity === 4 ? vscode.DiagnosticSeverity.Hint
      : vscode.DiagnosticSeverity.Error,
  );
  diag.source = d.source || 'spg';
  return diag;
}

// ui snippets: read from snippets/ui.json at activation. They are not contributed in package.json,
// because VS Code would offer them in every .spg file; here they only appear once `attach #ui` is in the document.
const UI_INSTALL = /^\s*attach\s*#ui\b/m;
let uiSnippets = [];

function loadUiSnippets(ctx) {
  try {
    const file = path.join(ctx.extensionPath, 'snippets', 'ui.json');
    const all = JSON.parse(fs.readFileSync(file, 'utf8'));
    uiSnippets = Object.entries(all).map(([name, s]) => ({ name, ...s }));
  } catch (e) {
    log(`ui snippets not loaded: ${e.message}`);
  }
}

// gl snippets: snippets/gl.json, read at activation; they appear only once `attach #gl` is in the document
const GL_INSTALL = /^\s*attach\s*#gl\b/m;
let glSnippets = [];

function loadGlSnippets(ctx) {
  try {
    const file = path.join(ctx.extensionPath, 'snippets', 'gl.json');
    const all = JSON.parse(fs.readFileSync(file, 'utf8'));
    glSnippets = Object.entries(all).map(([name, s]) => ({ name, ...s }));
  } catch (e) {
    log(`gl snippets not loaded: ${e.message}`);
  }
}

/** the snippets of one library for this document; none after `.`, `@`, `#` or `>` (those open other lists) */
function libSnippetItems(list, install, doc, trigger) {
  if (!list.length || ['.', '@', '#', '>'].includes(trigger)) return [];
  if (!install.test(doc.getText())) return [];
  return list.map((s) => {
    const prefixes = Array.isArray(s.prefix) ? s.prefix : [s.prefix];
    const item = new vscode.CompletionItem(prefixes[0], vscode.CompletionItemKind.Snippet);
    item.insertText = new vscode.SnippetString(Array.isArray(s.body) ? s.body.join('\n') : s.body);
    item.filterText = prefixes.join(' ');
    item.detail = s.name;
    item.documentation = s.description;
    return item;
  });
}

/** the ui snippets for this document */
function uiSnippetItems(doc, trigger) {
  return libSnippetItems(uiSnippets, UI_INSTALL, doc, trigger);
}

/** the gl snippets for this document */
function glSnippetItems(doc, trigger) {
  return libSnippetItems(glSnippets, GL_INSTALL, doc, trigger);
}

/** LSP CompletionItem -> vscode.CompletionItem */
function toCompletionItem(i) {
  const item = new vscode.CompletionItem(i.label, i.kind ? i.kind - 1 : undefined); // LSP kinds start at 1
  if (i.detail) item.detail = i.detail;
  if (i.insertText) item.insertText = i.insertText;   // a namespace inserts "@math." (with the dot)
  if (i.textEdit && i.textEdit.range) {               // ...replacing the '@' and the partial name already typed
    const r = i.textEdit.range;
    item.range = new vscode.Range(r.start.line, r.start.character, r.end.line, r.end.character);
    item.insertText = i.textEdit.newText;
  }
  // insertTextFormat 2 is a snippet: `name($1)` leaves the cursor inside the parentheses
  if (i.insertTextFormat === 2 && typeof item.insertText === 'string') {
    item.insertText = new vscode.SnippetString(item.insertText);
  }
  if (i.sortText) item.sortText = i.sortText;
  if (i.filterText) item.filterText = i.filterText;
  if (i.command && i.command.command) {               // ...and reopens the list to show its members
    item.command = { command: i.command.command, title: i.command.title || '', arguments: i.command.arguments };
  }
  return item;
}

// ───────────────────────── server lifecycle ─────────────────────────

async function startServer() {
  if (starting || (client && client.alive)) return;
  if (!cfg().get('server.enable')) { setStatus('off', 'Language server is disabled in the settings'); return; }
  starting = true;
  setStatus('starting', 'Starting the language server...');
  const command = resolveBinary();
  const folder = vscode.workspace.workspaceFolders && vscode.workspace.workspaceFolders[0];
  const c = new LspClient(command, folder ? folder.uri.fsPath : undefined, log, cfg().get('trace.server') === 'messages');
  c.on('textDocument/publishDiagnostics', (p) => {
    diagnostics.set(vscode.Uri.parse(p.uri), (p.diagnostics || []).map(toDiagnostic));
  });
  c.onExit = (code, signal) => {
    if (client !== c) return;
    log(`server exited (code ${code}, signal ${signal})`);
    opened.clear();
    if (stopping) return;
    const now = Date.now();
    while (restarts.length && now - restarts[0] > 60000) restarts.shift();
    if (restarts.length >= 3) {
      setStatus('error', 'The server crashed 3 times in 1 minute. Check the log.');
      vscode.window.showErrorMessage('The Spaghetti language server keeps crashing.', 'Show log')
        .then((x) => { if (x) output.show(); });
      return;
    }
    restarts.push(now);
    client = null;
    setTimeout(() => { startServer(); }, 500);
  };
  client = c;
  try {
    await c.start();
    await c.request('initialize', {
      processId: process.pid,
      rootUri: folder ? folder.uri.toString() : null,
      capabilities: {},
      clientInfo: { name: 'vscode-spaghetti', version: context.extension.packageJSON.version },
    });
    c.notify('initialized', {});
    log(`server started: ${command} lsp`);
    setStatus('on', `Server running\n${command}`);
    for (const doc of vscode.workspace.textDocuments) if (isSpg(doc)) sendOpen(doc);
  } catch (err) {
    client = null;
    const missing = err && err.code === 'ENOENT';
    log(`failed to start '${command}': ${err && err.message}`);
    setStatus('error', missing ? `Executable not found: ${command}` : String(err && err.message));
    if (missing) {
      const pick = await vscode.window.showErrorMessage(
        `Could not find the Spaghetti executable ('${command}'). Install spg or set its path.`,
        'Set path', 'Show log');
      if (pick === 'Set path') vscode.commands.executeCommand('workbench.action.openSettings', 'spg.path');
      else if (pick === 'Show log') output.show();
    }
  } finally {
    starting = false;
  }
}

async function stopServer() {
  const c = client;
  if (!c) return;
  stopping = true;
  try { await c.stop(); } finally { stopping = false; }
  if (client === c) client = null;
  opened.clear();
  diagnostics.clear();
}

// ───────────────────────── run / check ─────────────────────────

function targetDocument(arg) {
  if (arg instanceof vscode.Uri) return arg;
  const ed = vscode.window.activeTextEditor;
  return ed && ed.document.languageId === LANG ? ed.document.uri : null;
}

async function runSpg(sub, arg) {
  const uri = targetDocument(arg);
  if (!uri || uri.scheme !== 'file') {
    vscode.window.showWarningMessage('Open a .spg file saved on disk to use this command.');
    return;
  }
  const open = vscode.workspace.textDocuments.find((d) => d.uri.toString() === uri.toString());
  if (open && open.isDirty) await open.save();

  const exe = resolveBinary();
  const strong = vscode.ShellQuoting.Strong;
  const exec = new vscode.ShellExecution({ value: exe, quoting: strong }, [sub, { value: uri.fsPath, quoting: strong }], {
    cwd: path.dirname(uri.fsPath),
  });
  const task = new vscode.Task({ type: 'spg' }, vscode.TaskScope.Workspace,
    `${sub === 'run' ? 'Run' : 'Check'} ${path.basename(uri.fsPath)}`, 'spg', exec, []);
  task.presentationOptions = { reveal: vscode.TaskRevealKind.Always, clear: false, focus: false, panel: vscode.TaskPanelKind.Shared };
  await vscode.tasks.executeTask(task);
}

// ───────────────────────── activation ─────────────────────────

async function activate(ctx) {
  loadUiSnippets(ctx);
  loadGlSnippets(ctx);
  context = ctx;
  output = vscode.window.createOutputChannel('Spaghetti');
  diagnostics = vscode.languages.createDiagnosticCollection('spg');
  statusItem = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Right, 50);
  statusItem.command = 'spg.showOutput';
  statusItem.show();
  ctx.subscriptions.push(output, diagnostics, statusItem);

  ctx.subscriptions.push(
    vscode.commands.registerCommand('spg.run', (arg) => runSpg('run', arg)),
    vscode.commands.registerCommand('spg.check', (arg) => runSpg('check', arg)),
    vscode.commands.registerCommand('spg.showOutput', () => output.show()),
    vscode.commands.registerCommand('spg.restartServer', async () => {
      restarts.length = 0;
      await stopServer();
      await startServer();
    }),

    vscode.workspace.onDidOpenTextDocument((doc) => { if (isSpg(doc)) sendOpen(doc); }),
    vscode.workspace.onDidChangeTextDocument((e) => { if (isSpg(e.document)) scheduleChange(e.document); }),
    vscode.workspace.onDidSaveTextDocument((doc) => {
      if (!isSpg(doc) || !client || !client.alive) return;
      flush(doc);
      client.notify('textDocument/didSave', { textDocument: { uri: doc.uri.toString() } });
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (!isSpg(doc)) return;
      const uri = doc.uri.toString();
      const t = debounce.get(uri);
      if (t) { clearTimeout(t); debounce.delete(uri); }
      if (client && client.alive && opened.has(uri)) client.notify('textDocument/didClose', { textDocument: { uri } });
      opened.delete(uri);
      diagnostics.delete(doc.uri);
    }),
    vscode.workspace.onDidChangeConfiguration(async (e) => {
      if (e.affectsConfiguration('spg.path') || e.affectsConfiguration('spg.server.enable') || e.affectsConfiguration('spg.trace.server')) {
        restarts.length = 0;
        await stopServer();
        await startServer();
      }
    }),

    vscode.languages.registerCompletionItemProvider(LANG, {
      async provideCompletionItems(doc, position, _token, context) {
        // the ui and gl snippets are only for documents that attach those libraries (they are not in the global snippet list)
        const trigger = context && context.triggerCharacter;
        const snippetItems = [...uiSnippetItems(doc, trigger), ...glSnippetItems(doc, trigger)];
        if (!client || !client.alive) return snippetItems.length ? snippetItems : undefined;
        // '#' opens the list only right after `attach #` (the libraries); anywhere else
        // (a comment, a string, a `#>` directive) it stays quiet
        // '#' opens the libraries only right after `attach #`; '>' opens the directives only
        // when the line is just `#>`. anywhere else (a comment, a string, `a > b`) they stay quiet
        if (context && (context.triggerCharacter === '#' || context.triggerCharacter === '>')) {
          const before = doc.lineAt(position.line).text.slice(0, position.character);
          const ok = context.triggerCharacter === '#' ? /^\s*attach\s*#$/.test(before) : /^\s*#>$/.test(before);
          if (!ok) return undefined;
        }
        // ':' opens the type properties only on the second colon of `int::`; a lone `:` (a field
        // type, a map entry) stays quiet
        if (context && context.triggerCharacter === ':') {
          const before = doc.lineAt(position.line).text.slice(0, position.character);
          if (!/::$/.test(before)) return undefined;
        }
        flush(doc);
        try {
          const res = await client.request('textDocument/completion', {
            textDocument: { uri: doc.uri.toString() },
            position: { line: position.line, character: position.character },
          });
          return [...(res || []).map(toCompletionItem), ...snippetItems];
        } catch (e) {
          log(`completion failed: ${e.message}`);
          return snippetItems.length ? snippetItems : undefined;
        }
      },
    }, '.', '@', '#', '>', ':'), // '.' opens the member list as soon as it is typed; '@' opens the namespace list; '#' and '>' open the libraries (after `attach #`) and the directives (after `#>`); ':' opens the type properties on the second colon of `int::`

    // navigation and editing, each one asked of the server: F2 (rename, with the name check the
    // server does), Shift+F12 (references), Ctrl+Shift+O (outline), Ctrl+T (symbols in the project),
    // folding, inlay hints (the type of a `let`), highlights, hover and Go to Definition
    vscode.languages.registerRenameProvider(LANG, {
      async prepareRename(doc, position) {
        if (!client || !client.alive) throw new Error('the Spaghetti server is not running');
        flush(doc);
        const res = await client.request('textDocument/prepareRename', {
          textDocument: { uri: doc.uri.toString() },
          position: { line: position.line, character: position.character },
        });
        if (!res) throw new Error('only a name the program declares can be renamed here');
        return { range: toRange(res.range), placeholder: res.placeholder };
      },
      async provideRenameEdits(doc, position, newName) {
        if (!client || !client.alive) return undefined;
        flush(doc);
        // a refused name rejects with the server's reason, and VS Code shows it in the rename box
        const res = await client.request('textDocument/rename', {
          textDocument: { uri: doc.uri.toString() },
          position: { line: position.line, character: position.character },
          newName,
        });
        const edit = new vscode.WorkspaceEdit();
        for (const [uri, edits] of Object.entries((res && res.changes) || {})) {
          for (const e of edits) edit.replace(vscode.Uri.parse(uri), toRange(e.range), e.newText);
        }
        return edit;
      },
    }),

    vscode.languages.registerReferenceProvider(LANG, {
      async provideReferences(doc, position, context) {
        if (!client || !client.alive) return undefined;
        flush(doc);
        try {
          const res = await client.request('textDocument/references', {
            textDocument: { uri: doc.uri.toString() },
            position: { line: position.line, character: position.character },
            context: { includeDeclaration: context.includeDeclaration },
          });
          return (res || []).map((l) => new vscode.Location(vscode.Uri.parse(l.uri), toRange(l.range)));
        } catch (e) {
          log(`references failed: ${e.message}`);
          return undefined;
        }
      },
    }),

    // quick fixes: the lightbulb offers `Change to 'x'` when the compiler suggests a name
    vscode.languages.registerCodeActionsProvider(LANG, {
      async provideCodeActions(doc, range, context) {
        const ours = context.diagnostics.filter((d) => d.source === 'spg');
        if (!ours.length || !client || !client.alive) return [];
        flush(doc);
        try {
          const res = await client.request('textDocument/codeAction', {
            textDocument: { uri: doc.uri.toString() },
            range: {
              start: { line: range.start.line, character: range.start.character },
              end: { line: range.end.line, character: range.end.character },
            },
            context: {
              diagnostics: ours.map((d) => ({
                range: {
                  start: { line: d.range.start.line, character: d.range.start.character },
                  end: { line: d.range.end.line, character: d.range.end.character },
                },
                message: d.message,
                source: d.source,
                severity: 1,
              })),
            },
          });
          return (res || []).map((a) => {
            const action = new vscode.CodeAction(a.title, vscode.CodeActionKind.QuickFix);
            action.isPreferred = !!a.isPreferred;
            // VS Code keeps a fix tied to the diagnostic it answers, so the fix leaves with it
            const answered = a.diagnostics && a.diagnostics[0] && a.diagnostics[0].message;
            action.diagnostics = ours.filter((d) => d.message === answered);
            action.edit = new vscode.WorkspaceEdit();
            for (const [uri, edits] of Object.entries((a.edit && a.edit.changes) || {})) {
              for (const e of edits) action.edit.replace(vscode.Uri.parse(uri), toRange(e.range), e.newText);
            }
            return action;
          });
        } catch (e) {
          log(`quick fix failed: ${e.message}`);
          return [];
        }
      },
    }, {
      providedCodeActionKinds: [vscode.CodeActionKind.QuickFix],
    }),

    // Ctrl+click on a file name the program reads (attach, from, font, image) opens that file
    vscode.languages.registerDocumentLinkProvider(LANG, {
      async provideDocumentLinks(doc) {
        if (!client || !client.alive) return undefined;
        flush(doc);
        try {
          const res = await client.request('textDocument/documentLink', { textDocument: { uri: doc.uri.toString() } });
          return (res || []).map((l) => {
            const link = new vscode.DocumentLink(toRange(l.range), vscode.Uri.parse(l.target));
            link.tooltip = l.tooltip;
            return link;
          });
        } catch (e) {
          log(`document links failed: ${e.message}`);
          return undefined;
        }
      },
    }),

    // Shift+Alt+Right grows the selection through the chain the server answers: word, brackets, file
    vscode.languages.registerSelectionRangeProvider(LANG, {
      async provideSelectionRanges(doc, positions) {
        const fallback = positions.map((p) => new vscode.SelectionRange(new vscode.Range(p, p)));
        if (!client || !client.alive) return fallback;
        flush(doc);
        try {
          const res = await client.request('textDocument/selectionRange', {
            textDocument: { uri: doc.uri.toString() },
            positions: positions.map((p) => ({ line: p.line, character: p.character })),
          });
          return (res || []).map(toSelectionRange);
        } catch (e) {
          log(`selection range failed: ${e.message}`);
          return fallback;
        }
      },
    }),

    // Go to Type Definition: from a value to the struct or enum it has as its type
    vscode.languages.registerTypeDefinitionProvider(LANG, {
      async provideTypeDefinition(doc, position) {
        if (!client || !client.alive) return undefined;
        flush(doc);
        try {
          const res = await client.request('textDocument/typeDefinition', {
            textDocument: { uri: doc.uri.toString() },
            position: { line: position.line, character: position.character },
          });
          if (!res || !res.uri) return undefined;
          return new vscode.Location(vscode.Uri.parse(res.uri), toRange(res.range));
        } catch (e) {
          log(`type definition failed: ${e.message}`);
          return undefined;
        }
      },
    }),

    vscode.languages.registerDocumentSymbolProvider(LANG, {
      async provideDocumentSymbols(doc) {
        if (!client || !client.alive) return undefined;
        flush(doc);
        try {
          const res = await client.request('textDocument/documentSymbol', { textDocument: { uri: doc.uri.toString() } });
          return (res || []).map(toDocumentSymbol);
        } catch (e) {
          log(`outline failed: ${e.message}`);
          return undefined;
        }
      },
    }),

    vscode.languages.registerWorkspaceSymbolProvider({
      async provideWorkspaceSymbols(query) {
        if (!client || !client.alive) return [];
        try {
          const res = await client.request('workspace/symbol', { query });
          return (res || []).map((s) => new vscode.SymbolInformation(
            s.name, s.kind - 1, s.containerName || '',
            new vscode.Location(vscode.Uri.parse(s.location.uri), toRange(s.location.range))));
        } catch (e) {
          log(`workspace symbols failed: ${e.message}`);
          return [];
        }
      },
    }),

    vscode.languages.registerFoldingRangeProvider(LANG, {
      async provideFoldingRanges(doc) {
        if (!client || !client.alive) return undefined;
        flush(doc);
        try {
          const res = await client.request('textDocument/foldingRange', { textDocument: { uri: doc.uri.toString() } });
          return (res || []).map((r) => new vscode.FoldingRange(r.startLine, r.endLine));
        } catch (e) {
          log(`folding failed: ${e.message}`);
          return undefined;
        }
      },
    }),

    vscode.languages.registerInlayHintsProvider(LANG, {
      async provideInlayHints(doc, range) {
        if (!client || !client.alive) return [];
        flush(doc);
        try {
          const res = await client.request('textDocument/inlayHint', {
            textDocument: { uri: doc.uri.toString() },
            range: {
              start: { line: range.start.line, character: 0 },
              end: { line: range.end.line, character: 0 },
            },
          });
          return (res || []).map((h) => {
            const hint = new vscode.InlayHint(
              new vscode.Position(h.position.line, h.position.character),
              h.label,
              h.kind === 1 ? vscode.InlayHintKind.Type : undefined);
            hint.paddingLeft = !!h.paddingLeft;
            // the double click applies these edits: the type goes into the source
            hint.textEdits = (h.textEdits || []).map((e) => vscode.TextEdit.insert(
              new vscode.Position(e.range.start.line, e.range.start.character), e.newText));
            if (h.tooltip) hint.tooltip = new vscode.MarkdownString(h.tooltip.value);
            return hint;
          });
        } catch (e) {
          log(`inlay hints failed: ${e.message}`);
          return [];
        }
      },
    }),

    vscode.languages.registerDocumentHighlightProvider(LANG, {
      async provideDocumentHighlights(doc, position) {
        if (!client || !client.alive) return undefined;
        flush(doc);
        try {
          const res = await client.request('textDocument/documentHighlight', {
            textDocument: { uri: doc.uri.toString() },
            position: { line: position.line, character: position.character },
          });
          return (res || []).map((h) => new vscode.DocumentHighlight(toRange(h.range)));
        } catch (e) {
          log(`highlight failed: ${e.message}`);
          return undefined;
        }
      },
    }),

    vscode.languages.registerHoverProvider(LANG, {
      async provideHover(doc, position) {
        if (!client || !client.alive) return undefined;
        flush(doc);
        try {
          const res = await client.request('textDocument/hover', {
            textDocument: { uri: doc.uri.toString() },
            position: { line: position.line, character: position.character },
          });
          if (!res || !res.contents) return undefined;
          return new vscode.Hover(new vscode.MarkdownString(res.contents.value));
        } catch (e) {
          log(`hover failed: ${e.message}`);
          return undefined;
        }
      },
    }),

    vscode.languages.registerDefinitionProvider(LANG, {
      async provideDefinition(doc, position) {
        if (!client || !client.alive) return undefined;
        flush(doc);
        try {
          const res = await client.request('textDocument/definition', {
            textDocument: { uri: doc.uri.toString() },
            position: { line: position.line, character: position.character },
          });
          if (!res || !res.uri) return undefined;
          return new vscode.Location(vscode.Uri.parse(res.uri), toRange(res.range));
        } catch (e) {
          log(`definition failed: ${e.message}`);
          return undefined;
        }
      },
    }),

    // `Format Document` and format on save: the server answers with one edit that replaces
    // the whole file, or with none when the file is already formatted or cannot be formatted
    // safely (for example it has a syntax error)
    vscode.languages.registerDocumentFormattingEditProvider(LANG, {
      async provideDocumentFormattingEdits(doc) {
        if (!client || !client.alive) return undefined;
        flush(doc);
        try {
          const res = await client.request('textDocument/formatting', {
            textDocument: { uri: doc.uri.toString() },
            options: { tabSize: 4, insertSpaces: true },
          });
          return (res || []).map((e) => new vscode.TextEdit(
            new vscode.Range(e.range.start.line, e.range.start.character, e.range.end.line, e.range.end.character),
            e.newText));
        } catch (e) {
          log(`formatting failed: ${e.message}`);
          return undefined;
        }
      },
    }),
  );

  await startServer();
}

async function deactivate() {
  for (const t of debounce.values()) clearTimeout(t);
  debounce.clear();
  await stopServer();
}

module.exports = { activate, deactivate, LspClient };
