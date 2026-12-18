//! The language server over stdio (`cagara lsp`). Incremental sync (a change is
//! a range to apply, see `apply_change`); each open document is the root of its
//! own workspace, updated with `set_source` (reloaded when its imports change).
//! Imported files are read from disk.

// The threaded router (`serve`, its analysis thread and the batching helpers)
// is not used by the single-threaded WASI build, which keeps only the message
// handlers and the publishing path.
#![cfg_attr(target_os = "wasi", allow(dead_code))]

use crate::{analysis, uri};
use cagara_hir::workspace::Workspace;
use cagara_sql::Dialect;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
use lsp_types::notification::{
    Cancel, DidChangeConfiguration, DidChangeTextDocument, DidChangeWatchedFiles,
    DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument, LogMessage, Notification as _,
    PublishDiagnostics, ShowMessage,
};
use lsp_types::request::{
    CodeActionRequest, Completion, DocumentHighlightRequest, DocumentSymbolRequest,
    FoldingRangeRequest, Formatting, GotoDefinition, HoverRequest, InlayHintRequest,
    PrepareRenameRequest, References, Rename, Request as _, SemanticTokensFullRequest,
    SignatureHelpRequest, WorkspaceSymbolRequest,
};
use lsp_types::{
    CancelParams, CodeAction, CodeActionKind, CodeActionOrCommand, CodeActionParams,
    CodeActionProviderCapability, CompletionOptions, CompletionParams, CompletionResponse,
    Diagnostic, DiagnosticSeverity, DocumentFormattingParams, DocumentHighlight,
    DocumentHighlightParams, DocumentSymbolParams, DocumentSymbolResponse, FoldingRange,
    FoldingRangeParams, FoldingRangeProviderCapability, GotoDefinitionParams,
    GotoDefinitionResponse, Hover, HoverContents, HoverParams, HoverProviderCapability, InlayHint,
    InlayHintKind, InlayHintLabel, InlayHintParams, Location, LogMessageParams, MarkupContent,
    MarkupKind, MessageType, NumberOrString, OneOf, PrepareRenameResponse,
    PublishDiagnosticsParams, ReferenceParams, RenameOptions, RenameParams, SaveOptions,
    SemanticToken, SemanticTokenType, SemanticTokens, SemanticTokensFullOptions,
    SemanticTokensLegend, SemanticTokensOptions, SemanticTokensParams, SemanticTokensResult,
    SemanticTokensServerCapabilities, ServerCapabilities, ShowMessageParams, SignatureHelp,
    SignatureHelpOptions, SignatureInformation, SymbolInformation, TextDocumentPositionParams,
    TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncOptions,
    TextDocumentSyncSaveOptions, Uri, WorkspaceEdit, WorkspaceSymbolParams,
};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(crate) type Res<T> = Result<T, Box<dyn Error + Send + Sync>>;

struct Doc {
    path: PathBuf,
    /// The document text as the compiler sees it: without a leading UTF-8 BOM
    /// (a BOM is transport metadata and never enters a span). `bom` records
    /// whether the client's coordinate space has one, so positions crossing
    /// the protocol boundary can be shifted by its one UTF-16 unit.
    text: String,
    bom: bool,
    /// The `version` the client last sent. It goes back out with the
    /// diagnostics, so a client can tell a stale publish from a current one
    /// when they arrive out of order.
    version: Option<i32>,
}

struct State {
    /// Open documents, keyed by their URI string (`Uri` has interior
    /// mutability, so it is not a key itself).
    docs: HashMap<String, Doc>,
    /// All open buffers share one module graph. The selected root is changed
    /// for each request so imported unsaved files are visible everywhere.
    ws: Workspace,
    /// The target the documents are written for, from `cagara.dialect` or,
    /// when the editor names none, from the project's `cagara.toml`.
    ///
    /// [`Dialect::Ansi`] until one of those says otherwise, which is the right
    /// fallback: ANSI is the permissive target, so a document whose target nobody
    /// stated gets only the refusals that are about the program. Once it is set,
    /// the diagnostics here are the ones `cagara --dialect <that>` reports — see
    /// `analysis::diagnostics_with`.
    dialect: Dialect,
    /// Where `cagara.toml` is looked for when the editor names no dialect.
    ///
    /// The process's working directory, which the editor spawns the server in.
    /// The CLI starts its search there too, so both tools find the same manifest
    /// in a project opened at its root.
    cwd: PathBuf,
    /// The last settings object the client sent (`initialize` options or
    /// `workspace/didChangeConfiguration`), kept so a manifest change can be
    /// resolved again without asking the client. `None` until initialization
    /// names any; the resolver treats that like an empty setting.
    client_settings: Option<serde_json::Value>,
}

impl State {
    fn new() -> Self {
        Self {
            docs: HashMap::new(),
            ws: Workspace::from_source(""),
            dialect: Dialect::Ansi,
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            client_settings: None,
        }
    }

    fn buffers(&self) -> HashMap<PathBuf, String> {
        self.docs
            .values()
            .map(|d| (d.path.clone(), d.text.clone()))
            .collect()
    }

    fn rebuild(&mut self) {
        let Some((path, text)) = self
            .docs
            .values()
            .next()
            .map(|d| (d.path.clone(), d.text.clone()))
        else {
            self.ws = Workspace::from_source("");
            return;
        };
        let before = self.ws.texts_by_path();
        let buffers = self.buffers();
        self.ws = Workspace::open_with_buffers(&path, text, &buffers);
        // A rebuild marks every module as new; what matters is which documents
        // it made a *different* answer for. The graph is built from the same
        // buffers, so unless a file on disk changed under it, that is none of
        // them — and publishing all N documents to find that out is how a
        // rebuild turned into a minute of work.
        self.ws.take_needs_publish();
        let changed: Vec<bool> = self
            .ws
            .modules
            .iter()
            .map(|m| before.get(&m.path) != Some(&m.text))
            .collect();
        let roots: Vec<usize> = self
            .docs
            .values()
            .filter_map(|doc| self.ws.module_for_path(&doc.path))
            .collect();
        for root in roots {
            let reach = self.ws.modules_reachable_from(root);
            if changed
                .iter()
                .zip(&reach)
                .any(|(changed, reached)| *changed && *reached)
            {
                self.ws.mark_needs_publish(root);
            }
        }
    }

    fn select(&mut self, key: &str) -> bool {
        self.docs
            .get(key)
            .is_some_and(|d| self.ws.set_root_path(&d.path))
    }

    /// Every module an open document names, plus whatever the last `select` made
    /// the root.
    ///
    /// A workspace has one root, but the editor has as many as it has tabs. A
    /// project-wide question — find references, rename, go to symbol — has to see
    /// the whole set: a library does not import the files that use it, so from the
    /// library's own root the users are not reachable at all.
    fn open_roots(&self) -> Vec<usize> {
        let mut roots = vec![self.ws.root];
        for doc in self.docs.values() {
            if let Some(m) = self.ws.module_for_path(&doc.path) {
                if !roots.contains(&m) {
                    roots.push(m);
                }
            }
        }
        roots
    }

    /// Whether the open document's client coordinate space starts with a BOM.
    fn doc_bom(&self, key: &str) -> bool {
        self.docs.get(key).is_some_and(|d| d.bom)
    }

    /// Whether any open document at `path` has a client-visible BOM.
    fn path_bom(&self, path: &Path) -> bool {
        self.docs.values().any(|d| d.bom && d.path == path)
    }

    fn client_position(&self, key: &str, pos: lsp_types::Position) -> lsp_types::Position {
        position_from_client(self.doc_bom(key), pos)
    }

    fn server_range(&self, key: &str, range: lsp_types::Range) -> lsp_types::Range {
        range_from_client(self.doc_bom(key), range)
    }

    fn client_range(&self, key: &str, range: lsp_types::Range) -> lsp_types::Range {
        range_to_client(self.doc_bom(key), range)
    }

    fn client_range_for_path(&self, path: &Path, range: lsp_types::Range) -> lsp_types::Range {
        range_to_client(self.path_bom(path), range)
    }
}

/// A leading UTF-8 BOM is transport metadata for the compiler (never part of a
/// span), but a client whose document text contains it counts its one UTF-16
/// unit in positions. The server therefore stores BOM-free text and records
/// `bom` separately, shifting positions as they cross the protocol boundary.
const BOM: &str = "\u{feff}";

fn split_bom(text: &str) -> (&str, bool) {
    match text.strip_prefix(BOM) {
        Some(rest) => (rest, true),
        None => (text, false),
    }
}

fn position_from_client(bom: bool, pos: lsp_types::Position) -> lsp_types::Position {
    if bom && pos.line == 0 && pos.character > 0 {
        lsp_types::Position {
            line: 0,
            character: pos.character - 1,
        }
    } else {
        pos
    }
}

fn position_to_client(bom: bool, pos: lsp_types::Position) -> lsp_types::Position {
    if bom && pos.line == 0 {
        lsp_types::Position {
            line: 0,
            character: pos.character.saturating_add(1),
        }
    } else {
        pos
    }
}

fn range_from_client(bom: bool, range: lsp_types::Range) -> lsp_types::Range {
    lsp_types::Range {
        start: position_from_client(bom, range.start),
        end: position_from_client(bom, range.end),
    }
}

fn range_to_client(bom: bool, range: lsp_types::Range) -> lsp_types::Range {
    lsp_types::Range {
        start: position_to_client(bom, range.start),
        end: position_to_client(bom, range.end),
    }
}

/// Why a request got no result.
type Fail = (ErrorCode, String);

fn bad_params(e: serde_json::Error) -> Fail {
    (ErrorCode::InvalidParams, e.to_string())
}

fn json(v: serde_json::Result<serde_json::Value>) -> Result<serde_json::Value, Fail> {
    v.map_err(|e| (ErrorCode::InternalError, e.to_string()))
}

fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    match (p.downcast_ref::<&str>(), p.downcast_ref::<String>()) {
        (Some(s), _) => s.to_string(),
        (_, Some(s)) => s.clone(),
        _ => "unknown panic".into(),
    }
}

/// Serve LSP over stdin / stdout until the client shuts the server down.
/// A malformed message gets an error reply (or is logged, for a
/// notification), and a panic while handling one is reported the same way,
/// so neither ends the session.
///
/// `build` is what the binary says it is — version, commit, profile, target,
/// build time — and is announced in the client's log before anything else. It
/// is passed in because only `cagara-cli` can stamp its own build; this crate
/// is a library.
pub fn run(build: &str) -> Res<()> {
    #[cfg(target_os = "wasi")]
    {
        run_sync(build)
    }
    #[cfg(not(target_os = "wasi"))]
    {
        run_threaded(build)
    }
}

/// The threaded server used everywhere a thread can be spawned.
///
/// WASI preview1 has no threads, so the wasm build uses [`run_sync`] instead;
/// see there for what that costs.
#[cfg(not(target_os = "wasi"))]
fn run_threaded(build: &str) -> Res<()> {
    let (reader_tx, reader_rx) = crossbeam_channel::bounded::<Message>(0);
    let (writer_tx, writer_rx) = crossbeam_channel::bounded::<Message>(0);
    let _reader = std::thread::Builder::new()
        .name("cagara-lsp-reader".into())
        .spawn(move || {
            let stdin = std::io::stdin();
            let mut input = BufReader::new(stdin.lock());
            pump_reader(&mut input, reader_tx);
        })?;
    let writer = std::thread::Builder::new()
        .name("cagara-lsp-writer".into())
        .spawn(move || {
            let stdout = std::io::stdout();
            let mut output = stdout.lock();
            for msg in writer_rx {
                if let Err(e) = msg.write(&mut output) {
                    log(format_args!("cagara lsp: cannot write a message: {e}"));
                    break;
                }
            }
        })?;
    let conn = Connection {
        sender: writer_tx,
        receiver: reader_rx,
    };
    let result = serve(&conn, build);
    // Close the writer's channel so it drains and ends, then report the
    // protocol error (if any). The reader is detached: it may be blocked on
    // stdin after an early exit, and the process is ending anyway.
    drop(conn);
    let _ = writer.join();
    result
}

/// Write a diagnostic about the server itself without `eprintln!`, which
/// panics when stderr is closed (a common condition for editor-spawned
/// processes after the editor stops reading).
fn log(args: std::fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stderr().lock(), "{args}");
}

/// Parse one framed JSON-RPC payload, with the error kept as the message
/// [`pump_reader`] logs when the payload is not a message it understands.
fn parse_message(body: &[u8]) -> std::result::Result<Message, String> {
    let text = std::str::from_utf8(body).map_err(|e| e.to_string())?;
    serde_json::from_str::<Message>(text).map_err(|e| e.to_string())
}

/// Read and forward frames until EOF, the `exit` notification, or a framing
/// error.
///
/// A malformed JSON payload is a bad message, not a dead connection: its
/// `Content-Length` still framed it, so the next frame can be read. The
/// stock `lsp-server` stdio transport returns that error from its reader
/// thread, which disconnects the connection and ends the session; this loop
/// reports it and continues. Header/framing errors consume an unknown amount
/// of input, so those still end the read side.
fn pump_reader(input: &mut impl BufRead, sender: Sender<Message>) {
    loop {
        match read_frame(input) {
            Ok(None) => break,
            Ok(Some(body)) => match parse_message(&body) {
                Ok(msg) => {
                    let exit = matches!(
                        &msg,
                        Message::Notification(n) if n.method == "exit"
                    );
                    if sender.send(msg).is_err() {
                        break;
                    }
                    if exit {
                        break;
                    }
                }
                Err(e) => log(format_args!(
                    "cagara lsp: ignoring a malformed message: {e}"
                )),
            },
            Err(e) => {
                log(format_args!("cagara lsp: cannot read a message: {e}"));
                break;
            }
        }
    }
}

/// Read one `Content-Length`-framed body. Mirrors the wire format
/// `lsp-server` uses, but keeps framing errors separate from payload errors
/// so [`pump_reader`] can recover from the latter.
fn read_frame(input: &mut impl BufRead) -> std::io::Result<Option<Vec<u8>>> {
    let invalid = |message: String| std::io::Error::new(std::io::ErrorKind::InvalidData, message);
    let mut size = None;
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if !line.ends_with("\r\n") {
            return Err(invalid(format!("malformed header: {line:?}")));
        }
        let header = &line[..line.len() - 2];
        if header.is_empty() {
            break;
        }
        let Some((name, value)) = header.split_once(": ") else {
            return Err(invalid(format!("malformed header: {header:?}")));
        };
        if name.eq_ignore_ascii_case("Content-Length") {
            size = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|e| invalid(format!("bad Content-Length: {e}")))?,
            );
        }
    }
    let Some(size) = size else {
        return Err(invalid("no Content-Length".into()));
    };
    let mut body = vec![0u8; size];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

/// The single-threaded server for the WASI build.
///
/// WASI preview1 has no threads, so the reader/analysis/writer split of
/// [`run_threaded`] cannot be reproduced: `std::thread::spawn` returns an
/// error there. This loop handles each message on the reading thread, which
/// keeps the protocol working at the cost of not reading the next keystroke
/// while the current request is being answered. The extension runs this build
/// as the default server; a local native binary selected in its settings uses
/// the threaded path above.
#[cfg(target_os = "wasi")]
fn run_sync(build: &str) -> Res<()> {
    use std::io::stdout;

    let stdin = std::io::stdin();
    let mut input = BufReader::new(stdin.lock());
    let stdout = stdout();
    let mut output = stdout.lock();

    // The initialize handshake. `lsp_server::Connection::initialize` does this
    // through channels and a reader thread; with no threads the two frames are
    // read and answered directly.
    let params = 'initialize: loop {
        let Some(body) = read_frame(&mut input)? else {
            return Ok(());
        };
        let msg = match parse_message(&body) {
            Ok(msg) => msg,
            Err(e) => {
                log(format_args!(
                    "cagara lsp: ignoring a malformed message: {e}"
                ));
                continue;
            }
        };
        match msg {
            Message::Request(req) if req.method == "initialize" => {
                let result = serde_json::json!({
                    "capabilities": serde_json::to_value(capabilities())?,
                });
                write_message(&mut output, &Response::new_ok(req.id, result).into())?;
                break 'initialize req.params;
            }
            Message::Request(req) => {
                write_message(
                    &mut output,
                    &Response::new_err(
                        req.id.clone(),
                        ErrorCode::ServerNotInitialized as i32,
                        format!("expected initialize request, got {req:?}"),
                    )
                    .into(),
                )?;
            }
            Message::Notification(n) if n.method == "exit" => return Ok(()),
            _ => {}
        }
    };
    loop {
        let Some(body) = read_frame(&mut input)? else {
            return Ok(());
        };
        let msg = match parse_message(&body) {
            Ok(msg) => msg,
            Err(e) => {
                log(format_args!(
                    "cagara lsp: ignoring a malformed message: {e}"
                ));
                continue;
            }
        };
        match msg {
            Message::Notification(n) if n.method == "initialized" => break,
            other => {
                return Err(format!("expected initialized notification, got: {other:?}").into());
            }
        }
    }

    let (sender, receiver) = crossbeam_channel::unbounded::<Message>();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let init_settings = params.get("initializationOptions").cloned();
    let (dialect, notes) = resolve_start_dialect(init_settings.as_ref(), &cwd);
    for note in notes {
        note.send(&sender)?;
    }
    if dialect != Dialect::Ansi {
        sender.send(Message::Notification(Notification::new(
            LogMessage::METHOD.to_string(),
            serde_json::to_value(LogMessageParams {
                typ: MessageType::INFO,
                message: format!("cagara: dialect `{}`", cagara_sql::dialect::name(dialect)),
            })?,
        )))?;
    }
    sender.send(Message::Notification(Notification::new(
        LogMessage::METHOD.to_string(),
        serde_json::to_value(LogMessageParams {
            typ: MessageType::INFO,
            message: format!("cagara {build}"),
        })?,
    )))?;
    drain_messages(&receiver, &mut output)?;

    let mut state = State::new();
    state.dialect = dialect;
    state.client_settings = init_settings;

    loop {
        let Some(body) = read_frame(&mut input)? else {
            break;
        };
        let msg = match parse_message(&body) {
            Ok(msg) => msg,
            Err(e) => {
                log(format_args!(
                    "cagara lsp: ignoring a malformed message: {e}"
                ));
                continue;
            }
        };
        match msg {
            Message::Request(req) => {
                if req.method == "shutdown" {
                    sender.send(Message::Response(Response::new_ok(req.id, ())))?;
                    drain_messages(&receiver, &mut output)?;
                    // The protocol says exit follows shutdown. Waiting for it
                    // is what lets the editor observe a clean shutdown; EOF is
                    // equally final.
                    loop {
                        let Some(body) = read_frame(&mut input)? else {
                            return Ok(());
                        };
                        let msg = match parse_message(&body) {
                            Ok(msg) => msg,
                            Err(e) => {
                                log(format_args!(
                                    "cagara lsp: ignoring a malformed message: {e}"
                                ));
                                continue;
                            }
                        };
                        match msg {
                            Message::Notification(n) if n.method == "exit" => return Ok(()),
                            other => {
                                return Err(format!(
                                    "unexpected message during shutdown: {other:?}"
                                )
                                .into());
                            }
                        }
                    }
                }
                let Request { id, method, params } = req;
                let answer =
                    match catch_unwind(AssertUnwindSafe(|| request(&mut state, &method, params))) {
                        Ok(result) => result,
                        Err(p) => {
                            rebuild(&mut state);
                            Err((
                                ErrorCode::InternalError,
                                format!("internal error in {method}: {}", panic_message(&*p)),
                            ))
                        }
                    };
                let resp = match answer {
                    Ok(v) => Response::new_ok(id, v),
                    Err((code, msg)) => Response::new_err(id, code as i32, msg),
                };
                sender.send(Message::Response(resp))?;
            }
            Message::Notification(n) => {
                if n.method == "exit" {
                    break;
                }
                if n.method == Cancel::METHOD {
                    // Requests are answered before the next message is read in
                    // this loop, so there is no in-flight work a cancel could
                    // stop. Ignoring it leaves the client's request answered.
                    continue;
                }
                let method = n.method.clone();
                let refresh = matches!(
                    method.as_str(),
                    DidOpenTextDocument::METHOD
                        | DidChangeTextDocument::METHOD
                        | DidSaveTextDocument::METHOD
                        | DidChangeWatchedFiles::METHOD
                        | DidCloseTextDocument::METHOD
                );
                match catch_unwind(AssertUnwindSafe(|| notification(&sender, &mut state, n))) {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => log(format_args!("cagara lsp: {method}: {e}")),
                    Err(p) => {
                        rebuild(&mut state);
                        log(format_args!(
                            "cagara lsp: internal error in {method}: {}",
                            panic_message(&*p)
                        ));
                    }
                }
                if refresh {
                    if let Err(e) = publish_dirty(&sender, &mut state) {
                        log(format_args!("cagara lsp: publish: {e}"));
                    }
                }
            }
            Message::Response(_) => {}
        }
        drain_messages(&receiver, &mut output)?;
    }
    drain_messages(&receiver, &mut output)?;
    Ok(())
}

#[cfg(target_os = "wasi")]
fn write_message(out: &mut impl Write, msg: &Message) -> Res<()> {
    msg.write(out)?;
    Ok(())
}

#[cfg(target_os = "wasi")]
fn drain_messages(receiver: &Receiver<Message>, out: &mut impl Write) -> Res<()> {
    while let Ok(msg) = receiver.try_recv() {
        msg.write(out)?;
    }
    Ok(())
}

/// The capabilities this server advertises.
///
/// Shared by the threaded server and the single-threaded WASI build, so the
/// two answer the same editor feature set.
fn capabilities() -> ServerCapabilities {
    ServerCapabilities {
        // The options form, not the bare `TextDocumentSyncKind::INCREMENTAL`.
        // The bare form is a number, and a number has no room to say anything
        // about saving — so a client reads it as "no save notifications", and
        // the `didSave` handler below could never run. Measured: VS Code
        // registers its `DidSaveTextDocumentFeature` only when
        // `textDocumentSyncOptions.save` is set, so with the bare form the
        // handler was dead code that also made the save path untested.
        //
        // `change` stays incremental: the client sends the range it changed,
        // not the whole document. A 2000-line file costs a few dozen bytes per
        // keystroke instead of the file, and the server applies the edit to the
        // text it already has — see `apply_change`.
        //
        // `include_text` is asked for because it is what makes the save
        // authoritative. Without it a client may send only the URI, and a save
        // then has to be *inferred* from the file on disk; with it the text the
        // client saved arrives with the notification, which is the one thing a
        // client cannot be wrong about. A client that ignores it sends no text,
        // and the handler falls back to the file.
        text_document_sync: Some(TextDocumentSyncCapability::Options(
            TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(TextDocumentSyncKind::INCREMENTAL),
                save: Some(TextDocumentSyncSaveOptions::SaveOptions(SaveOptions {
                    include_text: Some(true),
                })),
                ..Default::default()
            },
        )),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        // Which argument of the call the cursor is in. `hover` says what a name is;
        // this says what the *next* argument should be, which is the question a
        // signature popup exists to answer.
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: None,
            retrigger_characters: None,
            work_done_progress_options: Default::default(),
        }),
        definition_provider: Some(OneOf::Left(true)),
        references_provider: Some(OneOf::Left(true)),
        // `analysis::rename_across` rewrites a definition's name and every use of it, in
        // every file that imports it, and a lambda parameter's name within its scope.
        // `prepare_rename_provider` is advertised with it: an editor that offers the
        // rename gesture needs to know, before the user types, whether the cursor is
        // on something renameable — a column name is not.
        rename_provider: Some(OneOf::Right(RenameOptions {
            prepare_provider: Some(true),
            work_done_progress_options: Default::default(),
        })),
        document_highlight_provider: Some(OneOf::Left(true)),
        // A definition in *any* open file. `documentSymbol` answers for one document,
        // which is what an outline needs; this is what "go to symbol" needs.
        workspace_symbol_provider: Some(OneOf::Left(true)),
        document_symbol_provider: Some(OneOf::Left(true)),
        document_formatting_provider: Some(OneOf::Left(true)),
        // Definitions whose body spans lines and `---` doc blocks. A file of table
        // declarations is otherwise a wall of text an editor cannot collapse.
        folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
        // Only what a grammar cannot know: whether a name is a table, a column, a
        // parameter or a function is resolution, not spelling.
        semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(
            SemanticTokensOptions {
                legend: SemanticTokensLegend {
                    token_types: analysis::TOKEN_TYPES
                        .iter()
                        .map(|t| SemanticTokenType::new(t))
                        .collect(),
                    token_modifiers: Vec::new(),
                },
                full: Some(SemanticTokensFullOptions::Bool(true)),
                range: Some(false),
                ..Default::default()
            },
        )),
        code_action_provider: Some(CodeActionProviderCapability::Simple(true)),
        // The inferred type of a definition that does not write one, at the end
        // of its name (`analysis::type_hints`).
        inlay_hint_provider: Some(OneOf::Left(true)),
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some(vec![".".into()]),
            ..Default::default()
        }),
        // The dialect arrives through `initializationOptions` and changes through
        // `workspace/didChangeConfiguration`. There is no server capability that
        // advertises the latter — the protocol has the client send it to every server
        // it has a configuration section for — so nothing is declared for it here. The
        // handler below is what makes it work, and the VS Code client is configured to
        // send it (see `editors/vscode`).
        ..Default::default()
    }
}

/// Initialize, then handle messages until shutdown or disconnect.
///
/// Two threads: this one only reads messages and routes them, and an analysis
/// thread owns the workspace and does the work. That split is what keeps
/// typing from queueing: while a document is being checked, further keystrokes
/// arrive and pile up here instead of waiting to be read. [`next_batch`] then
/// merges a burst of changes for one document into one notification, so every
/// edit is applied in order and the file is checked once — of the text the
/// user is actually looking at, not of a keystroke in the middle of the burst.
///
/// Answers are sent by the analysis thread over the same sender as the
/// diagnostics, so this loop never waits for one. That is what lets a
/// `$/cancelRequest` be read and honoured while the request it names is still
/// being computed: when the router waited on the answer, the cancel sat in the
/// socket until the answer nobody wanted had already gone out.
fn serve(conn: &Connection, build: &str) -> Res<()> {
    let caps = capabilities();
    // The return value is the client's `initialize` params, which is where the
    // configured dialect arrives. `Connection::initialize` builds the reply itself,
    // so this is the one place the request is visible without re-implementing it.
    let init_params = conn.initialize(serde_json::to_value(caps)?)?;
    // The editor's setting wins; when it names none, the project's manifest is
    // the same default the CLI would use. Reading it here is what makes the
    // editor and `cagara file.cagara` agree on a project that states its
    // dialect, instead of the editor always compiling for ANSI.
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let init_settings = init_params.get("initializationOptions").cloned();
    let (dialect, notes) = resolve_start_dialect(init_settings.as_ref(), &cwd);
    for note in notes {
        note.send(&conn.sender)?;
    }
    if dialect != Dialect::Ansi {
        conn.sender.send(Message::Notification(Notification::new(
            LogMessage::METHOD.to_string(),
            serde_json::to_value(LogMessageParams {
                typ: MessageType::INFO,
                message: format!("cagara: dialect `{}`", cagara_sql::dialect::name(dialect)),
            })?,
        )))?;
    }
    // The client logs this next to its own output, so the answer to "which
    // compiler is this window running" is in the log rather than in a guess.
    // A copy carries the copy's timestamp and a staged file looks new, so the
    // binary has to name itself.
    conn.sender.send(Message::Notification(Notification::new(
        LogMessage::METHOD.to_string(),
        serde_json::to_value(LogMessageParams {
            typ: MessageType::INFO,
            message: format!("cagara {build}"),
        })?,
    )))?;
    let (work, jobs) = crossbeam_channel::unbounded::<Work>();
    // The client's cancels, read by the router and honoured by the analysis
    // thread (see `Cancellations`).
    let cancelled = Arc::new(Cancellations::default());
    let sender = conn.sender.clone();
    let worker = std::thread::Builder::new()
        .name("cagara-analysis".into())
        // The analysis thread runs the same compilation the CLI does, which is
        // recursive in the program (see `cagara_hir::COMPILATION_STACK`); the
        // default 2 MiB a spawned thread gets is below what a composed predicate
        // needs in a debug build, and a stack overflow would abort the editor's
        // language server rather than publish a diagnostic.
        .stack_size(cagara_hir::COMPILATION_STACK)
        .spawn({
            let cancelled = Arc::clone(&cancelled);
            let init_settings = init_settings.clone();
            move || analyse(jobs, sender, cancelled, dialect, init_settings)
        })?;
    // A change is published for its own document immediately, so the file
    // being edited shows its diagnostics without waiting. Other open documents
    // may import it, so theirs are refreshed once the typing pauses — and only
    // those: the publish that follows a burst is the set of roots the workspace
    // invalidated, not every document that happens to be open.
    let debounce = Duration::from_millis(150);
    let mut publish_at: Option<Instant> = None;
    loop {
        let timeout = publish_at
            .map(|at| at.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_secs(3600));
        let msg = match conn.receiver.recv_timeout(timeout) {
            Ok(msg) => msg,
            Err(RecvTimeoutError::Timeout) => {
                publish_at = None;
                let _ = work.send(Work::Publish);
                continue;
            }
            // Disconnected; the writer thread will end with it.
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match msg {
            Message::Request(req) => {
                if conn.handle_shutdown(&req)? {
                    break;
                }
                let Request { id, method, params } = req;
                // Queued and not awaited: the analysis thread sends the answer
                // itself, so this loop goes straight back to reading. That is
                // the whole point — while a slow request is being computed, the
                // next keystroke, the next request and the cancel for this one
                // are still read instead of sitting in the socket.
                cancelled.queued(&id);
                if work.send(Work::Request { id, method, params }).is_err() {
                    break;
                }
            }
            Message::Notification(n) => {
                // Handled here, not forwarded: the analysis thread has no
                // handler for it, and a cancel queued behind the request it
                // names would be read only after that request was answered —
                // which is exactly the request the client wanted stopped.
                if n.method == Cancel::METHOD {
                    match serde_json::from_value::<CancelParams>(n.params) {
                        Ok(p) => cancelled.cancel(request_id(p.id)),
                        // A cancel without an id names nothing. It is not a
                        // reason to end the session.
                        Err(e) => {
                            log(format_args!("cagara lsp: {}: {e}", Cancel::METHOD));
                        }
                    }
                    continue;
                }
                // These change the text the other documents are checked
                // against, so the documents whose modules moved have their
                // diagnostics refreshed once the stream goes quiet. Which ones
                // moved is the workspace's answer (`Workspace::take_needs_publish`),
                // not a guess made here.
                let refresh = matches!(
                    n.method.as_str(),
                    DidOpenTextDocument::METHOD
                        | DidChangeTextDocument::METHOD
                        | DidSaveTextDocument::METHOD
                        | DidChangeWatchedFiles::METHOD
                        | DidCloseTextDocument::METHOD
                );
                if work.send(Work::Notify(n)).is_err() {
                    break;
                }
                if refresh {
                    publish_at = Some(Instant::now() + debounce);
                }
            }
            Message::Response(_) => {}
        }
    }
    // The analysis thread ends when its channel closes. It is joined *before*
    // anything is answered from here: once it is gone, an id still in flight is
    // provably unanswered, so this cannot turn into a second response to a
    // request it did answer. A request whose answer never came is still a
    // request the client is waiting on, so it gets an error rather than
    // silence.
    drop(work);
    let _ = worker.join();
    for id in cancelled.unfinished() {
        let _ = conn.sender.send(Message::Response(Response::new_err(
            id,
            ErrorCode::InternalError as i32,
            "internal error: analysis stopped before answering".into(),
        )));
    }
    Ok(())
}

/// A protocol id as a `RequestId`: the id on the wire is a number or a string,
/// which is the pair `RequestId` holds.
fn request_id(id: NumberOrString) -> RequestId {
    match id {
        NumberOrString::Number(n) => RequestId::from(n),
        NumberOrString::String(s) => RequestId::from(s),
    }
}

/// How many cancels the router remembers before the request they name arrives.
///
/// Messages are read in order, so a cancel is normally for a request that is
/// already queued — the in-flight set answers that without any remembering.
/// This only has to cover the odd cancel read before its request; an id
/// evicted from here is simply computed, which is what the server did before
/// it honoured cancels at all.
const REMEMBERED_CANCELS: usize = 64;

/// The requests a client has cancelled, and the ones still waiting for an
/// answer.
///
/// Shared by the router and the analysis thread because they never otherwise
/// speak about a request once it is queued: the answer goes straight to the
/// client. The router is the only writer of cancels — a `$/cancelRequest` is
/// read there and never reaches `notification()` — and the analysis thread is
/// the reader, both before it computes (so a cancelled request costs nothing)
/// and again before it replies (a cancel that arrived while the answer was
/// being computed must not be answered with a result the client no longer
/// wants).
#[derive(Default)]
struct Cancellations {
    /// `VecDeque` rather than a set: the cap is a count of recent ids, and the
    /// oldest is the one worth forgetting.
    cancelled: Mutex<std::collections::VecDeque<RequestId>>,
    /// Queued and not yet answered, so a cancel for a request that will arrive
    /// can be told from one for a request that never will, and so a shutdown
    /// can answer every request the client is still waiting on.
    in_flight: Mutex<HashSet<RequestId>>,
    /// The recently answered ids. JSON-RPC ids are the client's to reuse, and a
    /// cancel that arrives *after* its answer (it raced the response) must not be
    /// remembered as an early cancel and cancel the next request that reuses the
    /// id. A bounded deque for the same reason as `cancelled`: only the recent
    /// past is worth knowing.
    answered: Mutex<std::collections::VecDeque<RequestId>>,
}

impl Cancellations {
    /// Both sets only ever have an id inserted or removed, so a lock poisoned
    /// by a panic elsewhere is still consistent; taking it rather than
    /// unwrapping is what keeps one panic from making the server unable to
    /// answer anything afterwards.
    fn cancelled(&self) -> MutexGuard<'_, std::collections::VecDeque<RequestId>> {
        self.cancelled.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn in_flight(&self) -> MutexGuard<'_, HashSet<RequestId>> {
        self.in_flight.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The router: a request is on its way to the analysis thread.
    fn queued(&self, id: &RequestId) {
        self.in_flight().insert(id.clone());
    }

    /// The router: the client asked for `id` to be cancelled.
    ///
    /// A cancel that arrives *after* the answer is not about anything: the id was
    /// answered and removed, and remembering it would cancel the next request
    /// that reuses the id — JSON-RPC ids are the client's to reuse. A cancel for
    /// an id that has neither been answered nor queued is the opposite case: it
    /// raced ahead of its request (the shipped test drives exactly that order),
    /// so it is remembered and the request is stopped as soon as it arrives.
    fn cancel(&self, id: RequestId) {
        let in_flight = self.in_flight().contains(&id);
        let answered = self
            .answered
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&id);
        if answered && !in_flight {
            return;
        }
        let mut cancelled = self.cancelled();
        cancelled.retain(|known| known != &id);
        cancelled.push_back(id);
        if cancelled.len() > REMEMBERED_CANCELS {
            cancelled.pop_front();
        }
    }

    /// The analysis thread: has this request been cancelled?
    fn is_cancelled(&self, id: &RequestId) -> bool {
        self.cancelled().contains(id)
    }

    /// The analysis thread: this request has its answer, so forget both marks.
    fn answered(&self, id: &RequestId) {
        self.cancelled().retain(|known| known != id);
        self.in_flight().remove(id);
        let mut answered = self.answered.lock().unwrap_or_else(|e| e.into_inner());
        answered.retain(|known| known != id);
        answered.push_back(id.clone());
        if answered.len() > REMEMBERED_CANCELS {
            answered.pop_front();
        }
    }

    /// The router, once the analysis thread has ended: the ids it never
    /// answered.
    fn unfinished(&self) -> Vec<RequestId> {
        self.in_flight().iter().cloned().collect()
    }
}

/// The answer to a request the client cancelled.
///
/// The protocol requires a response to every request, so a cancelled one is
/// answered rather than dropped — with the error code that says "you asked me
/// to stop", so the editor can discard it instead of drawing a stale hover.
fn cancelled_fail(method: &str) -> Fail {
    (
        ErrorCode::RequestCanceled,
        format!("{method}: cancelled by the client"),
    )
}

/// Work for the analysis thread.
enum Work {
    /// A request to answer. It carries its id rather than a reply channel: the
    /// answer is a `Message::Response` sent to the client directly, so the
    /// router never has to wait for one to keep reading.
    Request {
        id: RequestId,
        method: String,
        params: serde_json::Value,
    },
    Notify(Notification),
    /// Refresh the diagnostics of every open document.
    Publish,
}

/// Everything already queued, with each document's burst of changes merged
/// into one notification.
struct Batch {
    notify: Vec<Notification>,
    requests: Vec<Work>,
    publish: bool,
}

/// The analysis thread: own the workspace, do the work, never read stdin.
///
/// Notifications are handled before the requests of the same batch, and that
/// order is deliberate: a request is read from a client that has already
/// applied its own edits, so the text it asks about is the newest one. Running
/// the batch's notifications first means a request that was queued behind a
/// keystroke answers about the text that keystroke produced — never about the
/// text the client has already moved past. (A request that has to see older
/// text is a request for a versioned document, which this server does not
/// keep.)
fn analyse(
    jobs: Receiver<Work>,
    sender: Sender<Message>,
    cancelled: Arc<Cancellations>,
    dialect: Dialect,
    client_settings: Option<serde_json::Value>,
) {
    let mut state = State::new();
    state.dialect = dialect;
    state.client_settings = client_settings;
    while let Some(batch) = next_batch(&jobs) {
        for n in batch.notify {
            let method = n.method.clone();
            match catch_unwind(AssertUnwindSafe(|| notification(&sender, &mut state, n))) {
                Ok(Ok(())) => {}
                Ok(Err(e)) => log(format_args!("cagara lsp: {method}: {e}")),
                Err(p) => {
                    rebuild(&mut state);
                    log(format_args!(
                        "cagara lsp: internal error in {method}: {}",
                        panic_message(&*p)
                    ));
                }
            }
        }
        for job in batch.requests {
            let Work::Request { id, method, params } = job else {
                unreachable!("only requests are collected here");
            };
            // Checked before the work and again after it: a cancel can arrive
            // while the answer is being computed, and answering with the result
            // it cancelled is the one thing a cancel exists to prevent. A
            // cancelled request is still answered — with `RequestCancelled` —
            // because a client is waiting for a response either way.
            let answer = if cancelled.is_cancelled(&id) {
                Err(cancelled_fail(&method))
            } else {
                match catch_unwind(AssertUnwindSafe(|| request(&mut state, &method, params))) {
                    Ok(result) => result,
                    Err(p) => {
                        rebuild(&mut state);
                        Err((
                            ErrorCode::InternalError,
                            format!("internal error in {method}: {}", panic_message(&*p)),
                        ))
                    }
                }
            };
            let answer = if cancelled.is_cancelled(&id) {
                Err(cancelled_fail(&method))
            } else {
                answer
            };
            cancelled.answered(&id);
            let resp = match answer {
                Ok(v) => Response::new_ok(id, v),
                Err((code, msg)) => Response::new_err(id, code as i32, msg),
            };
            // The writer thread is gone when this fails; there is nobody left
            // to answer, so stop rather than keep analysing.
            if sender.send(Message::Response(resp)).is_err() {
                return;
            }
        }
        if batch.publish {
            if let Err(e) = publish_dirty(&sender, &mut state) {
                log(format_args!("cagara lsp: publish: {e}"));
            }
        }
    }
}

/// Wait for one message, then take everything else already queued.
///
/// Requests are all kept — each needs its own answer — and so is every change:
/// a burst of edits for one document is merged into a single `didChange`
/// carrying all of them (see [`coalesce_changes`]), which is what makes the
/// analysis run once per document per burst without losing an edit.
fn next_batch(jobs: &Receiver<Work>) -> Option<Batch> {
    let first = jobs.recv().ok()?;
    let mut batch = Batch {
        notify: Vec::new(),
        requests: Vec::new(),
        publish: false,
    };
    for work in std::iter::once(first).chain(jobs.try_iter()) {
        match work {
            Work::Notify(n) => batch.notify.push(n),
            Work::Publish => batch.publish = true,
            request @ Work::Request { .. } => batch.requests.push(request),
        }
    }
    batch.notify = coalesce_changes(batch.notify);
    Some(batch)
}

/// Merge a run of `didChange` notifications for one document into one.
///
/// A ranged edit is relative to the text the edit before it produced, so every
/// change in a burst has to be applied, in order. Keeping only the last one —
/// which is what this used to do — applied its range to text it was never
/// written against: a burst that renamed a definition and then edited another
/// line lost the rename, because the rename's text existed only in the change
/// that was dropped. What can be coalesced is the analysis, not the edits: the
/// merged notification carries all of a burst's changes and the newest version,
/// and the analysis thread's `for change in p.content_changes` applies them in
/// order, so a burst of ten keystrokes still costs one check of the text the
/// user is looking at.
///
/// The merged notification sits where the first one was, so a document's
/// changes are still handled in the order the client sent them relative to
/// everything else. A `didOpen`, `didSave` or `didClose` for the same document
/// is a barrier: those reset or overwrite the text the earlier changes were
/// relative to, so changes on either side of one are never merged. A
/// notification for another document is not a barrier — it does not touch this
/// document's text.
fn coalesce_changes(notifications: Vec<Notification>) -> Vec<Notification> {
    // Where each document's open run of changes sits in `out`. A document has
    // an entry exactly while changes after its last barrier are being merged.
    let mut open: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Notification> = Vec::with_capacity(notifications.len());
    for n in notifications {
        let Some(uri) = text_document_uri(&n) else {
            out.push(n);
            continue;
        };
        match n.method.as_str() {
            DidChangeTextDocument::METHOD => match open.get(&uri) {
                Some(&at) => merge_changes(&mut out[at], n),
                None => {
                    open.insert(uri, out.len());
                    out.push(n);
                }
            },
            // The only other notifications with a `textDocument` are the
            // barriers: they close the run, so the next change for this
            // document starts a new notification after them.
            _ => {
                open.remove(&uri);
                out.push(n);
            }
        }
    }
    out
}

/// The document a notification opens, edits, saves or closes, by URI.
fn text_document_uri(n: &Notification) -> Option<String> {
    match n.method.as_str() {
        DidOpenTextDocument::METHOD
        | DidChangeTextDocument::METHOD
        | DidSaveTextDocument::METHOD
        | DidCloseTextDocument::METHOD => n
            .params
            .pointer("/textDocument/uri")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        _ => None,
    }
}

/// Move `later`'s changes onto the end of `earlier`, and take its version.
///
/// The version has to be the client's newest: the merged notification produces
/// the text of the last change, and diagnostics echo the version back, so a
/// stale number would let a client read a current publish as out of order.
fn merge_changes(earlier: &mut Notification, mut later: Notification) {
    // Read the version before taking the changes: `take` leaves a null behind,
    // but the two live in different objects and a reader should not have to
    // check that.
    let version = later
        .params
        .pointer("/textDocument/version")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let more = later
        .params
        .get_mut("contentChanges")
        .map(serde_json::Value::take);
    if let (Some(serde_json::Value::Array(changes)), Some(serde_json::Value::Array(more))) =
        (earlier.params.get_mut("contentChanges"), more)
    {
        changes.extend(more);
    }
    earlier.params["textDocument"]["version"] = version;
}

/// A panic may have left a workspace half-updated (completion edits the
/// text in place); start each one over from what the client last sent.
fn rebuild(state: &mut State) {
    let _ = catch_unwind(AssertUnwindSafe(|| state.rebuild()));
}

/// The key a document is stored under.
///
/// `didOpen` inserts with this and every request selects with it. Building the
/// key in one place is what keeps the two conventions identical: a mismatch
/// yields an empty result rather than an error.
fn doc_key(uri: &Uri) -> String {
    uri.as_str().to_string()
}

/// Apply one LSP range edit to `text`.
///
/// Positions are UTF-16 line/character pairs, which is what the protocol
/// counts and not what Rust strings count: a column is a number of `u16` code
/// units, so a character outside the basic plane counts as two. The conversion
/// is done here rather than by editing bytes, because a byte offset computed
/// from a UTF-16 column lands inside a character and panics on the next slice.
///
/// A range that does not fit the text — a client and server that disagree
/// about the version — replaces nothing rather than panicking: the next
/// `didOpen` (or a full-document change) resynchronises, and an editor must not
/// be able to end the session with a stale offset.
/// Apply one incremental edit, or `None` when the range cannot name a place in
/// `text`.
///
/// A character past the end of its line is **clamped** to the line's end, as the
/// protocol requires: some clients send a column past the text for "end of
/// line", and dropping that edit left the document permanently one edit behind
/// while the version advanced. A line that does not exist, or a column inside a
/// UTF-16 surrogate pair, is still refused — there is no place it could mean.
fn apply_change(text: &str, range: lsp_types::Range, replacement: &str) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let offset = |p: lsp_types::Position| -> Option<usize> {
        let line = *lines.get(p.line as usize)?;
        let line_start = lines
            .iter()
            .take(p.line as usize)
            .map(|l| l.len() + 1)
            .sum::<usize>();
        let mut units = 0u32;
        for (i, c) in line.char_indices() {
            if units == p.character {
                return Some(line_start + i);
            }
            let next = units + c.len_utf16() as u32;
            if next > p.character {
                // The column is between the halves of a surrogate pair: no
                // offset can land there.
                return None;
            }
            units = next;
        }
        // Past the last character (or exactly at the end): the end of the line.
        Some(line_start + line.len())
    };
    match (offset(range.start), offset(range.end)) {
        (Some(a), Some(b)) if a <= b && b <= text.len() => {
            let mut out = String::with_capacity(text.len() - (b - a) + replacement.len());
            out.push_str(&text[..a]);
            out.push_str(replacement);
            out.push_str(&text[b..]);
            Some(out)
        }
        _ => None,
    }
}

fn apply_client_change(
    text: &str,
    bom: bool,
    range: lsp_types::Range,
    replacement: &str,
) -> Option<(String, bool)> {
    if !bom {
        let next = apply_change(text, range, replacement)?;
        if range.start.line == 0 && range.start.character == 0 && replacement.starts_with(BOM) {
            let (body, _) = split_bom(&next);
            Some((body.to_string(), true))
        } else {
            Some((next, false))
        }
    } else if range.start.line == 0 && range.start.character == 0 {
        // The range starts at the client's BOM. A zero-width insertion before
        // it keeps the old BOM as content after the inserted text; any wider
        // range consumes the BOM, so the new text decides whether one remains.
        let before_bom = range.end.line == 0 && range.end.character == 0;
        let next_bom = replacement.starts_with(BOM);
        let body = if next_bom {
            &replacement[BOM.len()..]
        } else {
            replacement
        };
        if before_bom {
            let mut next = String::with_capacity(body.len() + BOM.len() + text.len());
            next.push_str(body);
            next.push_str(BOM);
            next.push_str(text);
            Some((next, next_bom))
        } else {
            let end = if range.end.line == 0 {
                lsp_types::Position {
                    line: 0,
                    character: range.end.character.saturating_sub(1),
                }
            } else {
                range.end
            };
            let server_range = lsp_types::Range {
                start: lsp_types::Position {
                    line: 0,
                    character: 0,
                },
                end,
            };
            let next = apply_change(text, server_range, body)?;
            Some((next, next_bom))
        }
    } else {
        let server_range = lsp_types::Range {
            start: position_from_client(true, range.start),
            end: position_from_client(true, range.end),
        };
        let next = apply_change(text, server_range, replacement)?;
        Some((next, true))
    }
}

fn request(
    state: &mut State,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, Fail> {
    match method {
        HoverRequest::METHOD => {
            let p: HoverParams = serde_json::from_value(params).map_err(bad_params)?;
            let tp = p.text_document_position_params;
            let key = doc_key(&tp.text_document.uri);
            let position = state.client_position(&key, tp.position);
            let h = state
                .select(&key)
                .then(|| analysis::hover(&state.ws, position))
                .flatten();
            json(serde_json::to_value(h.map(|value| Hover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value,
                }),
                range: None,
            })))
        }
        GotoDefinition::METHOD => {
            let p: GotoDefinitionParams = serde_json::from_value(params).map_err(bad_params)?;
            let tp = p.text_document_position_params;
            let key = doc_key(&tp.text_document.uri);
            let position = state.client_position(&key, tp.position);
            let locs: Vec<Location> = if state.select(&key) {
                analysis::definition(&state.ws, position)
            } else {
                vec![]
            }
            .into_iter()
            .filter_map(|(path, range)| {
                let range = state.client_range_for_path(&path, range);
                Some(Location {
                    uri: uri::from_path(&path)?,
                    range,
                })
            })
            .collect();
            json(serde_json::to_value(
                (!locs.is_empty()).then_some(GotoDefinitionResponse::Array(locs)),
            ))
        }
        References::METHOD => {
            let p: ReferenceParams = serde_json::from_value(params).map_err(bad_params)?;
            let tp = p.text_document_position;
            let key = doc_key(&tp.text_document.uri);
            // Each reference carries its own path: a use can be in a file that
            // imports the definition, and a `Location` naming the requesting document
            // would open the wrong file at a plausible position.
            let position = state.client_position(&key, tp.position);
            let selected = state.select(&key);
            // Every open document is a root: from the definition's file, the files
            // that import it are not reachable, so a single-root search listed the
            // declaration and none of its uses.
            let roots = state.open_roots();
            let locs: Option<Vec<Location>> = selected.then(|| {
                analysis::references_across(
                    &state.ws,
                    &roots,
                    position,
                    p.context.include_declaration,
                )
                .into_iter()
                .filter_map(|(path, range)| {
                    let range = state.client_range_for_path(&path, range);
                    Some(Location {
                        uri: uri::from_path(&path)?,
                        range,
                    })
                })
                .collect()
            });
            json(serde_json::to_value(locs))
        }
        PrepareRenameRequest::METHOD => {
            let p: TextDocumentPositionParams =
                serde_json::from_value(params).map_err(bad_params)?;
            let key = doc_key(&p.text_document.uri);
            let position = state.client_position(&key, p.position);
            let r: Option<PrepareRenameResponse> = state
                .select(&key)
                .then(|| {
                    analysis::prepare_rename(&state.ws, position)
                        .ok()
                        .map(|range| PrepareRenameResponse::Range(state.client_range(&key, range)))
                })
                .flatten();
            json(serde_json::to_value(r))
        }
        Rename::METHOD => {
            let p: RenameParams = serde_json::from_value(params).map_err(bad_params)?;
            let key = doc_key(&p.text_document_position.text_document.uri);
            let position = state.client_position(&key, p.text_document_position.position);
            let selected = state.select(&key);
            let roots = state.open_roots();
            let outcome = if selected {
                analysis::rename_across(&state.ws, &roots, position, &p.new_name)
            } else {
                // A document the server was never told about: nothing to rename, and
                // an empty edit set says that without pretending to have looked.
                analysis::Rename::Edits(Vec::new())
            };
            match outcome {
                analysis::Rename::Edits(files) => {
                    // An empty edit set is a valid answer: the file already says what
                    // was asked for. `null` would be read as "no such name", which is
                    // a different thing.
                    // `lsp_types::Uri` has interior mutability, which `clippy` reads as
                    // a mutable key. It is what the protocol's `changes` map is keyed
                    // by, so the allow sits on the map rather than on the method.
                    #[allow(clippy::mutable_key_type)]
                    let mut changes: HashMap<Uri, Vec<lsp_types::TextEdit>> = HashMap::new();
                    for (path, edits) in files {
                        if let Some(u) = uri::from_path(&path) {
                            let edits = edits
                                .into_iter()
                                .map(|mut edit| {
                                    edit.range = state.client_range_for_path(&path, edit.range);
                                    edit
                                })
                                .collect();
                            changes.insert(u, edits);
                        }
                    }
                    json(serde_json::to_value(Some(WorkspaceEdit {
                        changes: Some(changes),
                        ..Default::default()
                    })))
                }
                // A refusal is a request error, not an empty edit: an editor that got
                // `null` would say "nothing to change" and the user would believe the
                // rename happened.
                analysis::Rename::Refused(why) => Err((ErrorCode::InvalidRequest, why)),
            }
        }
        SemanticTokensFullRequest::METHOD => {
            let p: SemanticTokensParams = serde_json::from_value(params).map_err(bad_params)?;
            let key = doc_key(&p.text_document.uri);
            let data: Option<SemanticTokensResult> = state.select(&key).then(|| {
                let tokens = analysis::semantic_tokens(&state.ws);
                let mut data = analysis::encode_tokens(&tokens);
                // Only the first token on line 0 starts from the client's
                // origin; later deltas are relative to the previous token.
                if state.doc_bom(&key) {
                    if let Some(first) = data.first_mut() {
                        if first[0] == 0 {
                            first[1] = first[1].saturating_add(1);
                        }
                    }
                }
                SemanticTokensResult::Tokens(SemanticTokens {
                    result_id: None,
                    data: data
                        .into_iter()
                        .map(
                            |[delta_line, delta_start, length, token_type, token_modifiers]| {
                                SemanticToken {
                                    delta_line,
                                    delta_start,
                                    length,
                                    token_type,
                                    token_modifiers_bitset: token_modifiers,
                                }
                            },
                        )
                        .collect(),
                })
            });
            json(serde_json::to_value(data))
        }
        WorkspaceSymbolRequest::METHOD => {
            let _p: WorkspaceSymbolParams = serde_json::from_value(params).map_err(bad_params)?;
            // Every open document shares one module graph (`State::ws`), so the search
            // runs once over it rather than once per document. The root is whichever
            // was selected last, and every open buffer is in the graph, so the answer
            // covers them all.
            // Every open document, for the reason `references` and `rename` use the
            // same set: "go to symbol" is project-wide, and the workspace's one root
            // is whichever tab was last selected.
            let roots = state.open_roots();
            let found = analysis::workspace_symbols_across(&state.ws, &roots);
            let mut syms: Vec<SymbolInformation> = found
                .into_iter()
                .filter_map(|(path, range, name, kind)| {
                    // A path the editor cannot open is not a location. The prelude is
                    // filtered out in `workspace_symbols`; this is the same rule for
                    // anything else without a real path.
                    let u = uri::from_path(&path)?;
                    let range = state.client_range_for_path(&path, range);
                    Some(SymbolInformation {
                        name,
                        kind,
                        tags: None,
                        #[allow(deprecated)]
                        deprecated: None,
                        location: Location { uri: u, range },
                        container_name: None,
                    })
                })
                .collect();
            // Stable order, so the editor's list does not reshuffle between keystrokes.
            syms.sort_by(|a, b| {
                a.name
                    .cmp(&b.name)
                    .then_with(|| a.location.uri.as_str().cmp(b.location.uri.as_str()))
            });
            json(serde_json::to_value(Some(syms)))
        }
        SignatureHelpRequest::METHOD => {
            let p: TextDocumentPositionParams =
                serde_json::from_value(params).map_err(bad_params)?;
            let key = doc_key(&p.text_document.uri);
            let position = state.client_position(&key, p.position);
            let help: Option<SignatureHelp> = state
                .select(&key)
                .then(|| analysis::signature_help(&state.ws, position))
                .flatten()
                .map(|(sigs, active)| SignatureHelp {
                    signatures: sigs
                        .into_iter()
                        .map(|label| SignatureInformation {
                            label,
                            documentation: None,
                            parameters: None,
                            active_parameter: Some(active as u32),
                        })
                        .collect(),
                    active_signature: Some(0),
                    active_parameter: Some(active as u32),
                });
            json(serde_json::to_value(help))
        }
        FoldingRangeRequest::METHOD => {
            let p: FoldingRangeParams = serde_json::from_value(params).map_err(bad_params)?;
            let key = doc_key(&p.text_document.uri);
            let ranges: Option<Vec<FoldingRange>> = state.select(&key).then(|| {
                let mut ranges = analysis::folding_ranges(&state.ws);
                if state.doc_bom(&key) {
                    for range in &mut ranges {
                        if range.start_line == 0 {
                            if let Some(character) = &mut range.start_character {
                                *character = character.saturating_add(1);
                            }
                        }
                        if range.end_line == 0 {
                            if let Some(character) = &mut range.end_character {
                                *character = character.saturating_add(1);
                            }
                        }
                    }
                }
                ranges
            });
            json(serde_json::to_value(ranges))
        }
        DocumentHighlightRequest::METHOD => {
            let p: DocumentHighlightParams = serde_json::from_value(params).map_err(bad_params)?;
            let tp = p.text_document_position_params;
            let key = doc_key(&tp.text_document.uri);
            let position = state.client_position(&key, tp.position);
            let hs: Option<Vec<DocumentHighlight>> = state.select(&key).then(|| {
                analysis::highlights(&state.ws, position)
                    .into_iter()
                    .map(|(range, kind)| DocumentHighlight {
                        range: state.client_range(&key, range),
                        kind: Some(kind),
                    })
                    .collect()
            });
            json(serde_json::to_value(hs))
        }
        DocumentSymbolRequest::METHOD => {
            let p: DocumentSymbolParams = serde_json::from_value(params).map_err(bad_params)?;
            let key = doc_key(&p.text_document.uri);
            let bom = state.doc_bom(&key);
            let ss = state.select(&key).then(|| {
                let mut symbols = analysis::symbols(&state.ws);
                if bom {
                    for symbol in &mut symbols {
                        shift_document_symbol(symbol, bom);
                    }
                }
                symbols
            });
            json(serde_json::to_value(ss.map(DocumentSymbolResponse::Nested)))
        }
        Completion::METHOD => {
            let p: CompletionParams = serde_json::from_value(params).map_err(bad_params)?;
            let tp = p.text_document_position;
            let key = doc_key(&tp.text_document.uri);
            let position = state.client_position(&key, tp.position);
            let items = state
                .select(&key)
                .then(|| analysis::completion(&mut state.ws, position));
            json(serde_json::to_value(items.map(CompletionResponse::Array)))
        }
        CodeActionRequest::METHOD => {
            let p: CodeActionParams = serde_json::from_value(params).map_err(bad_params)?;
            let key = doc_key(&p.text_document.uri);
            let uri = p.text_document.uri;
            let range = state.server_range(&key, p.range);
            let bom = state.doc_bom(&key);
            let fixes = if state.select(&key) {
                analysis::code_actions(&state.ws, range)
            } else {
                Vec::new()
            };
            let actions: Vec<CodeActionOrCommand> = fixes
                .into_iter()
                .map(|f| {
                    let edits = f
                        .edits
                        .into_iter()
                        .map(|mut edit| {
                            edit.range = range_to_client(bom, edit.range);
                            edit
                        })
                        .collect();
                    CodeActionOrCommand::CodeAction(CodeAction {
                        title: f.title,
                        kind: Some(CodeActionKind::QUICKFIX),
                        edit: Some(WorkspaceEdit {
                            changes: Some(HashMap::from([(uri.clone(), edits)])),
                            ..Default::default()
                        }),
                        ..Default::default()
                    })
                })
                .collect();
            json(serde_json::to_value(actions))
        }
        InlayHintRequest::METHOD => {
            let p: InlayHintParams = serde_json::from_value(params).map_err(bad_params)?;
            let key = doc_key(&p.text_document.uri);
            let range = state.server_range(&key, p.range);
            let bom = state.doc_bom(&key);
            let hints: Vec<InlayHint> = match state.select(&key) {
                false => Vec::new(),
                true => analysis::type_hints(&state.ws)
                    .into_iter()
                    .filter(|(r, _)| range_contains(&range, r.start))
                    .map(|(r, label)| InlayHint {
                        position: position_to_client(bom, r.start),
                        label: InlayHintLabel::String(label),
                        kind: Some(InlayHintKind::TYPE),
                        text_edits: None,
                        tooltip: None,
                        padding_left: Some(true),
                        padding_right: None,
                        data: None,
                    })
                    .collect(),
            };
            json(serde_json::to_value(hints))
        }
        Formatting::METHOD => {
            let p: DocumentFormattingParams = serde_json::from_value(params).map_err(bad_params)?;
            let key = doc_key(&p.text_document.uri);
            match state.select(&key) {
                false => Ok(serde_json::Value::Null),
                true => match analysis::format(&state.ws) {
                    Ok(edits) => {
                        let bom = state.doc_bom(&key);
                        let edits: Vec<_> = edits
                            .into_iter()
                            .map(|mut edit| {
                                edit.range = range_to_client(bom, edit.range);
                                edit
                            })
                            .collect();
                        json(serde_json::to_value(edits))
                    }
                    Err(e) => Err((ErrorCode::InternalError, e.to_string())),
                },
            }
        }
        _ => Err((ErrorCode::MethodNotFound, format!("unsupported: {method}"))),
    }
}

/// Shift a document symbol tree from compiler coordinates to the client's
/// when the client's document starts with a BOM.
fn shift_document_symbol(symbol: &mut lsp_types::DocumentSymbol, bom: bool) {
    symbol.range = range_to_client(bom, symbol.range);
    symbol.selection_range = range_to_client(bom, symbol.selection_range);
    if let Some(children) = &mut symbol.children {
        for child in children {
            shift_document_symbol(child, bom);
        }
    }
}

/// Is `pos` inside `range`? LSP ranges are half-open, and a hint sits exactly at
/// a definition's name end, so the end counts as inside for a requested range
/// that stops there (the editor asks with the visible viewport).
fn range_contains(range: &lsp_types::Range, pos: lsp_types::Position) -> bool {
    let before_end = (pos.line, pos.character) <= (range.end.line, range.end.character);
    let after_start = (pos.line, pos.character) >= (range.start.line, range.start.character);
    before_end && after_start
}

fn notification(sender: &Sender<Message>, state: &mut State, n: Notification) -> Res<()> {
    match n.method.as_str() {
        DidOpenTextDocument::METHOD => {
            let p: lsp_types::DidOpenTextDocumentParams = serde_json::from_value(n.params)?;
            let Some(path) = uri::to_path(&p.text_document.uri) else {
                return Ok(());
            };
            let path = path.canonicalize().unwrap_or(path);
            let (stripped, bom) = split_bom(&p.text_document.text);
            let text = stripped.to_string();
            let key = doc_key(&p.text_document.uri);
            state.docs.insert(
                key.clone(),
                Doc {
                    path: path.clone(),
                    text: text.clone(),
                    bom,
                    version: Some(p.text_document.version),
                },
            );
            // Opening a document adds it to the graph that is already loaded.
            // Rebuilding the graph for it threw away every other document's
            // parse and check, so opening the Nth tab cost the checks of all N
            // (see `Workspace::add_buffer`).
            if !state.ws.add_buffer(&path, text) {
                state.rebuild();
            }
            publish_doc(sender, state, &key)?;
            Ok(())
        }
        DidChangeTextDocument::METHOD => {
            let p: lsp_types::DidChangeTextDocumentParams = serde_json::from_value(n.params)?;
            let key = doc_key(&p.text_document.uri);
            let Some(doc) = state.docs.get(&key) else {
                return Ok(());
            };
            // The client sends each change against the text *it* has already
            // applied, so they are applied in order to the text we have. A
            // change with no range is a whole-document replacement, which is
            // what a client that ignores the incremental capability sends.
            //
            // The burst is built beside the document, not in it: if a change
            // cannot be placed, applying the rest to a document that no longer
            // matches would corrupt it further, and advancing the version would
            // claim a text the server does not have. Nothing is committed and the
            // client is told to reopen — the alternative is a silent desync that
            // only a restart clears.
            let mut text = doc.text.clone();
            let mut bom = doc.bom;
            for change in p.content_changes {
                match change.range {
                    None => {
                        let (next, next_bom) = split_bom(&change.text);
                        text = next.to_string();
                        bom = next_bom;
                    }
                    Some(range) => match apply_client_change(&text, bom, range, &change.text) {
                        Some((next, next_bom)) => {
                            text = next;
                            bom = next_bom;
                        }
                        None => {
                            let _ = sender.send(Message::Notification(Notification::new(
                                LogMessage::METHOD.to_string(),
                                serde_json::to_value(LogMessageParams {
                                    typ: MessageType::WARNING,
                                    message: "cagara: a textDocument/didChange range did not fit \
                                              the document, so the whole change was dropped — \
                                              reopen the file to resynchronise"
                                        .into(),
                                })?,
                            )));
                            return Ok(());
                        }
                    },
                }
            }
            let path = doc.path.clone();
            let doc = state
                .docs
                .get_mut(&key)
                .expect("the document was just read");
            doc.text = text.clone();
            doc.bom = bom;
            doc.version = Some(p.text_document.version);
            // A keystroke usually does not change imports: patch that module
            // in place so salsa's memoized checks survive, and rebuild the
            // whole graph from disk only when they do.
            let patched = state
                .ws
                .module_for_path(&path)
                .is_some_and(|m| state.ws.set_source(m, text));
            if !patched {
                state.rebuild();
            }
            // The edited document's diagnostics are what the user is looking
            // at; publish them now. The other open documents are refreshed
            // once the typing pauses (see `serve`).
            publish_doc(sender, state, &key)?;
            Ok(())
        }
        DidSaveTextDocument::METHOD => {
            let p: lsp_types::DidSaveTextDocumentParams = serde_json::from_value(n.params)?;
            let key = doc_key(&p.text_document.uri);
            // A client that was asked for `includeText` sends the text it
            // saved, and that text is the one thing it cannot be wrong about:
            // it is what is now on disk. It is normally the text we already
            // have — a save writes the buffer — so this is a resynchronisation
            // rather than an edit, and the comparison is what keeps it cheap:
            // `set_source` re-parses and drops the compile caches even when the
            // text is identical, which would republish a document nothing
            // changed in.
            //
            // It used to assign `doc.text` and stop there, which left the
            // workspace — the thing the analysis actually reads — holding the
            // pre-save text, so the two copies of the document disagreed. With
            // the save notification unreachable (the capability advertised a
            // bare sync kind, which has no room to mention saving) that was
            // unobservable; advertising the save is what makes it a bug worth
            // fixing in the same change.
            let mut republish_for_bom = false;
            if let (Some(doc), Some(text)) = (state.docs.get_mut(&key), p.text) {
                let (stripped, bom) = split_bom(&text);
                let bom_changed = bom != doc.bom;
                if bom_changed {
                    doc.bom = bom;
                }
                if stripped != doc.text {
                    doc.text = stripped.to_string();
                    let text = doc.text.clone();
                    let patched = state
                        .ws
                        .module_for_path(&doc.path)
                        .is_some_and(|m| state.ws.set_source(m, text));
                    if !patched {
                        state.rebuild();
                    }
                } else {
                    // The stripped content is unchanged, so the workspace
                    // considers nothing dirty; only the BOM moved, and the
                    // diagnostics positions still have to follow it.
                    republish_for_bom = bom_changed;
                }
            }
            // A save may have changed an imported file that is not open.
            // Re-read those files in place, which keeps the salsa memos and
            // every open document's compilation; only an import that changed
            // needs the graph rebuilt around it.
            //
            // Nothing is published here. `reload_from_disk` marks the roots
            // whose modules actually changed — usually none, because the
            // document that was just saved is a buffer and the files it
            // imports did not move — and the refresh `serve` schedules behind a
            // burst publishes those. Publishing every open document from here
            // as well meant a save recompiled each of N documents twice more
            // than the one document that changed.
            if !state.ws.reload_from_disk() {
                state.rebuild();
            }
            // A save is also a chance to notice a `cagara.toml` edit on
            // clients that do not send watched-file events for it. The
            // resolver is cheap and ignores the manifest when the editor names
            // a dialect, so this is only a re-read when the manifest decides.
            refresh_manifest_dialect(sender, state)?;
            if republish_for_bom {
                publish_doc(sender, state, &key)?;
            }
            Ok(())
        }
        // The target moved. Every open document's diagnostics depend on it now — a
        // `groups` frame is refused for MySQL and fine for DuckDB — so the whole set
        // is republished rather than only the roots the workspace considers dirty. It
        // is a settings change, not a keystroke: it happens once, and a document whose
        // squiggle did not move is cheap to leave alone only if nothing recomputed it,
        // which is the opposite of what changed here.
        DidChangeConfiguration::METHOD => {
            // `DidChangeConfigurationParams` is `{ settings: Value }`, and the server
            // does not ask for `workspace/configuration` because that is a *request*
            // from server to client, which this loop answers rather than makes. So the
            // settings are read from what the client sent.
            let _: lsp_types::DidChangeConfigurationParams =
                serde_json::from_value(n.params.clone())?;
            let settings = n.params.get("settings").cloned().unwrap_or_default();
            // Clearing the setting is a decision too: the project's manifest
            // becomes the answer again, exactly as it is at startup.
            state.client_settings = Some(settings.clone());
            let (dialect, notes) = resolve_start_dialect(Some(&settings), &state.cwd);
            // A settings change always reports its notes, even when the
            // resolved dialect is unchanged: a misspelled value must say so.
            for note in notes {
                note.send(sender)?;
            }
            if dialect == state.dialect {
                return Ok(());
            }
            state.dialect = dialect;
            republish_all_docs(sender, state)
        }
        DidChangeWatchedFiles::METHOD => {
            let p: lsp_types::DidChangeWatchedFilesParams = serde_json::from_value(n.params)?;
            // Same as a save, and for the same reason: a watcher event is one
            // file changing, and the roots that read it are the ones to publish.
            //
            // A created file is different: if it is not in the graph, `reload_from_disk`
            // cannot add it (it only re-reads modules that are already loaded), so a
            // library created outside the editor left the importer's "cannot import"
            // error on screen until the import line was touched. One rebuild adds the
            // module, and the rebuilder reads overlays first, so an unsaved buffer
            // satisfies the import as well.
            let mut adds_a_module = false;
            let mut touches_loaded = false;
            let mut manifest_changed = false;
            for change in &p.changes {
                let Some(path) = uri::to_path(&change.uri) else {
                    continue;
                };
                let path = path.canonicalize().unwrap_or(path);
                if path.file_name().is_some_and(|n| n == "cagara.toml") {
                    manifest_changed = true;
                }
                if path.extension().is_some_and(|e| e == "cagara")
                    && path.is_file()
                    && state.ws.module_for_path(&path).is_none()
                {
                    adds_a_module = true;
                } else if state.ws.uses_file(&path) {
                    touches_loaded = true;
                }
            }
            if adds_a_module || (touches_loaded && !state.ws.reload_from_disk()) {
                state.rebuild();
            }
            if manifest_changed {
                refresh_manifest_dialect(sender, state)?;
            }
            Ok(())
        }
        DidCloseTextDocument::METHOD => {
            let p: lsp_types::DidCloseTextDocumentParams = serde_json::from_value(n.params)?;
            state.docs.remove(p.text_document.uri.as_str());
            // The document is no longer an overlay: its file, if it is on
            // disk, is now what the graph should use. Only that module is
            // re-read; the rest of the graph, and every other document's
            // compilation, stays memoized.
            let closed =
                uri::to_path(&p.text_document.uri).map(|path| path.canonicalize().unwrap_or(path));
            if let Some(path) = &closed {
                if let Some(m) = state.ws.module_for_path(path) {
                    // Nothing will ask about this root again: drop both of its
                    // compilations rather than keep them for a document that
                    // is closed.
                    state.ws.forget_root(m);
                }
                if !state.ws.drop_buffer(path) {
                    state.rebuild();
                }
            }
            // The client keeps markers for a document it still has; clearing
            // them is the other half of closing it.
            let params = PublishDiagnosticsParams {
                uri: p.text_document.uri,
                diagnostics: vec![],
                version: None,
            };
            sender.send(Message::Notification(Notification::new(
                PublishDiagnostics::METHOD.into(),
                params,
            )))?;
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Publish diagnostics for one open document, making it the workspace root.
fn publish_doc(sender: &Sender<Message>, state: &mut State, key: &str) -> Res<()> {
    if !state.select(key) {
        return Ok(());
    }
    let uri: Uri = key
        .parse()
        .map_err(|e| format!("invalid document URI: {e}"))?;
    let version = state.docs.get(key).and_then(|d| d.version);
    let bom = state.doc_bom(key);
    publish(sender, uri, &state.ws, version, state.dialect, bom)?;
    // These diagnostics were computed from the workspace as it is now, so this
    // root has nothing outstanding.
    let root = state.ws.root;
    state.ws.published(root);
    Ok(())
}

/// Publish the diagnostics that actually changed, and nothing else.
///
/// The workspace records which roots it has invalidated (`needs_publish`), and
/// that set is what an edit, a save, or a watched-file event leaves behind:
/// the documents that read the module that moved. Everything else was
/// published against a compilation that is still exactly right, so
/// recomputing it would be work with no result — and on this project, where a
/// document's imports can be megabytes, that work was the whole of a save.
fn publish_dirty(sender: &Sender<Message>, state: &mut State) -> Res<()> {
    let mut roots: Vec<(String, PathBuf)> = state
        .ws
        .take_needs_publish()
        .into_iter()
        .filter_map(|root| {
            let path = state.ws.modules.get(root)?.path.clone();
            let key = state
                .docs
                .iter()
                .find(|(_, doc)| doc.path == path)
                .map(|(key, _)| key.clone())?;
            Some((key, path))
        })
        .collect();
    // Document order, so a client sees the edits and the publishes in the same
    // order however the set was built.
    //
    // Deduplicated by document: a module that needs republishing and a root that
    // reaches it can both map to the same open document, and publishing it twice
    // costs a whole recompile of that document for no new information.
    roots.sort_by(|a, b| a.0.cmp(&b.0));
    roots.dedup_by(|a, b| a.0 == b.0);
    for (key, path) in roots {
        if !state.ws.set_root_path(&path) {
            continue;
        }
        let uri: Uri = key
            .parse()
            .map_err(|e| format!("invalid document URI: {e}"))?;
        let version = state.docs.get(&key).and_then(|d| d.version);
        let bom = state.doc_bom(&key);
        publish(sender, uri, &state.ws, version, state.dialect, bom)?;
    }
    Ok(())
}

/// The dialect named in a client's `initialize` params, or ANSI.
///
/// Two spellings are accepted, because the two clients this project has differ: VS Code
/// passes the whole `cagara` namespace (`{ "cagara": { "dialect": "mysql" } }`, which is
/// what `contributes.configuration` produces), and anything else may send the flat form
/// (`{ "dialect": "mysql" }`). Reading both means a client does not have to know which
/// one the server prefers.
///
/// An unrecognized name is *not* an error here: it is reported once to the client and
/// the fallback is used, because a save-time crash over a config value is worse than a
/// diagnostic computed against ANSI.
fn dialect_from_settings(value: &serde_json::Value) -> Option<(Dialect, Option<String>)> {
    let name = value
        .get("cagara")
        .and_then(|c| c.get("dialect"))
        .or_else(|| value.get("dialect"))
        .and_then(|d| d.as_str())?;
    // An empty setting is how a client says "not chosen": VS Code sends its
    // default, which is now the empty string, and the manifest has to win.
    if name.trim().is_empty() {
        return None;
    }
    match cagara_sql::dialect(name) {
        Some(d) => Some((d, None)),
        None => Some((Dialect::Ansi, Some(name.to_string()))),
    }
}

/// Something the server has to tell the user about how the target was chosen.
///
/// A note is not an error: an unknown dialect falls back to ANSI and an
/// unreadable manifest falls back to the compiler's default, because taking the
/// session down would leave the editor with no diagnostics at all.
#[derive(Debug)]
enum Note {
    Info(String),
    Warning(String),
}

impl Note {
    fn send(&self, sender: &Sender<Message>) -> Res<()> {
        let (method, params) = match self {
            Note::Info(message) => (
                LogMessage::METHOD,
                serde_json::to_value(LogMessageParams {
                    typ: MessageType::INFO,
                    message: message.clone(),
                })?,
            ),
            Note::Warning(message) => (
                ShowMessage::METHOD,
                serde_json::to_value(ShowMessageParams {
                    typ: MessageType::WARNING,
                    message: message.clone(),
                })?,
            ),
        };
        sender.send(Message::Notification(Notification::new(
            method.to_string(),
            params,
        )))?;
        Ok(())
    }
}

/// Republish every open document, used when the target dialect changed and
/// every diagnostic depends on it.
fn republish_all_docs(sender: &Sender<Message>, state: &mut State) -> Res<()> {
    let keys: Vec<String> = state.docs.keys().cloned().collect();
    for key in keys {
        publish_doc(sender, state, &key)?;
    }
    Ok(())
}

/// Re-read the project manifest when the client did not name a dialect.
///
/// A `cagara.toml` edit arrives as a watched-file event (or a save), not as a
/// configuration notification: the editor setting did not move. Re-resolving
/// here is what turns that event into a target change instead of leaving the
/// session on the dialect cached at startup. When the resolved dialect does
/// not change, nothing is republished.
fn refresh_manifest_dialect(sender: &Sender<Message>, state: &mut State) -> Res<()> {
    let (dialect, notes) = resolve_start_dialect(state.client_settings.as_ref(), &state.cwd);
    // A manifest can break without changing the fallback target: ANSI is both
    // the default and the broken-manifest fallback. Report the note before
    // deciding whether a republish is needed, as the settings path does.
    for note in notes {
        note.send(sender)?;
    }
    if dialect == state.dialect {
        return Ok(());
    }
    state.dialect = dialect;
    republish_all_docs(sender, state)
}

/// The target the session starts on, and what to tell the user about it.
///
/// The editor's `cagara.dialect` when it names one, otherwise the nearest
/// `cagara.toml` at or above `cwd`, otherwise ANSI. An unknown name and a
/// broken manifest are both warnings with the same fallback rather than a
/// failed start: a project whose manifest has a typo still gets diagnostics,
/// and the message says which file and which value to fix.
fn resolve_start_dialect(settings: Option<&serde_json::Value>, cwd: &Path) -> (Dialect, Vec<Note>) {
    if let Some(settings) = settings {
        if let Some((dialect, unknown)) = dialect_from_settings(settings) {
            return match unknown {
                // Reported, not fatal: a misspelled dialect must not take the
                // session down, and the fallback keeps the diagnostics coming.
                Some(name) => (
                    Dialect::Ansi,
                    vec![Note::Warning(format!(
                        "cagara: unknown dialect `{name}`; using `ansi`. Known: {}. \
                         An alias each of those accepts (such as `postgresql` or \
                         `mssql`) is also a target",
                        cagara_sql::DIALECT_NAMES.join(", ")
                    ))],
                ),
                None => (dialect, Vec::new()),
            };
        }
    }
    match cagara_config::load_from(cwd, false) {
        Ok(loaded) => match loaded.dialect {
            Some(dialect) => {
                let from = loaded.path.as_ref().map_or_else(
                    || cwd.display().to_string(),
                    |path| path.display().to_string(),
                );
                (
                    dialect,
                    vec![Note::Info(format!(
                        "cagara: dialect `{}` from `{from}`",
                        cagara_sql::dialect::name(dialect)
                    ))],
                )
            }
            None => (Dialect::Ansi, Vec::new()),
        },
        Err(error) => (
            Dialect::Ansi,
            vec![Note::Warning(format!(
                "cagara: {error}; using `ansi` for this session"
            ))],
        ),
    }
}

fn publish(
    sender: &Sender<Message>,
    uri: Uri,
    ws: &Workspace,
    version: Option<i32>,
    dialect: Dialect,
    bom: bool,
) -> Res<()> {
    let diagnostics: Vec<Diagnostic> = analysis::diagnostics_with(ws, dialect)
        .into_iter()
        .map(|report| Diagnostic {
            range: range_to_client(bom, report.range),
            severity: Some(match report.severity {
                cagara_hir::workspace::Severity::Error => DiagnosticSeverity::ERROR,
                cagara_hir::workspace::Severity::Warning => DiagnosticSeverity::WARNING,
            }),
            // The code is the diagnostic's *kind*, not a reading of its
            // message: rewording a message must not change what a client
            // filters or links on.
            code: Some(lsp_types::NumberOrString::String(
                analysis::diagnostic_code(report.kind).into(),
            )),
            source: Some("cagara".into()),
            message: report.message,
            ..Default::default()
        })
        .collect();
    let params = PublishDiagnosticsParams {
        uri,
        diagnostics,
        version,
    };
    sender.send(Message::Notification(Notification::new(
        PublishDiagnostics::METHOD.into(),
        params,
    )))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    /// How long a test waits for the server to answer *at all*.
    ///
    /// This is a hang detector, not a performance assertion: the server runs on
    /// its own thread and the tests drive it over an in-memory connection, so the
    /// only question is "did it answer". Six hundred milliseconds was enough when
    /// this suite ran alone and not enough with other test binaries competing for
    /// the machine, which made the result depend on how the suite was invoked.
    const SERVER_BUDGET: Duration = Duration::from_millis(5_000);

    /// How long a test waits before concluding the server will publish *nothing*.
    ///
    /// A test that asserts silence has to spend this to make its point, so it is a
    /// floor on that test's cost rather than a hang detector — and the server
    /// publishes on the first analysis pass, so it does not need to be long.
    const SERVER_SILENCE: Duration = Duration::from_millis(600);
    use super::{
        analyse, apply_change, coalesce_changes, serve, Cancellations, LogMessage,
        LogMessageParams, MessageType, PublishDiagnostics, Work,
    };
    use lsp_server::{Connection, ErrorCode, Message, Notification, Request, RequestId, Response};
    // `LogMessage::METHOD` is a method of this trait, and `lsp_server` has a
    // `Notification` of its own, hence the anonymous import.
    use lsp_types::notification::Notification as _;
    use lsp_types::{DidChangeTextDocumentParams, PublishDiagnosticsParams};
    use serde_json::{json, Value};
    use std::time::Duration;

    fn request(id: i32, method: &str, params: serde_json::Value) -> Message {
        Message::Request(Request {
            id: RequestId::from(id),
            method: method.into(),
            params,
        })
    }

    fn notify(method: &str, params: serde_json::Value) -> Message {
        Message::Notification(Notification {
            method: method.into(),
            params,
        })
    }

    /// The notification on its own, for the tests that drive the batch
    /// collector directly instead of a connection.
    fn notification(method: &str, params: Value) -> Notification {
        Notification {
            method: method.into(),
            params,
        }
    }

    /// The response to request `id`, skipping notifications.
    fn response(client: &Connection, id: i32) -> Response {
        loop {
            match client.receiver.recv_timeout(Duration::from_secs(30)) {
                Ok(Message::Response(r)) if r.id == RequestId::from(id) => return r,
                Ok(_) => {}
                Err(e) => panic!("no response to {id}: {e}"),
            }
        }
    }

    /// A window has to be able to say which compiler answers it: a binary that
    /// was staged or copied cannot be told from a current one by its path, and
    /// a copy carries the copy's timestamp. So the first thing the server says
    /// after initialization is the build it was made from.
    #[test]
    fn the_server_names_its_build() {
        let build =
            "0.3.1 (abc1234, release, x86_64-unknown-linux-gnu, built 2026-10-26 03:00 UTC)";
        let (server, client) = Connection::memory();
        let t = std::thread::spawn(move || serve(&server, build).map_err(|e| e.to_string()));
        client
            .sender
            .send(request(1, "initialize", json!({ "capabilities": {} })))
            .unwrap();
        response(&client, 1);
        client
            .sender
            .send(notify("initialized", json!({})))
            .unwrap();

        let message = client
            .receiver
            .recv_timeout(Duration::from_secs(30))
            .expect("a message after initialized");
        let Message::Notification(n) = message else {
            panic!("expected the build announcement, got {message:?}")
        };
        assert_eq!(n.method, LogMessage::METHOD);
        let params: LogMessageParams = serde_json::from_value(n.params).expect("log message");
        assert_eq!(params.typ, MessageType::INFO);
        assert!(params.message.contains(build), "{}", params.message);

        client
            .sender
            .send(request(4, "shutdown", serde_json::Value::Null))
            .unwrap();
        response(&client, 4);
        client
            .sender
            .send(notify("exit", serde_json::Value::Null))
            .unwrap();
        t.join().unwrap().unwrap();
    }

    /// A running server, driven the way an editor drives it.
    ///
    /// The tests around this one each drive one capability or one bug. The
    /// question here is different: can a *client* reach each capability at all —
    /// advertised, dispatched, parameter-typed, and answered in the shape the
    /// protocol says? `analysis::*` has 56 tests that answer "does the analysis
    /// work"; this answers "does the editor get it", which is the only thing a
    /// user sees.
    struct Editor {
        client: Connection,
        thread: Option<std::thread::JoinHandle<Result<(), String>>>,
        next: i32,
        /// What `initialize` answered, so a test can assert the shape a client
        /// reads rather than the shape the server built. The two are not the
        /// same thing: a capability can be `Some` in Rust and still serialise
        /// to something a client interprets differently — a bare
        /// `TextDocumentSyncKind` is the number `2`, which says nothing about
        /// saving, and that is how the `didSave` handler became unreachable.
        caps: Value,
    }

    impl Editor {
        fn start() -> Self {
            Self::start_with(json!({ "capabilities": {} }))
        }

        /// A server started with these `initialize` params.
        ///
        /// The dialect comes in through `initializationOptions`, so a test that wants
        /// one has to send the real request rather than `start`'s minimum.
        fn start_with(params: Value) -> Self {
            let (server, client) = Connection::memory();
            let thread = std::thread::spawn(move || {
                serve(&server, "0.0.0 (test)").map_err(|e| e.to_string())
            });
            let mut ed = Self {
                client,
                thread: Some(thread),
                next: 1,
                caps: Value::Null,
            };
            ed.caps = ed.ask("initialize", params);
            ed.client
                .sender
                .send(notify("initialized", json!({})))
                .unwrap();
            ed
        }

        /// Ask and wait for the answer. A `MethodNotFound` comes back as an
        /// error object rather than a panic, so the caller can assert on it.
        fn ask(&mut self, method: &str, params: Value) -> Value {
            let id = self.next;
            self.next += 1;
            self.client
                .sender
                .send(request(id, method, params))
                .expect("send");
            let r = response(&self.client, id);
            match r.response_result {
                Ok(v) => v,
                Err(e) => json!({ "error": { "code": e.code, "message": e.message } }),
            }
        }

        /// Every notification the server sends within `quiet` of the last one.
        ///
        /// `ask` drops notifications while it waits for its response, which is right
        /// for a capability test and useless for the one thing the server sends without
        /// being asked: diagnostics. This collects them.
        /// Every message the server sends: waiting up to `budget` for the first
        /// one, then draining for a moment after the last.
        ///
        /// The two waits are different questions and one number cannot answer
        /// both. `budget` is "before I conclude it is not going to answer" — a
        /// hang detector, so generous. The drain is "after the last message,
        /// before I conclude there are no more" — the server writes a burst in one
        /// go, so a short one is plenty.
        fn notifications(&mut self, budget: Duration) -> Vec<Message> {
            let Ok(first) = self.client.receiver.recv_timeout(budget) else {
                return Vec::new();
            };
            let mut out = vec![first];
            const DRAIN: Duration = Duration::from_millis(600);
            while let Ok(m) = self.client.receiver.recv_timeout(DRAIN) {
                out.push(m);
            }
            out
        }

        /// The diagnostics published for `uri`, as the editor receives them.
        fn published(&mut self, uri: &str, quiet: Duration) -> Vec<Value> {
            let want = uri.to_string();
            let mut found = Vec::new();
            for m in self.notifications(quiet) {
                if let Message::Notification(n) = m {
                    if n.method != "textDocument/publishDiagnostics" {
                        continue;
                    }
                    if n.params["uri"] == json!(want) {
                        found = n.params["diagnostics"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                    }
                }
            }
            found
        }

        fn open(&mut self, uri: &str, text: &str) {
            self.client
                .sender
                .send(notify(
                    "textDocument/didOpen",
                    json!({ "textDocument": {
                        "uri": uri, "languageId": "cagara", "version": 1, "text": text
                    } }),
                ))
                .expect("didOpen");
        }

        fn at(uri: &str, line: u32, character: u32) -> Value {
            json!({ "textDocument": { "uri": uri },
                    "position": { "line": line, "character": character } })
        }

        fn close(mut self) {
            self.ask("shutdown", Value::Null);
            self.client
                .sender
                .send(notify("exit", Value::Null))
                .unwrap();
            if let Some(t) = self.thread.take() {
                t.join()
                    .expect("the server thread ended")
                    .expect("clean exit");
            }
        }
    }

    const DOC: &str = "users : query { id = int, name = string } = table \"p\" \"users\"\n\
                       adult = .id >= 18\n\
                       q = users & where adult & select { id = .id, who = .name }\n";
    const URI: &str = "file:///nonexistent/cagara-caps/main.cagara";

    /// Saving is advertised in a form a client can act on.
    ///
    /// `textDocumentSync` used to be the bare `TextDocumentSyncKind::INCREMENTAL`,
    /// which serialises as the number `2`. A number has no room to say anything
    /// about saving, and the protocol reads the absence of
    /// `textDocumentSyncOptions.save` as "this server does not want save
    /// notifications" — so no conforming client ever sent one. Measured against
    /// the shipped client: VS Code registers its `DidSaveTextDocumentFeature`
    /// only when that field is set, which made the `didSave` handler dead code
    /// and left the save path exercised by nothing but a test that sent the
    /// notification regardless of what had been advertised.
    ///
    /// The assertion is on the serialised answer, not on `ServerCapabilities`,
    /// because the two differing is exactly what went wrong: `Some(...)` in Rust
    /// is not the same as a shape the client understands.
    #[test]
    fn the_save_notification_is_advertised() {
        let ed = Editor::start();
        let sync = &ed.caps["capabilities"]["textDocumentSync"];
        assert_eq!(
            sync["change"],
            json!(2),
            "incremental sync is still what is advertised: {sync}"
        );
        assert_eq!(
            sync["openClose"],
            json!(true),
            "open and close are what the document map is built from: {sync}"
        );
        assert_eq!(
            sync["save"]["includeText"],
            json!(true),
            "a save must ask for the text, or the client may send only a URI: {sync}"
        );
        ed.close();
    }

    /// Every capability the server advertises answers through the protocol.
    ///
    /// A capability is advertised in `initialize` and dispatched in `request`;
    /// nothing checked that the two lists agree, so a method could be advertised
    /// and answer `MethodNotFound` (the editor greys out a feature that is
    /// "supported") or be dispatched and never advertised (the editor never asks).
    /// The list below is the advertised set, and each entry is asked for real.
    #[test]
    fn every_advertised_capability_answers() {
        let mut ed = Editor::start();
        ed.open(URI, DOC);

        let hover = ed.ask("textDocument/hover", Editor::at(URI, 1, 8));
        assert!(
            hover["contents"]["value"]
                .as_str()
                .is_some_and(|v| !v.is_empty()),
            "hover: {hover}"
        );

        // `adult` on line 1 is defined there and used on line 2.
        let def = ed.ask("textDocument/definition", Editor::at(URI, 2, 19));
        assert_eq!(
            def[0]["range"]["start"]["line"], 1,
            "definition of `adult`: {def}"
        );

        let refs = ed.ask(
            "textDocument/references",
            json!({ "textDocument": { "uri": URI },
                    "position": { "line": 1, "character": 2 },
                    "context": { "includeDeclaration": true } }),
        );
        assert!(
            refs.as_array().is_some_and(|a| a.len() >= 2),
            "a definition and its use: {refs}"
        );

        // `prepareRename` puts the editor into rename mode; the answer is the range
        // of the name, so the editor selects exactly what will change.
        let prep = ed.ask("textDocument/prepareRename", Editor::at(URI, 1, 2));
        assert_eq!(prep["start"]["line"], 1, "prepareRename on `adult`: {prep}");

        let ren = ed.ask(
            "textDocument/rename",
            json!({ "textDocument": { "uri": URI },
                    "position": { "line": 1, "character": 2 },
                    "newName": "grown_up" }),
        );
        let edits = ren["changes"][URI]
            .as_array()
            .unwrap_or_else(|| panic!("rename produced no edits: {ren}"));
        assert!(
            edits.iter().all(|e| e["newText"] == "grown_up"),
            "every edit writes the new name: {ren}"
        );
        assert!(
            edits.len() >= 2,
            "the definition and its use are both renamed: {ren}"
        );

        // `signatureHelp` says which argument the cursor is in. `DOC` has
        // `q = users & where adult & select { id = .id, who = .name }`.
        let sig = ed.ask("textDocument/signatureHelp", Editor::at(URI, 2, 12));
        assert!(
            sig["signatures"][0]["label"]
                .as_str()
                .is_some_and(|l| !l.is_empty()),
            "signatureHelp: {sig}"
        );

        // `workspace/symbol` searches every open file, which is the difference from
        // `documentSymbol`. `DOC` defines `adult`, `q` and `users`.
        let ws_syms = ed.ask("workspace/symbol", json!({ "query": "" }));
        let names: Vec<&str> = ws_syms
            .as_array()
            .unwrap_or_else(|| panic!("workspace/symbol: {ws_syms}"))
            .iter()
            .filter_map(|s| s["name"].as_str())
            .collect();
        assert!(names.contains(&"adult"), "workspace/symbol: {ws_syms}");
        assert!(
            !names.contains(&"sum"),
            "the prelude's names are not the user's to jump to: {ws_syms}"
        );

        // `foldingRange` and `semanticTokens` are asked through the protocol too: an
        // advertised capability that only its analysis test reaches is advertised and
        // untested, which is what this test exists to prevent.
        let folds = ed.ask(
            "textDocument/foldingRange",
            json!({ "textDocument": { "uri": URI } }),
        );
        assert!(folds.as_array().is_some(), "foldingRange: {folds}");

        let toks = ed.ask(
            "textDocument/semanticTokens/full",
            json!({ "textDocument": { "uri": URI } }),
        );
        let data = toks["data"]
            .as_array()
            .unwrap_or_else(|| panic!("semanticTokens: {toks}"));
        assert!(!data.is_empty(), "semanticTokens: {toks}");
        // On the wire it is one flat array of five-number groups, not an array of
        // arrays — that is `SemanticToken`'s own serialization, and getting it wrong
        // here would mean testing a shape the editor never sees.
        assert_eq!(data.len() % 5, 0, "five numbers per token: {toks}");

        let hl = ed.ask("textDocument/documentHighlight", Editor::at(URI, 1, 2));
        assert!(
            hl.as_array().is_some_and(|a| !a.is_empty()),
            "highlights: {hl}"
        );

        let syms = ed.ask(
            "textDocument/documentSymbol",
            json!({ "textDocument": { "uri": URI } }),
        );
        let names: Vec<&str> = syms
            .as_array()
            .expect("symbols")
            .iter()
            .filter_map(|s| s["name"].as_str())
            .collect();
        assert!(names.contains(&"q"), "{names:?}");

        let items = ed.ask("textDocument/completion", Editor::at(URI, 2, 11));
        assert!(
            items.as_array().is_some_and(|a| !a.is_empty()),
            "completion: {items}"
        );

        let hints = ed.ask(
            "textDocument/inlayHint",
            json!({ "textDocument": { "uri": URI },
                    "range": { "start": { "line": 0, "character": 0 },
                               "end": { "line": 3, "character": 0 } } }),
        );
        assert!(
            hints.as_array().is_some_and(|a| !a.is_empty()),
            "inlay hints: {hints}"
        );

        let actions = ed.ask(
            "textDocument/codeAction",
            json!({ "textDocument": { "uri": URI },
                    "range": { "start": { "line": 2, "character": 0 },
                               "end": { "line": 2, "character": 60 } },
                    "context": { "diagnostics": [] } }),
        );
        // This document has no fixable diagnostic, so the right answer is an
        // empty list — not an error, and not null.
        assert_eq!(actions, json!([]), "code actions: {actions}");

        // Formatting is asked last: it is the only capability that changes the
        // document, and every request above is about the text it was opened with.
        let edits = ed.ask(
            "textDocument/formatting",
            json!({ "textDocument": { "uri": URI }, "options": { "tabSize": 2, "insertSpaces": true } }),
        );
        assert!(edits.as_array().is_some(), "formatting: {edits}");

        ed.close();
    }

    /// A file the lowering refuses is published as a diagnostic, at the stage.
    ///
    /// The checker accepts this program; `cagara-sql` does not. Before this the editor
    /// published nothing for it, so a file `cagara --only` rejects looked clean — and
    /// the author found out at build time, in a different window.
    #[test]
    fn a_lowering_refusal_is_published() {
        let mut ed = Editor::start();
        ed.open(
            URI,
            "t : query { id = int, name = string } = table \"m\" \"t\"\n\
             q = t & order [asc (.id + 1)] & select {.id} & distinct\n",
        );
        let ds = ed.published(URI, SERVER_BUDGET);
        assert_eq!(ds.len(), 1, "one diagnostic: {ds:?}");
        assert_eq!(ds[0]["severity"], json!(1), "an error: {ds:?}");
        assert!(
            ds[0]["message"]
                .as_str()
                .is_some_and(|m| m.contains("cannot follow an `order`")),
            "{ds:?}"
        );
        // Line 1, not line 0: the range is the stage.
        assert_eq!(ds[0]["range"]["start"]["line"], json!(1), "{ds:?}");
        assert_eq!(ds[0]["source"], json!("cagara"), "{ds:?}");
        ed.close();
    }

    /// A document opened with a parse error or a missing import publishes that
    /// diagnostic on the *first* publish.
    ///
    /// `Workspace::add_buffer` loads a new module through `add`, which records the
    /// parse and import diagnostics but does not fold them into `ws.diags` — only
    /// the constructors and `set_source` do. The editor therefore showed a clean
    /// file until the first keystroke, while `cagara check` rejected it: the
    /// green-editor, red-CI failure that a language server exists to prevent.
    #[test]
    fn a_broken_document_is_reported_when_it_opens() {
        let mut ed = Editor::start();
        ed.open(URI, "main = (\n");
        let ds = ed.published(URI, SERVER_BUDGET);
        assert!(
            ds.iter().any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("syntax error"))),
            "the first publish carries the syntax error: {ds:?}"
        );
        ed.close();

        let mut ed = Editor::start();
        ed.open(URI, "import \"no-such-file.cagara\"\nq = 1\n");
        let ds = ed.published(URI, SERVER_BUDGET);
        assert!(
            ds.iter().any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("cannot import"))),
            "the first publish carries the import failure: {ds:?}"
        );
        ed.close();
    }

    /// Renaming a definition from the library's own tab edits the open file that
    /// imports it.
    ///
    /// The handler used to search only what the cursor's file reaches. A library does
    /// not import its users, so the answer carried the declaration and no use — a
    /// rename that looked complete and broke the project. The server now treats every
    /// open document as a root for the project-wide questions.
    #[test]
    fn rename_from_the_defining_tab_edits_its_importers() {
        let dir = std::env::temp_dir().join("cagara-lsp-rename-tabs");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let lib = dir.join("lib.cagara");
        let main = dir.join("main.cagara");
        std::fs::write(&lib, "helper = 1\n").unwrap();
        let main_src = "import \"lib.cagara\" as lib\nq = lib.helper\n";
        std::fs::write(&main, main_src).unwrap();
        let uri = |p: &std::path::Path| format!("file://{}", p.display());

        let mut ed = Editor::start();
        ed.open(&uri(&main), main_src);
        let _ = ed.published(&uri(&main), SERVER_BUDGET);
        // Opening the library makes it a root of its own, which is the tab the user
        // would start the rename from.
        ed.open(&uri(&lib), "helper = 1\n");
        let _ = ed.published(&uri(&lib), SERVER_BUDGET);
        let edit = ed.ask(
            "textDocument/rename",
            json!({
                "textDocument": { "uri": uri(&lib) },
                "position": { "line": 0, "character": 0 },
                "newName": "aid"
            }),
        );
        let changes = edit["changes"]
            .as_object()
            .unwrap_or_else(|| panic!("a workspace edit: {edit}"));
        assert!(
            changes.keys().any(|u| u.ends_with("lib.cagara")),
            "the declaration: {edit}"
        );
        assert!(
            changes.keys().any(|u| u.ends_with("main.cagara")),
            "the use in the open importer: {edit}"
        );
        for edits in changes.values() {
            for edit in edits.as_array().into_iter().flatten() {
                assert_eq!(edit["newText"], json!("aid"), "{edit}");
            }
        }
        ed.close();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `workspace/symbol` covers every open document, not only the selected tab's
    /// import graph.
    ///
    /// The handler comment promised every open buffer; the analysis filtered on
    /// `modules_reachable_from(ws.root)`, which is the last-selected tab and what it
    /// imports. With two unrelated files open, the first one's names could not be
    /// found at all — no error, just a short list.
    #[test]
    fn workspace_symbols_cover_every_open_document() {
        let dir = std::env::temp_dir().join("cagara-lsp-symbol-tabs");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.cagara");
        let b = dir.join("b.cagara");
        std::fs::write(&a, "alpha = 1\n").unwrap();
        std::fs::write(&b, "beta = 2\n").unwrap();
        let uri = |p: &std::path::Path| format!("file://{}", p.display());
        let mut ed = Editor::start();
        ed.open(&uri(&a), "alpha = 1\n");
        let _ = ed.published(&uri(&a), SERVER_BUDGET);
        ed.open(&uri(&b), "beta = 2\n");
        let _ = ed.published(&uri(&b), SERVER_BUDGET);
        let syms = ed.ask("workspace/symbol", json!({ "query": "" }));
        let names: Vec<&str> = syms
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["name"].as_str())
            .collect();
        assert!(names.contains(&"alpha"), "the first tab: {syms}");
        assert!(names.contains(&"beta"), "the second tab: {syms}");
        ed.close();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Creating the library an open file imports clears the importer's error.
    ///
    /// Imports are linked when a module is added, and a failed one was permanent:
    /// `reload_from_disk` only re-reads modules already loaded, and `set_source`
    /// changes text rather than links. Opening the library (or creating it and
    /// letting the watcher say so) was not enough, so the "unknown name" stayed on
    /// screen for a file that now exists.
    #[test]
    fn a_later_library_clears_the_import_error() {
        let dir = std::env::temp_dir().join("cagara-lsp-relink");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let main = dir.join("main.cagara");
        let lib = dir.join("lib.cagara");
        let main_src = "import \"lib.cagara\"\nq = helper\n";
        std::fs::write(&main, main_src).unwrap();
        let uri = |p: &std::path::Path| format!("file://{}", p.display());

        let mut ed = Editor::start();
        ed.open(&uri(&main), main_src);
        let ds = ed.published(&uri(&main), SERVER_BUDGET);
        assert!(
            ds.iter().any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("cannot import"))),
            "the missing library is reported first: {ds:?}"
        );

        // Open the library as an unsaved buffer: no file on disk yet.
        ed.open(&uri(&lib), "helper = 1\n");
        let ds = ed.published(&uri(&main), SERVER_BUDGET);
        assert!(
            !ds.iter().any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("cannot import") || m.contains("unknown name"))),
            "the import resolves from the open buffer: {ds:?}"
        );
        ed.close();

        // And the same from a file created outside the editor, which arrives as a
        // watcher event rather than as a document.
        let dir2 = std::env::temp_dir().join("cagara-lsp-relink-watch");
        let _ = std::fs::remove_dir_all(&dir2);
        std::fs::create_dir_all(&dir2).unwrap();
        let main2 = dir2.join("main.cagara");
        let lib2 = dir2.join("lib.cagara");
        std::fs::write(&main2, main_src).unwrap();
        let mut ed = Editor::start();
        ed.open(&uri(&main2), main_src);
        let ds = ed.published(&uri(&main2), SERVER_BUDGET);
        assert!(
            ds.iter().any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("cannot import"))),
            "the missing library is reported first: {ds:?}"
        );
        std::fs::write(&lib2, "helper = 1\n").unwrap();
        ed.client
            .sender
            .send(notify(
                "workspace/didChangeWatchedFiles",
                json!({ "changes": [ {
                    "uri": uri(&lib2), "type": 1
                } ] }),
            ))
            .unwrap();
        let ds = ed.published(&uri(&main2), SERVER_BUDGET);
        assert!(
            !ds.iter().any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("cannot import") || m.contains("unknown name"))),
            "the created file resolves the import: {ds:?}"
        );
        ed.close();
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&dir2).unwrap();
    }

    /// A target-specific refusal is *not* published, because the editor has no target.
    ///
    /// `fullJoin` is refused on MySQL and fine on ANSI. Publishing it would put a
    /// squiggle under a construct that is correct for the target the user chose and
    /// never told the server about.
    #[test]
    fn a_target_specific_refusal_is_not_published() {
        let mut ed = Editor::start();
        ed.open(
            URI,
            "a : query { id = int } = table \"m\" \"a\"\n\
             b : query { id = int } = table \"m\" \"b\"\n\
             q = a & fullJoin b (.<id == .>id)\n",
        );
        let ds = ed.published(URI, SERVER_BUDGET);
        assert!(
            !ds.iter().any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("fullJoin"))),
            "`fullJoin` is fine on the dialect the editor asks about: {ds:?}"
        );
        ed.close();
    }

    /// A capability the server does not advertise is refused, not answered.
    ///
    /// Answering an unimplemented request with an empty result is worse than
    /// refusing it: an editor that asked for a rename would show "no changes"
    /// and the user would believe it.
    #[test]
    fn a_capability_that_is_not_advertised_is_refused() {
        let mut ed = Editor::start();
        ed.open(URI, DOC);
        // `textDocument/rename`, `workspace/symbol` and `textDocument/signatureHelp`
        // used to be in this list. All three are implemented now, so it holds only what
        // is still missing — the test is about the server refusing what it does not
        // advertise, and a method it *does* answer belongs in
        // `every_advertised_capability_answers` instead.
        //
        // `documentColor` stays missing on purpose: the language has no colour type, so
        // there is nothing to colour. Answering "no colours" for every document would be
        // what an editor already assumes when the capability is absent.
        // One left, so no loop: `documentColor` is the only advertised-capability
        // shape the server still does not answer.
        let r = ed.ask("textDocument/documentColor", Editor::at(URI, 1, 8));
        assert_eq!(
            r["error"]["code"],
            ErrorCode::MethodNotFound as i32,
            "documentColor must be refused: {r}"
        );
        ed.close();
    }

    /// A request for a document the server was never told about gets nothing.
    ///
    /// An editor can ask about a file it has not opened yet — a peeked
    /// definition, a workspace symbol — and the server must answer "nothing"
    /// rather than analyse whatever document it last selected.
    #[test]
    fn a_request_for_an_unopened_document_gets_nothing() {
        let mut ed = Editor::start();
        ed.open(URI, DOC);
        let other = "file:///nonexistent/cagara-caps/other.cagara";
        for (method, params) in [
            ("textDocument/hover", Editor::at(other, 0, 0)),
            (
                "textDocument/documentSymbol",
                json!({ "textDocument": { "uri": other } }),
            ),
            ("textDocument/completion", Editor::at(other, 0, 0)),
        ] {
            let r = ed.ask(method, params);
            assert!(
                r.is_null(),
                "{method} for an unopened document must be null, got {r}"
            );
        }
        ed.close();
    }

    /// A definition in an imported buffer is found from the file that imports it.
    ///
    /// Both buffers are open and unsaved, so the import resolves through the
    /// workspace the server keeps rather than through the filesystem. That is the
    /// case an editor is in while a project is being edited, and the one the
    /// `select`/`rebuild` dance exists for.
    #[test]
    fn an_imported_definition_is_found_across_buffers() {
        let mut ed = Editor::start();
        let lib = "file:///nonexistent/cagara-caps/lib.cagara";
        ed.open(lib, "helper = 1\n");
        ed.open(URI, "import \"lib.cagara\" as lib\nq = lib.helper\n");
        // `helper` in `lib.helper` is at units 8..14 on line 1.
        let def = ed.ask("textDocument/definition", Editor::at(URI, 1, 10));
        let locs = def
            .as_array()
            .unwrap_or_else(|| panic!("definition: {def}"));
        assert_eq!(locs.len(), 1, "{def}");
        assert!(
            locs[0]["uri"]
                .as_str()
                .is_some_and(|u| u.ends_with("lib.cagara")),
            "the definition is in the imported file: {def}"
        );
        assert_eq!(locs[0]["range"]["start"]["line"], 0, "{def}");
        ed.close();
    }

    /// A definition used from another file lists that use.
    ///
    /// `textDocument/documentHighlight` is defined per document, so `highlights`
    /// stays root-only on purpose. A *reference* is not: an editor's "find all
    /// references" that listed only the file it was asked from would not error, it
    /// would show a short list — and the user would conclude the definition is
    /// unused. The locations have to carry their own URIs for the same reason: a
    /// link naming the requesting document opens the wrong file at a plausible
    /// position.
    #[test]
    fn references_cross_an_import() {
        let mut ed = Editor::start();
        let lib = "file:///nonexistent/cagara-caps/lib.cagara";
        ed.open(lib, "helper = 1\n");
        ed.open(URI, "import \"lib.cagara\" as lib\nq = lib.helper\n");
        let refs = ed.ask(
            "textDocument/references",
            json!({ "textDocument": { "uri": URI },
                    "position": { "line": 1, "character": 9 },
                    "context": { "includeDeclaration": true } }),
        );
        let locs = refs
            .as_array()
            .unwrap_or_else(|| panic!("references: {refs}"));
        assert_eq!(locs.len(), 2, "the definition and the use: {refs}");
        let files: Vec<&str> = locs
            .iter()
            .filter_map(|l| l["uri"].as_str())
            .map(|u| {
                if u.ends_with("lib.cagara") {
                    "lib"
                } else {
                    "main"
                }
            })
            .collect();
        assert_eq!(files, ["lib", "main"], "one in each file: {refs}");
        ed.close();
    }

    /// A position counts UTF-16 units, all the way through the protocol.
    ///
    /// The protocol measures `character` in UTF-16 code units, not bytes and not
    /// characters. An emoji is one character and two units, so a name after one sits
    /// one unit further right than a character count would put it — and every request
    /// that takes a position has to agree. A request that lands one unit off does not
    /// error: it answers about a *different* name, or about none, which reads as a
    /// bug in the analysis rather than in the mapping.
    ///
    /// The document below puts `q` after an emoji on the same line on purpose. With
    /// characters instead of units it would be found at 20 rather than 21.
    #[test]
    fn a_position_is_measured_in_utf16_units() {
        let mut ed = Editor::start();
        let text = "q = 1\nr = \"🎉\" ++ toString q\n";
        ed.open(URI, text);
        // `r = "🎉" ++ toString q` — in UTF-16 units the name starts at 21.
        let def = ed.ask("textDocument/definition", Editor::at(URI, 1, 21));
        assert_eq!(
            def[0]["range"]["start"]["line"], 0,
            "definition of `q` at the UTF-16 column: {def}"
        );
        // A character count would put it at 20, which is the space before it.
        // A character count would put the name at 20, which is the space before it.
        let off = ed.ask("textDocument/definition", Editor::at(URI, 1, 20));
        assert!(off.is_null(), "unit 20 is the space, not the name: {off}");
        ed.close();
    }

    /// Formatting a half-broken document formats what it can and leaves the rest.
    ///
    /// This is the one place the server and `cagara fmt` deliberately disagree, and
    /// the reason is what happens to the result. The CLI writes to disk, so a file
    /// it cannot fully understand is reported and left alone — rewriting someone's
    /// source from a guessed parse is not recoverable. The server hands edits to a
    /// buffer the user is *mid-keystroke* in, and refusing everything until the file
    /// parses means format-on-save silently does nothing all day. So it formats the
    /// definitions that parse and leaves the broken one as written, which is what
    /// `analysis::format`'s contract says.
    ///
    /// Pinned because it looks like a bug from either side: a reader who knows the
    /// CLI expects a refusal, and a reader who knows the server expects no partial
    /// edits.
    #[test]
    fn formatting_a_half_broken_document_formats_only_what_parses() {
        let mut ed = Editor::start();
        ed.open(URI, "q=1\nr = (\n");
        let r = ed.ask(
            "textDocument/formatting",
            json!({ "textDocument": { "uri": URI }, "options": { "tabSize": 2, "insertSpaces": true } }),
        );
        let edits = r.as_array().unwrap_or_else(|| panic!("formatting: {r}"));
        assert_eq!(edits.len(), 1, "one edit for the one formattable line: {r}");
        assert_eq!(edits[0]["newText"], "q = 1\n", "{r}");
        // The broken line is outside every edit.
        assert_eq!(edits[0]["range"]["end"]["line"], 1, "{r}");
        ed.close();
    }

    /// A document that is entirely unparseable gets no edits, not an error.
    ///
    /// `cagara_fmt::format` succeeds for such a file and returns the text it
    /// produced with the parse errors beside it, so the server has edits to send
    /// and must not turn a mid-keystroke buffer into an `InternalError` — clients
    /// surface that as "the language server crashed".
    #[test]
    fn formatting_an_unparseable_document_is_not_an_internal_error() {
        let mut ed = Editor::start();
        ed.open(URI, "q = (\n");
        let r = ed.ask(
            "textDocument/formatting",
            json!({ "textDocument": { "uri": URI }, "options": { "tabSize": 2, "insertSpaces": true } }),
        );
        assert!(
            r.is_null() || r.as_array().is_some_and(|a| a.is_empty()),
            "nothing to format yet: {r}"
        );
        ed.close();
    }

    #[test]
    fn malformed_messages_do_not_end_the_session() {
        let (server, client) = Connection::memory();
        let t =
            std::thread::spawn(move || serve(&server, "0.3.1 (test)").map_err(|e| e.to_string()));
        client
            .sender
            .send(request(1, "initialize", json!({ "capabilities": {} })))
            .unwrap();
        response(&client, 1);
        client
            .sender
            .send(notify("initialized", json!({})))
            .unwrap();

        // Used to end the server: `?` on the params error left `run`.
        client
            .sender
            .send(request(2, "textDocument/hover", json!({ "bogus": 1 })))
            .unwrap();
        let r = response(&client, 2);
        let code = r.response_result.err().map(|e| e.code);
        assert_eq!(code, Some(ErrorCode::InvalidParams as i32));
        client
            .sender
            .send(notify("textDocument/didOpen", json!({ "bogus": 1 })))
            .unwrap();

        // Still serving.
        let uri = "file:///nonexistent/cagara-test/a.cagara";
        client
            .sender
            .send(notify(
                "textDocument/didOpen",
                json!({ "textDocument": {
                    "uri": uri, "languageId": "cagara", "version": 1,
                    "text": "x = 1 + 2\n"
                } }),
            ))
            .unwrap();
        client
            .sender
            .send(request(
                3,
                "textDocument/hover",
                json!({ "textDocument": { "uri": uri }, "position": { "line": 0, "character": 0 } }),
            ))
            .unwrap();
        let r = response(&client, 3);
        let hover = r.response_result.expect("hover succeeds");
        assert!(!hover.is_null(), "no hover");

        client
            .sender
            .send(request(4, "shutdown", serde_json::Value::Null))
            .unwrap();
        response(&client, 4);
        client
            .sender
            .send(notify("exit", serde_json::Value::Null))
            .unwrap();
        t.join().unwrap().unwrap();
    }

    /// The documents a burst republishes, by file name.
    fn published(client: &Connection, quiet: Duration) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(message) = client.receiver.recv_timeout(quiet) {
            let Message::Notification(n) = message else {
                continue;
            };
            if n.method != PublishDiagnostics::METHOD {
                continue;
            }
            let params: PublishDiagnosticsParams = serde_json::from_value(n.params).unwrap();
            out.push(
                params
                    .uri
                    .as_str()
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_string(),
            );
        }
        out.sort();
        out
    }

    /// Collect every diagnostic message the client was sent.
    /// See `tests::notifications` for why the two waits differ.
    fn messages(client: &Connection, budget: Duration) -> Vec<String> {
        let Ok(first) = client.receiver.recv_timeout(budget) else {
            return Vec::new();
        };
        let mut pending = vec![first];
        while let Ok(message) = client.receiver.recv_timeout(Duration::from_millis(600)) {
            pending.push(message);
        }
        let mut out = Vec::new();
        for message in pending {
            let Message::Notification(n) = message else {
                continue;
            };
            if n.method != PublishDiagnostics::METHOD {
                continue;
            }
            let params: PublishDiagnosticsParams = serde_json::from_value(n.params).unwrap();
            assert!(
                params.version.is_some(),
                "the document version is echoed back, so a stale publish is recognisable"
            );
            for d in params.diagnostics {
                assert!(d.code.is_some(), "every diagnostic carries a code: {d:?}");
                out.push(d.message);
            }
        }
        out
    }

    /// Run one burst through the analysis thread, and report what an editor
    /// would be left with: the document's symbol names, the diagnostics of the
    /// last publish, and how many publishes the burst produced.
    ///
    /// The work is queued before the thread starts, so `next_batch` takes all
    /// of it: a burst is one batch however fast the analysis is. That is what
    /// makes a test of burst behaviour deterministic instead of a race against
    /// the analysis thread draining the queue between two keystrokes.
    fn burst_outcome(queued: Vec<Notification>, uri: &str) -> (Vec<String>, Vec<String>, usize) {
        let (work, jobs) = crossbeam_channel::unbounded::<Work>();
        let (out, sent) = crossbeam_channel::unbounded::<Message>();
        for n in queued {
            work.send(Work::Notify(n)).expect("queue");
        }
        work.send(Work::Request {
            id: RequestId::from(99),
            method: "textDocument/documentSymbol".into(),
            params: json!({ "textDocument": { "uri": uri } }),
        })
        .expect("queue");
        let t = std::thread::spawn({
            let cancelled = std::sync::Arc::new(Cancellations::default());
            move || analyse(jobs, out, cancelled, cagara_sql::Dialect::Ansi, None)
        });
        // The answer arrives as a response message, like every other answer
        // now that the analysis thread replies directly. Everything the burst
        // published arrives on the same channel before it, so it is collected
        // on the way.
        let mut publishes = 0;
        let mut diagnostics = Vec::new();
        let symbols = loop {
            let m = sent
                .recv_timeout(Duration::from_secs(60))
                .unwrap_or_else(|e| panic!("no documentSymbol answer: {e}"));
            let Message::Response(r) = m else {
                if let Message::Notification(n) = m {
                    if n.method != PublishDiagnostics::METHOD {
                        continue;
                    }
                    let p: PublishDiagnosticsParams =
                        serde_json::from_value(n.params).expect("publish");
                    if p.uri.as_str() != uri {
                        continue;
                    }
                    publishes += 1;
                    diagnostics = p.diagnostics.iter().map(|d| d.message.clone()).collect();
                }
                continue;
            };
            assert_eq!(r.id, RequestId::from(99), "the answer to the request");
            match r.response_result {
                Ok(v) => break v,
                Err(e) => panic!("documentSymbol failed: {}", e.message),
            }
        };
        let names: Vec<String> = symbols
            .as_array()
            .unwrap_or_else(|| panic!("symbols: {symbols}"))
            .iter()
            .filter_map(|s| s["name"].as_str().map(str::to_string))
            .collect();
        // Closing the work channel is what ends the analysis thread.
        drop(work);
        t.join().expect("the analysis thread ended");
        (names, diagnostics, publishes)
    }

    /// A burst of ranged changes is one notification that reproduces exactly
    /// the text the client sent.
    ///
    /// Each range is written against the text the change before it produced —
    /// that is what the protocol means — so the edits only line up when all of
    /// them are applied, in order. The collector used to keep just the last
    /// `didChange` of a document, and the second range here then points past
    /// the end of the un-edited line: the rename disappeared from the document
    /// and the user's first keystrokes were checked as if they never happened.
    #[test]
    fn a_burst_of_ranged_changes_coalesces_without_losing_an_edit() {
        let original = "alpha = 1\nzeta = 2\n";
        // `alpha` -> `alphabet` (line 0, units 0..5), then the `1` that the
        // longer name pushed to unit 11 -> `42`. The second range only exists
        // in the text the first change produced.
        let first = notification(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": URI, "version": 2 },
                "contentChanges": [{
                    "range": { "start": { "line": 0, "character": 0 },
                               "end": { "line": 0, "character": 5 } },
                    "text": "alphabet"
                }]
            }),
        );
        let second = notification(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": URI, "version": 3 },
                "contentChanges": [{
                    "range": { "start": { "line": 0, "character": 11 },
                               "end": { "line": 0, "character": 12 } },
                    "text": "42"
                }]
            }),
        );

        let batch = coalesce_changes(vec![first, second]);
        assert_eq!(batch.len(), 1, "a burst is one analysis, not one per edit");
        let params: DidChangeTextDocumentParams =
            serde_json::from_value(batch[0].params.clone()).expect("a didChange");
        assert_eq!(
            params.text_document.version, 3,
            "the newest version is the one diagnostics echo back"
        );
        let mut text = original.to_string();
        for change in params.content_changes {
            text = match change.range {
                None => change.text,
                Some(range) => apply_change(&text, range, &change.text).expect("a valid range"),
            };
        }
        assert_eq!(text, "alphabet = 42\nzeta = 2\n", "every edit, in order");
    }

    /// A save of the document splits a burst; another document's change does
    /// not.
    ///
    /// A save can replace the buffer with the text the client wrote to disk, so
    /// a change before it and a change after it are written against different
    /// texts and must not be merged across it. A change for a different
    /// document touches nothing here, so the run carries on through it.
    #[test]
    fn only_a_barrier_for_the_same_document_splits_a_burst() {
        let change = |uri: &str, version: i32, text: &str| {
            notification(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": version },
                    "contentChanges": [{
                        "range": { "start": { "line": 0, "character": 0 },
                                   "end": { "line": 0, "character": 0 } },
                        "text": text
                    }]
                }),
            )
        };
        let other = "file:///nonexistent/cagara-caps/other.cagara";

        let merged = coalesce_changes(vec![
            change(URI, 2, "a"),
            change(other, 2, "b"),
            change(URI, 3, "c"),
        ]);
        assert_eq!(
            merged.len(),
            2,
            "one notification for this document, one for the other"
        );
        let p: DidChangeTextDocumentParams =
            serde_json::from_value(merged[0].params.clone()).expect("a didChange");
        assert_eq!(p.text_document.version, 3);
        assert_eq!(
            p.content_changes.len(),
            2,
            "both of this document's changes survive, in order"
        );

        let saved = coalesce_changes(vec![
            change(URI, 2, "a"),
            notification(
                "textDocument/didSave",
                json!({ "textDocument": { "uri": URI }, "text": "alpha = 1\n" }),
            ),
            change(URI, 3, "b"),
        ]);
        assert_eq!(saved.len(), 3, "a save is not merged over");
        let before: DidChangeTextDocumentParams =
            serde_json::from_value(saved[0].params.clone()).expect("a didChange");
        let after: DidChangeTextDocumentParams =
            serde_json::from_value(saved[2].params.clone()).expect("a didChange");
        assert_eq!(before.content_changes.len(), 1);
        assert_eq!(after.content_changes.len(), 1);
        assert_eq!(before.text_document.version, 2);
        assert_eq!(after.text_document.version, 3);
    }

    /// A burst of ranged edits leaves the document exactly as opening the
    /// final text would: same symbols, same diagnostics, and one analysis.
    ///
    /// This is the end-to-end shape of the bug the coalescing fixes. The first
    /// change renames `alpha`, the second uses the new name from another line.
    /// Keeping only the second change checked `bravo` in a document that never
    /// defines it, so the burst and the fresh open disagreed on both the
    /// outline and the errors.
    #[test]
    fn a_burst_of_ranged_edits_matches_opening_the_final_text() {
        let opened = notification(
            "textDocument/didOpen",
            json!({ "textDocument": {
                "uri": URI, "languageId": "cagara", "version": 1,
                "text": "alpha = 1\nzeta = 2\n"
            } }),
        );
        let first = notification(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": URI, "version": 2 },
                "contentChanges": [{
                    "range": { "start": { "line": 0, "character": 0 },
                               "end": { "line": 0, "character": 5 } },
                    "text": "bravo"
                }]
            }),
        );
        let second = notification(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": URI, "version": 3 },
                "contentChanges": [{
                    "range": { "start": { "line": 1, "character": 7 },
                               "end": { "line": 1, "character": 8 } },
                    "text": "bravo + 1"
                }]
            }),
        );
        let (names, diagnostics, publishes) = burst_outcome(vec![opened, first, second], URI);
        assert_eq!(
            names,
            ["bravo", "zeta"].map(str::to_string),
            "both edits were applied, in order: {names:?}"
        );
        assert_eq!(
            publishes, 2,
            "one publish for the open and one for the burst — not one per edit"
        );

        // The same document, opened already holding the text the burst ended
        // with. If the burst was checked as the document the client sent, the
        // two agree on everything an editor shows.
        let fresh = notification(
            "textDocument/didOpen",
            json!({ "textDocument": {
                "uri": URI, "languageId": "cagara", "version": 3,
                "text": "bravo = 1\nzeta = bravo + 1\n"
            } }),
        );
        let (fresh_names, fresh_diagnostics, _) = burst_outcome(vec![fresh], URI);
        assert_eq!(
            names, fresh_names,
            "a burst leaves the same outline as opening the final text"
        );
        assert_eq!(
            diagnostics, fresh_diagnostics,
            "and the same diagnostics: the burst was checked as the final text"
        );
    }

    /// A cancel that arrives after the answer does not cancel the *next* request.
    ///
    /// JSON-RPC ids are the client's to reuse. A cancel read after its request was
    /// answered used to be remembered as if it were early, so the next request
    /// that reused the id came back `RequestCanceled` — a hover that silently never
    /// arrives. An early cancel (read before its request) must still work; the
    /// protocol test below covers that direction.
    #[test]
    fn a_late_cancel_does_not_cancel_a_reused_id() {
        let c = Cancellations::default();
        let id = RequestId::from(7);
        // A late cancel: the request was queued, answered, then the cancel read.
        c.queued(&id);
        c.answered(&id);
        c.cancel(id.clone());
        assert!(
            !c.is_cancelled(&id),
            "the late cancel names an answered request"
        );
        // Reusing the id is a new request, and it is not cancelled.
        c.queued(&id);
        assert!(!c.is_cancelled(&id), "the reused id is a different request");
        c.answered(&id);
        // An early cancel still cancels the request that follows it.
        let next = RequestId::from(8);
        c.cancel(next.clone());
        c.queued(&next);
        assert!(c.is_cancelled(&next), "an early cancel is remembered");
    }

    /// A request the client cancels is answered `RequestCancelled`, not with a
    /// result it no longer wants.
    ///
    /// The cancel is sent immediately before the request it names, so it is the
    /// first of the two the router reads, and the answer is decided before any
    /// analysis happens — no part of this test depends on which thread wins.
    /// It is also the case the blocking router could not serve at all: it
    /// waited for the answer to one request before reading the next message, so
    /// a cancel was still unread when the result it was meant to stop had
    /// already been sent.
    ///
    /// The protocol wants a response to every request, so the cancelled one is
    /// answered rather than dropped; the editor sees the code and discards it
    /// instead of drawing a stale hover.
    #[test]
    fn a_cancelled_request_is_answered_with_request_cancelled() {
        let mut ed = Editor::start();
        ed.open(URI, DOC);
        let _ = ed.published(URI, SERVER_BUDGET);

        let id = ed.next;
        ed.next += 1;
        ed.client
            .sender
            .send(notify("$/cancelRequest", json!({ "id": id })))
            .expect("cancel");
        ed.client
            .sender
            .send(request(
                id,
                "textDocument/documentSymbol",
                json!({ "textDocument": { "uri": URI } }),
            ))
            .expect("request");
        let r = response(&ed.client, id);
        let e = r
            .response_result
            .expect_err("a cancelled request must not be answered with a result");
        assert_eq!(
            e.code,
            ErrorCode::RequestCanceled as i32,
            "RequestCancelled, -32800: {}",
            e.message
        );
        // Pinned as the number on the wire, not just the enum the crate spells
        // with one `l`: an editor compares the protocol's code.
        assert_eq!(e.code, -32800);

        // The cancel is for one request, not for the session: the same question
        // asked again is answered.
        let syms = ed.ask(
            "textDocument/documentSymbol",
            json!({ "textDocument": { "uri": URI } }),
        );
        assert!(
            syms.as_array().is_some_and(|a| !a.is_empty()),
            "symbols after a cancel: {syms}"
        );
        ed.close();
    }

    /// A burst of requests is answered exactly once each.
    ///
    /// Requests used to be answered one at a time, each waiting for the answer
    /// to the one before it. Now the router queues them and keeps reading, so
    /// the answers come from the analysis thread; the risk that buys is a
    /// request answered twice, or not at all, and this is the test for it.
    #[test]
    fn a_burst_of_requests_is_each_answered_exactly_once() {
        let mut ed = Editor::start();
        ed.open(URI, DOC);
        let _ = ed.published(URI, SERVER_BUDGET);

        let ids: Vec<i32> = (100..108).collect();
        for id in &ids {
            ed.client
                .sender
                .send(request(
                    *id,
                    "textDocument/documentSymbol",
                    json!({ "textDocument": { "uri": URI } }),
                ))
                .expect("request");
        }
        let mut answered: Vec<i32> = Vec::new();
        while answered.len() < ids.len() {
            match ed.client.receiver.recv_timeout(Duration::from_secs(60)) {
                Ok(Message::Response(r)) => {
                    let id = r.id.to_string().parse().expect("a numeric id");
                    answered.push(id);
                }
                // The publishes of the open and of the burst arrive between the
                // answers and are not what this test is about.
                Ok(_) => {}
                Err(e) => panic!(
                    "{} of {} requests answered before the stream went quiet: {e}",
                    answered.len(),
                    ids.len()
                ),
            }
        }
        answered.sort();
        assert_eq!(answered, ids, "one answer per request");

        // Nothing follows: a second answer to any of them would show up here.
        let extra: Vec<i32> = ed
            .notifications(Duration::from_millis(400))
            .into_iter()
            .filter_map(|m| match m {
                Message::Response(r) => r.id.to_string().parse().ok(),
                _ => None,
            })
            .collect();
        assert!(
            extra.is_empty(),
            "a request was answered twice: {extra:?} after {ids:?}"
        );
        ed.close();
    }

    /// A ranged `didChange` is an *edit*, not a whole-document replacement.
    ///
    /// The session advertises incremental sync, so this is the path every
    /// keystroke takes. A server that ignored the range would keep only the
    /// replacement text — a file of one word — and the next publish would say
    /// so; a server that applied it to the wrong offset would report a
    /// different error. Both are visible here.
    #[test]
    fn a_ranged_change_edits_the_document() {
        let dir = std::env::temp_dir().join("cagara-lsp-incremental");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("q.cagara");
        let src = "t : query { a = int } = table \"s\" \"t\"\nq = t & where (.a > 1)\n";
        std::fs::write(&f, src).unwrap();

        let (server, client) = Connection::memory();
        let t =
            std::thread::spawn(move || serve(&server, "0.3.1 (test)").map_err(|e| e.to_string()));
        client
            .sender
            .send(request(1, "initialize", json!({ "capabilities": {} })))
            .unwrap();
        let _ = response(&client, 1);
        client
            .sender
            .send(notify("initialized", json!({})))
            .unwrap();
        let _ = client.receiver.recv_timeout(Duration::from_secs(30));
        let uri = format!("file://{}", f.display());
        client
            .sender
            .send(notify(
                "textDocument/didOpen",
                json!({ "textDocument": {
                    "uri": uri, "languageId": "cagara", "version": 1, "text": src
                } }),
            ))
            .unwrap();
        // An assertion of silence: it has to spend the wait to make its point.
        // The diagnostics this test then looks for *do* arrive, so they get the
        // generous budget.
        let quiet = SERVER_BUDGET;
        assert!(
            messages(&client, SERVER_SILENCE).is_empty(),
            "the file checks"
        );

        // Replace `(.a > 1)` with `(.nope > 1)`: line 1, columns 13..21.
        client
            .sender
            .send(notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": 2 },
                    "contentChanges": [{
                        "range": {
                            "start": { "line": 1, "character": 13 },
                            "end": { "line": 1, "character": 21 }
                        },
                        "text": "(.nope > 1)"
                    }]
                }),
            ))
            .unwrap();
        let found = messages(&client, quiet);
        assert!(
            found.iter().any(|m| m.contains("no column `nope`")),
            "the edited text was not checked: {found:?}"
        );
        // A whole-document change still works, which is what a client that
        // ignores the capability sends.
        client
            .sender
            .send(notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": 3 },
                    "contentChanges": [{ "text": src }]
                }),
            ))
            .unwrap();
        assert!(
            messages(&client, quiet).is_empty(),
            "a full replacement with the original text checks again"
        );

        // `shutdown` answers and then waits for `exit`; without it the server thread
        // sits in its read loop until the 30-second timeout the library imposes, and
        // `let _ = t.join()` threw that failure away. So this test cost 31 s to prove
        // a full-document replacement and never checked that the server shut down.
        // The sibling test above sends `exit` and asserts the join.
        client
            .sender
            .send(request(2, "shutdown", serde_json::Value::Null))
            .unwrap();
        let _ = response(&client, 2);
        client
            .sender
            .send(notify("exit", serde_json::Value::Null))
            .unwrap();
        t.join().unwrap().unwrap();
    }

    /// The symbol names in a `documentSymbol` answer, in document order.
    fn symbol_names(symbols: &Value) -> Vec<String> {
        symbols
            .as_array()
            .unwrap_or_else(|| panic!("symbols: {symbols}"))
            .iter()
            .filter_map(|s| s["name"].as_str().map(str::to_string))
            .collect()
    }

    /// A save carrying different text resynchronises the workspace.
    ///
    /// `didSave` assigned the server's copy of the document and stopped there,
    /// so the *workspace* — the text the analysis actually reads — kept the
    /// pre-save text. Two copies of one document disagreeing is not a state a
    /// later reader can reason about: `documentSymbol` answers from the
    /// workspace, and a rebuild takes its buffers from the other copy.
    ///
    /// This is the resynchronisation path rather than the common one. A save
    /// normally writes the buffer, so the text matches and nothing is re-parsed;
    /// `a_save_publishes_only_the_documents_that_changed` pins that case, and
    /// the comparison here is what keeps the two from being the same code path.
    #[test]
    fn a_save_resynchronises_the_document_the_analysis_reads() {
        let mut ed = Editor::start();
        ed.open(URI, "alpha = 1\nq = 2\n");
        let opened = ed.ask(
            "textDocument/documentSymbol",
            json!({ "textDocument": { "uri": URI } }),
        );
        assert_eq!(symbol_names(&opened), ["alpha", "q"], "the opened text");

        // The client saved text the server has not been told about. `includeText`
        // is what lets it send that, which is why the capability asks for it.
        ed.client
            .sender
            .send(notify(
                "textDocument/didSave",
                json!({ "textDocument": { "uri": URI }, "text": "bravo = 1\nzeta = 2\n" }),
            ))
            .unwrap();

        let saved = ed.ask(
            "textDocument/documentSymbol",
            json!({ "textDocument": { "uri": URI } }),
        );
        assert_eq!(
            symbol_names(&saved),
            ["bravo", "zeta"],
            "the workspace must hold the text that was saved, not the text before it"
        );
        ed.close();
    }

    /// A save without text is still a save.
    ///
    /// `includeText` is what the server *asks* for; a client may ignore it and
    /// send only the URI. The handler must then fall back to the file rather
    /// than treat the notification as malformed, so this asserts the session
    /// survives it and the document is unchanged.
    #[test]
    fn a_save_without_text_is_harmless() {
        let mut ed = Editor::start();
        ed.open(URI, "alpha = 1\nq = 2\n");
        ed.client
            .sender
            .send(notify(
                "textDocument/didSave",
                json!({ "textDocument": { "uri": URI } }),
            ))
            .unwrap();

        let after = ed.ask(
            "textDocument/documentSymbol",
            json!({ "textDocument": { "uri": URI } }),
        );
        assert_eq!(
            symbol_names(&after),
            ["alpha", "q"],
            "a save with no text must leave the buffer alone"
        );
        ed.close();
    }

    /// The dialect a client configures reaches the diagnostics it is shown.
    ///
    /// This is the setting the finding asked for, end to end through the protocol: a
    /// `groups` window frame is refused for MySQL and T-SQL (both document
    /// `{ ROWS | RANGE }`) and fine for DuckDB. So the same document must gain a
    /// diagnostic when the server is initialized for MySQL and lose it when it is
    /// re-initialized for DuckDB — which only happens if `cagara.dialect` is read and
    /// threaded all the way into `cagara_sql::Options`.
    ///
    /// The negative control is built in: with no setting, the fallback is ANSI, which
    /// has every frame unit, so the document is clean. A server that ignored the
    /// setting would pass the ANSI case and fail the MySQL one.
    #[test]
    fn a_configured_dialect_reaches_the_diagnostics() {
        const FRAME: &str = "f : query { k = int, n = int } = table \"m\" \"f\"\n\
                            q = f & select { s = over { order = [asc .k], \
                            frame = groups (preceding 1) currentRow } (sum .n) }\n";

        // No setting: ANSI, which reads `GROUPS`, so nothing is reported.
        let mut ed = Editor::start();
        ed.open(URI, FRAME);
        let none = ed.published(URI, Duration::from_secs(2));
        assert!(
            !none.iter().any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("`groups` window frame"))),
            "with no dialect the fallback is ANSI, which has `GROUPS`: {none:?}"
        );
        ed.close();

        // Initialized for MySQL, which does not: the refusal is published.
        let mut ed = Editor::start_with(json!({
            "capabilities": {},
            "initializationOptions": { "cagara": { "dialect": "mysql" } },
        }));
        ed.open(URI, FRAME);
        let mysql = ed.published(URI, Duration::from_secs(2));
        assert!(
            mysql.iter().any(|d| d["message"]
                .as_str()
                .is_some_and(|m| m.contains("`groups` window frame"))),
            "a MySQL window must show the frame refusal: {mysql:?}"
        );
        // And the code is the structured kind, not a reading of the message.
        let refused = mysql
            .iter()
            .find(|d| {
                d["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("`groups` window frame"))
            })
            .expect("the refusal");
        assert_eq!(refused["code"], json!("lowering"), "{refused:?}");

        // A settings change re-publishes: the same open document, now for DuckDB,
        // which reads `GROUPS`, so the diagnostic goes away without reopening it.
        ed.client
            .sender
            .send(notify(
                "workspace/didChangeConfiguration",
                json!({ "settings": { "cagara": { "dialect": "duckdb" } } }),
            ))
            .unwrap();
        let duckdb = ed.published(URI, Duration::from_secs(2));
        assert!(
            duckdb.is_empty()
                || !duckdb.iter().any(|d| d["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("`groups` window frame"))),
            "after switching to duckdb the frame is readable: {duckdb:?}"
        );
        ed.close();
    }

    /// A misspelled dialect warns and falls back, rather than killing the session.
    ///
    /// A configuration value is not program text: getting it wrong must not stop the
    /// editor working. The warning says what the known names are, and diagnostics keep
    /// coming on the fallback so the user sees why nothing else changed.
    #[test]
    fn an_unknown_dialect_warns_and_falls_back() {
        let mut ed = Editor::start_with(json!({
            "capabilities": {},
            "initializationOptions": { "cagara": { "dialect": "mysql" } },
        }));
        ed.open(URI, "q = 1\n");
        let _ = ed.published(URI, Duration::from_secs(2));
        ed.client
            .sender
            .send(notify(
                "workspace/didChangeConfiguration",
                json!({ "settings": { "cagara": { "dialect": "maysql" } } }),
            ))
            .unwrap();
        let warnings: Vec<String> = ed
            .notifications(Duration::from_secs(2))
            .into_iter()
            .filter_map(|m| match m {
                Message::Notification(n) if n.method == "window/showMessage" => {
                    n.params["message"].as_str().map(str::to_string)
                }
                _ => None,
            })
            .collect();
        assert!(
            warnings.iter().any(|w| w.contains("maysql")),
            "the warning must name the value that was not understood: {warnings:?}"
        );
        ed.close();
    }

    /// A save republishes the documents whose modules changed, and no others.
    ///
    /// Every save used to publish every open document, three times over: once
    /// from `didSave`, once from the watched-file event that the same write
    /// raises, and once from the refresh behind a burst. On a project whose
    /// library files run to megabytes, that was the whole cost of a save — N
    /// compilations to discover that N-1 documents still say the same thing.
    #[test]
    fn a_save_publishes_only_the_documents_that_changed() {
        let dir = std::env::temp_dir().join("cagara-lsp-publish");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.cagara");
        let b = dir.join("b.cagara");
        let lib = dir.join("lib.cagara");
        let a_src = "import \"lib.cagara\"\nqa = value\n";
        let b_src = "qb = 1 + 1\n";
        let lib_src = "value = 1\n";
        std::fs::write(&a, a_src).unwrap();
        std::fs::write(&b, b_src).unwrap();
        std::fs::write(&lib, lib_src).unwrap();

        let (server, client) = Connection::memory();
        let t =
            std::thread::spawn(move || serve(&server, "0.3.1 (test)").map_err(|e| e.to_string()));
        client
            .sender
            .send(request(1, "initialize", json!({ "capabilities": {} })))
            .unwrap();
        let _ = response(&client, 1);
        client
            .sender
            .send(notify("initialized", json!({})))
            .unwrap();
        // The build announcement.
        let _ = client.receiver.recv_timeout(Duration::from_secs(30));

        let uri = |p: &std::path::Path| format!("file://{}", p.display());
        for (path, text) in [(&a, a_src), (&b, b_src), (&lib, lib_src)] {
            client
                .sender
                .send(notify(
                    "textDocument/didOpen",
                    json!({ "textDocument": {
                        "uri": uri(path), "languageId": "cagara", "version": 1, "text": text
                    } }),
                ))
                .unwrap();
        }
        // Opening publishes each document as it arrives. `a` can appear twice: it
        // is published when it opens, and again when `lib` opens, because `a` reads
        // `lib` and its diagnostics were computed against a workspace where `lib`
        // was whatever was on disk. Republishing a root that reaches the module
        // that just arrived is what keeps a fix from staying on screen — see
        // `Workspace::mark_needs_publish_with_dependents`.
        let opened = published(&client, SERVER_BUDGET);
        let unique: Vec<&String> = {
            let mut v: Vec<&String> = opened.iter().collect();
            v.sort();
            v.dedup();
            v
        };
        assert_eq!(
            unique,
            vec!["a.cagara", "b.cagara", "lib.cagara"],
            "every opened document is published: {opened:?}"
        );

        let quiet = SERVER_BUDGET;

        // Typing in `a` publishes `a`.
        client
            .sender
            .send(notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri(&a), "version": 2 },
                    "contentChanges": [{ "text": "import \"lib.cagara\"\nqa = value + 1\n" }]
                }),
            ))
            .unwrap();
        assert_eq!(published(&client, quiet), vec!["a.cagara"]);

        // Saving it publishes nothing: no module moved.
        client
            .sender
            .send(notify(
                "textDocument/didSave",
                json!({
                    "textDocument": { "uri": uri(&a) },
                    "text": "import \"lib.cagara\"\nqa = value + 1\n"
                }),
            ))
            .unwrap();
        assert!(
            published(&client, quiet).is_empty(),
            "a save of unchanged modules republished"
        );

        // Editing the library republishes it and the document that reads it,
        // and not the unrelated one.
        client
            .sender
            .send(notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri(&lib), "version": 2 },
                    "contentChanges": [{ "text": "value = 2\n" }]
                }),
            ))
            .unwrap();
        assert_eq!(published(&client, quiet), vec!["a.cagara", "lib.cagara"]);

        client
            .sender
            .send(request(2, "shutdown", serde_json::Value::Null))
            .unwrap();
        let _ = response(&client, 2);
        client
            .sender
            .send(notify("exit", serde_json::Value::Null))
            .unwrap();
        t.join().unwrap().unwrap();
    }

    /// A diagnostic a fix exists for comes with that fix, and a fix built from
    /// the wrong span would rewrite the wrong text — so the edit is asserted,
    /// not just its title.
    ///
    /// Two rules are mechanical: a bare sort key (`asc (…)` / `desc (…)`), and a
    /// name a "did you mean" already resolved. The join warning and the nullable
    /// coercion are deliberately absent from `analysis::code_actions`: their
    /// messages name the problem but not the span to rewrite.
    #[test]
    fn a_fixable_diagnostic_comes_with_its_fix() {
        let dir = std::env::temp_dir().join("cagara-lsp-fixes");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("q.cagara");
        let src = "t : query { a = int } = table \"s\" \"t\"\n\
                   q = t & where (.a > 0)\n\
                   unsorted = t & order [.a]\n\
                   bad : intt = 1\n";
        std::fs::write(&f, src).unwrap();

        let (server, client) = Connection::memory();
        let t =
            std::thread::spawn(move || serve(&server, "0.4.1 (test)").map_err(|e| e.to_string()));
        client
            .sender
            .send(request(1, "initialize", json!({ "capabilities": {} })))
            .unwrap();
        let _ = response(&client, 1);
        client
            .sender
            .send(notify("initialized", json!({})))
            .unwrap();
        let _ = client.receiver.recv_timeout(Duration::from_secs(30));
        let uri = format!("file://{}", f.display());
        client
            .sender
            .send(notify(
                "textDocument/didOpen",
                json!({ "textDocument": {
                    "uri": uri, "languageId": "cagara", "version": 1, "text": src
                } }),
            ))
            .unwrap();
        let quiet = SERVER_BUDGET;
        assert!(
            !messages(&client, quiet).is_empty(),
            "the file has an error and a warning"
        );

        // The whole document, so every diagnostic with a fix answers.
        let whole = json!({
            "textDocument": { "uri": uri },
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 99, "character": 0 }
            },
            "context": { "diagnostics": [] }
        });
        client
            .sender
            .send(request(2, "textDocument/codeAction", whole))
            .unwrap();
        let r = response(&client, 2);
        let actions: Vec<serde_json::Value> =
            serde_json::from_value(r.response_result.unwrap()).unwrap();
        let titles: Vec<&str> = actions
            .iter()
            .filter_map(|a| a.get("title").and_then(|t| t.as_str()))
            .collect();
        assert!(
            titles.iter().any(|t| t.contains("asc")),
            "no `asc` fix: {titles:?}"
        );
        assert!(
            titles.iter().any(|t| t.contains("desc")),
            "no `desc` fix: {titles:?}"
        );
        assert!(
            titles.iter().any(|t| t.contains("Rename to `int`")),
            "no rename fix: {titles:?}"
        );
        // `changes` is a map of URI to edits, so the edit is found by value.
        let texts: Vec<&str> = actions
            .iter()
            .filter_map(|a| a.pointer("/edit/changes").and_then(|c| c.as_object()))
            .filter_map(|c| c.values().next())
            .filter_map(|edits| edits.get(0))
            .filter_map(|e| e.get("newText").and_then(|t| t.as_str()))
            .collect();
        assert!(texts.contains(&"asc (.a)"), "edits: {texts:?}");
        assert!(texts.contains(&"desc (.a)"), "edits: {texts:?}");
        assert!(texts.contains(&"int"), "edits: {texts:?}");

        // Inlay hints: the inferred type of a definition that does not write
        // one, and none for the one that does.
        let params = json!({
            "textDocument": { "uri": uri },
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 99, "character": 0 }
            }
        });
        client
            .sender
            .send(request(3, "textDocument/inlayHint", params))
            .unwrap();
        let r = response(&client, 3);
        let hints: Vec<serde_json::Value> =
            serde_json::from_value(r.response_result.unwrap()).unwrap();
        let labels: Vec<&str> = hints
            .iter()
            .filter_map(|h| h.get("label").and_then(|l| l.as_str()))
            .collect();
        assert!(
            labels.iter().any(|l| l.contains("query { a = int }")),
            "no type hint for `q`: {labels:?}"
        );
        // `t` and `bad` write their types; `unsorted` failed to check, so it has
        // none to show. One hint, therefore.
        assert_eq!(labels.len(), 1, "hints: {labels:?}");

        // A fix comes from the diagnostic itself. The two mechanical ones are a
        // bare sort key and a name a "did you mean" resolved; the join-rename fix
        // is gone, because the compiler renames the column instead of warning
        // about it.
        client
            .sender
            .send(notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": 2 },
                    "contentChanges": [{
                        "text": "t : query { a = int } = table \"s\" \"t\"\n\
                                 unsorted = t & order [.a]\n\
                                 bad : intt = 1\n"
                    }]
                }),
            ))
            .unwrap();
        let _ = messages(&client, quiet);
        let whole = json!({
            "textDocument": { "uri": uri },
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 99, "character": 0 }
            },
            "context": { "diagnostics": [] }
        });
        client
            .sender
            .send(request(5, "textDocument/codeAction", whole))
            .unwrap();
        let r = response(&client, 5);
        let actions: Vec<serde_json::Value> =
            serde_json::from_value(r.response_result.unwrap()).unwrap();
        let titles: Vec<&str> = actions
            .iter()
            .filter_map(|a| a.get("title").and_then(|t| t.as_str()))
            .collect();
        // The bare sort key offers both directions, and the unknown type offers
        // the name it was reaching for.
        assert!(
            titles.iter().any(|t| t.contains("`asc`"))
                && titles.iter().any(|t| t.contains("`desc`")),
            "the bare sort key has a fix: {titles:?}"
        );
        assert!(
            titles.iter().any(|t| t.contains("Rename to `int`")),
            "the unknown type has a \"did you mean\" fix: {titles:?}"
        );

        client
            .sender
            .send(request(4, "shutdown", serde_json::Value::Null))
            .unwrap();
        let _ = response(&client, 4);
        // See the note in the sibling test: without `exit` this waits out the
        // library's 30-second timeout and discards the error.
        client
            .sender
            .send(notify("exit", serde_json::Value::Null))
            .unwrap();
        t.join().unwrap().unwrap();
    }
    /// A malformed JSON payload is framed (its length is known) and therefore
    /// skippable: the reader reports it and keeps going to the next message.
    #[test]
    fn a_malformed_payload_does_not_end_the_reader() {
        fn frame(text: &str) -> Vec<u8> {
            let mut out = format!("Content-Length: {}\r\n\r\n", text.len()).into_bytes();
            out.extend_from_slice(text.as_bytes());
            out
        }
        let mut input = frame("{ not a json message");
        input.extend(frame(
            r#"{"jsonrpc":"2.0","method":"test/ping","params":null}"#,
        ));
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut cursor = std::io::Cursor::new(input);
        super::pump_reader(&mut cursor, tx);
        let messages: Vec<Message> = rx.try_iter().collect();
        assert!(
            messages
                .iter()
                .any(|m| matches!(m, Message::Notification(n) if n.method == "test/ping")),
            "the next frame must still be delivered: {messages:?}"
        );
    }

    /// A BOM in the client's text is one UTF-16 unit in its positions but not
    /// part of compiler source: diagnostics/ranges shift by it and incoming
    /// positions (hover, incremental edits) are mapped back without it.
    #[test]
    fn a_bom_is_shifted_at_the_protocol_boundary() {
        let src = "q = nope\n";
        let mut plain = Editor::start();
        plain.open(URI, src);
        let plain_diags = plain.published(URI, SERVER_BUDGET);
        plain.close();
        assert!(!plain_diags.is_empty(), "fixture must have a diagnostic");

        let mut bom = Editor::start();
        bom.open(URI, &format!("\u{feff}{src}"));
        let bom_diags = bom.published(URI, SERVER_BUDGET);
        assert_eq!(bom_diags.len(), plain_diags.len(), "{bom_diags:?}");
        let plain_range = &plain_diags[0]["range"];
        let bom_range = &bom_diags[0]["range"];
        assert_eq!(bom_range["start"]["line"], plain_range["start"]["line"]);
        assert_eq!(
            bom_range["start"]["character"].as_u64().expect("character"),
            plain_range["start"]["character"]
                .as_u64()
                .expect("character")
                + 1,
            "the client counts the BOM: {bom_diags:?}"
        );

        // Hover at client columns counts the BOM: `q` is at client column 1.
        let hover = bom.ask("textDocument/hover", Editor::at(URI, 0, 1));
        assert!(
            hover.to_string().contains('q'),
            "hover at the client position must find q: {hover}"
        );
        bom.close();
    }

    /// An incremental edit on the first line after a BOM uses client positions;
    /// applying it to the stripped text without the shift corrupts the line.
    #[test]
    fn an_edit_after_a_bom_is_applied_at_the_client_position() {
        let mut ed = Editor::start();
        ed.open(URI, "\u{feff}q = 1\n");
        let _ = ed.published(URI, SERVER_BUDGET);
        ed.client
            .sender
            .send(notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": URI, "version": 2 },
                    "contentChanges": [{
                        "range": {
                            "start": { "line": 0, "character": 5 },
                            "end": { "line": 0, "character": 6 }
                        },
                        "text": "nope"
                    }]
                }),
            ))
            .unwrap();
        let diags = ed.published(URI, SERVER_BUDGET);
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert_eq!(diags[0]["range"]["start"]["line"], 0, "{diags:?}");
        assert_eq!(
            diags[0]["range"]["start"]["character"], 5,
            "the diagnostic column includes the BOM: {diags:?}"
        );
        ed.close();
    }

    /// A `cagara.toml` watched-file event re-resolves the target instead of
    /// leaving the startup manifest cached forever.
    #[test]
    fn a_manifest_change_is_re_read_and_changes_the_dialect() {
        let dir = tempfile::tempdir().expect("temp dir");
        let manifest = dir.path().join("cagara.toml");
        std::fs::write(&manifest, "[defaults]\ndialect = \"postgres\"\n").unwrap();
        let mut state = super::State::new();
        state.cwd = dir.path().to_path_buf();
        state.dialect = cagara_sql::Dialect::Ansi;
        let (tx, _rx) = crossbeam_channel::unbounded();
        let event = || {
            Notification::new(
                "workspace/didChangeWatchedFiles".into(),
                json!({ "changes": [{
                    "uri": format!("file://{}", manifest.display()),
                    "type": 2
                }] }),
            )
        };
        super::notification(&tx, &mut state, event()).unwrap();
        assert_eq!(state.dialect, cagara_sql::Dialect::Postgres);
        std::fs::write(&manifest, "[defaults]\ndialect = \"mysql\"\n").unwrap();
        super::notification(&tx, &mut state, event()).unwrap();
        assert_eq!(state.dialect, cagara_sql::Dialect::Mysql);
    }

    #[test]
    fn a_broken_manifest_warns_even_when_the_dialect_stays_ansi() {
        let dir = tempfile::tempdir().expect("temp dir");
        let manifest = dir.path().join("cagara.toml");
        std::fs::write(&manifest, "not toml\n").unwrap();
        let mut state = super::State::new();
        state.cwd = dir.path().to_path_buf();
        state.dialect = cagara_sql::Dialect::Ansi;
        let (tx, rx) = crossbeam_channel::unbounded();
        super::notification(
            &tx,
            &mut state,
            Notification::new(
                "workspace/didChangeWatchedFiles".into(),
                json!({ "changes": [{
                    "uri": format!("file://{}", manifest.display()),
                    "type": 2
                }] }),
            ),
        )
        .unwrap();
        assert_eq!(state.dialect, cagara_sql::Dialect::Ansi);
        let warned = rx.try_iter().any(|m| {
            matches!(m, Message::Notification(n)
                if n.method == "window/showMessage"
                    && n.params["message"].as_str().is_some_and(|s| s.contains("cagara.toml")))
        });
        assert!(warned, "the broken manifest warning was dropped");
    }

    /// A watched data file is part of the graph: changing its header changes
    /// the diagnostic, and the event must publish the new (empty) set rather
    /// than being ignored because the path is not a `.cagara` module.
    #[test]
    fn a_data_file_watch_event_republishes_the_query_that_reads_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("main.cagara");
        let data = dir.path().join("data.csv");
        let src = "q = values (csv \"data.csv\") & where (.y == \"1\")\n";
        std::fs::write(&file, src).unwrap();
        std::fs::write(&data, "x\n1\n").unwrap();
        let uri = format!("file://{}", file.display());
        let data_uri = format!("file://{}", data.display());
        let mut ed = Editor::start();
        ed.open(&uri, src);
        let before = ed.published(&uri, SERVER_BUDGET);
        assert!(!before.is_empty(), "the header has no y column: {before:?}");
        std::fs::write(&data, "y\n1\n").unwrap();
        ed.client
            .sender
            .send(notify(
                "workspace/didChangeWatchedFiles",
                json!({ "changes": [{ "uri": data_uri, "type": 2 }] }),
            ))
            .unwrap();
        let messages = ed.notifications(SERVER_BUDGET);
        let after = messages.iter().find_map(|m| match m {
            Message::Notification(n)
                if n.method == "textDocument/publishDiagnostics"
                    && n.params["uri"] == json!(uri) =>
            {
                Some(
                    n.params["diagnostics"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default(),
                )
            }
            _ => None,
        });
        assert_eq!(
            after,
            Some(vec![]),
            "the changed data file must publish fixed diagnostics: {messages:?}"
        );
        ed.close();
    }
}

#[cfg(test)]
mod incremental_tests {
    use super::apply_change;
    use lsp_types::{Position, Range};

    fn range(sl: u32, sc: u32, el: u32, ec: u32) -> Range {
        Range {
            start: Position {
                line: sl,
                character: sc,
            },
            end: Position {
                line: el,
                character: ec,
            },
        }
    }

    /// A range edit replaces exactly the text between the two UTF-16
    /// positions, and nothing else.
    #[test]
    fn a_range_edit_replaces_what_it_covers() {
        let text = "q = users & where (.age > 18)\n";
        // `users` -> `people`.
        let out = apply_change(text, range(0, 4, 0, 9), "people").expect("a valid range");
        assert_eq!(out, "q = people & where (.age > 18)\n");
        // An insertion (empty range) at the end of a line: after `)`.
        let out = apply_change(text, range(0, 29, 0, 29), " & limit 1").expect("a valid range");
        assert_eq!(out, "q = users & where (.age > 18) & limit 1\n");
        // A deletion.
        let out = apply_change(text, range(0, 3, 0, 9), "").expect("a valid range");
        assert_eq!(out, "q = & where (.age > 18)\n");
        // Across lines: everything from the end of the first line to the end
        // of the second is one range, and replacing it joins the text.
        let text = "a = 1\nb = 2\n";
        let out = apply_change(text, range(0, 5, 1, 5), " & 1").expect("a valid range");
        assert_eq!(out, "a = 1 & 1\n");
    }

    /// Columns are UTF-16 code units, not bytes: an emoji before the edit point
    /// is two columns wide, and the edit still lands where the client meant.
    #[test]
    fn columns_count_utf16_units() {
        let text = "s = \"🎉\" & upper \"x\"\n";
        // `upper` starts at column 11 (the emoji counts as two).
        let out = apply_change(text, range(0, 11, 0, 16), "lower").expect("a valid range");
        assert_eq!(out, "s = \"🎉\" & lower \"x\"\n");
    }

    /// A character past the end of a line is clamped to the end, as the protocol
    /// says; a line that does not exist or a column inside a surrogate pair is
    /// refused rather than guessed.
    ///
    /// Clamping matters for the common "insert at end of line" edit from a client
    /// that counts one column too far: dropping it left the server one edit behind
    /// while the version advanced, which is a desync nobody sees until the file is
    /// saved.
    #[test]
    fn a_position_past_a_line_is_clamped_but_a_missing_line_is_not_guessed() {
        let text = "q = 1\n";
        // Past the end of line 0: the end of the line is the place meant.
        let out = apply_change(text, range(0, 10, 0, 12), "x").expect("clamped");
        assert_eq!(out, "q = 1x\n");
        // A line the document does not have has no place to clamp to.
        assert_eq!(apply_change(text, range(9, 0, 9, 3), "x"), None);
        // Inside the emoji: column 6 is the low half of the surrogate pair.
        let text = "s = \"🎉\"\n";
        assert_eq!(apply_change(text, range(0, 6, 0, 7), "x"), None);
    }
}

/// The session's starting dialect: the editor's setting, else the project's
/// manifest, else ANSI.
///
/// These are unit tests of the resolution, not protocol tests: the
/// initialization path sends its notes before it spawns the analysis thread,
/// and the decision is a pure function of the settings and a directory, so it
/// can be asked directly. Manifest failures are warnings rather than a failed
/// start on purpose — an editor with no diagnostics is worse than an editor
/// with ANSI ones.
#[cfg(test)]
mod dialect_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use serde_json::json;

    fn manifest(dir: &Path, body: &str) {
        std::fs::write(dir.join(cagara_config::FILE_NAME), body).expect("manifest");
    }

    /// The editor names a target: the manifest does not get a vote.
    #[test]
    fn an_editor_setting_wins_over_the_manifest() {
        let dir = tempfile::tempdir().expect("temp dir");
        manifest(dir.path(), "[defaults]\ndialect = \"duckdb\"\n");
        let settings = json!({ "cagara": { "dialect": "mysql" } });
        let (dialect, notes) = resolve_start_dialect(Some(&settings), dir.path());
        assert_eq!(dialect, Dialect::Mysql);
        assert!(notes.is_empty(), "an explicit target needs no explanation");
    }

    /// No setting: the project's manifest is the same answer the CLI gives.
    #[test]
    fn the_manifest_is_the_fallback_the_cli_would_use() {
        let dir = tempfile::tempdir().expect("temp dir");
        manifest(dir.path(), "[defaults]\ndialect = \"postgres\"\n");
        // An empty string is how the VS Code client says "not chosen".
        let settings = json!({ "cagara": { "dialect": "" } });
        let (dialect, notes) = resolve_start_dialect(Some(&settings), dir.path());
        assert_eq!(dialect, Dialect::Postgres);
        assert!(
            matches!(&notes[..], [Note::Info(message)] if message.contains("cagara.toml")),
            "the log says where the target came from"
        );
    }

    /// The search goes up, so a document opened in a subdirectory finds the
    /// project's manifest the way `cagara` run there does.
    #[test]
    fn the_manifest_is_found_above_the_working_directory() {
        let dir = tempfile::tempdir().expect("temp dir");
        manifest(dir.path(), "[defaults]\ndialect = \"trino\"\n");
        let nested = dir.path().join("queries");
        std::fs::create_dir_all(&nested).expect("nested");
        let (dialect, _) = resolve_start_dialect(None, &nested);
        assert_eq!(dialect, Dialect::Trino);
    }

    /// Nothing states a target: ANSI, which is the permissive one.
    #[test]
    fn no_setting_and_no_manifest_is_ansi() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (dialect, notes) = resolve_start_dialect(None, dir.path());
        assert_eq!(dialect, Dialect::Ansi);
        assert!(notes.is_empty(), "the default needs no warning");
    }

    /// A misspelled setting is reported and falls back, as it always was.
    #[test]
    fn an_unknown_editor_dialect_is_a_warning_not_a_failed_start() {
        let dir = tempfile::tempdir().expect("temp dir");
        manifest(dir.path(), "[defaults]\ndialect = \"postgres\"\n");
        let settings = json!({ "cagara": { "dialect": "postgress" } });
        let (dialect, notes) = resolve_start_dialect(Some(&settings), dir.path());
        // The *editor* said something it does not know. The manifest is not a
        // fallback here: the editor's intent was to override it, and a
        // misspelling should be visible rather than silently replaced.
        assert_eq!(dialect, Dialect::Ansi);
        assert!(
            matches!(&notes[..], [Note::Warning(message)] if message.contains("postgress")),
            "the warning names the value"
        );
        // The list is generated from `DIALECT_NAMES`, not hand-copied: every
        // target the compiler accepts is named, and the note says aliases are
        // targets too.
        let [Note::Warning(message)] = &notes[..] else {
            panic!("{notes:?}");
        };
        for name in cagara_sql::DIALECT_NAMES {
            assert!(
                message.contains(name),
                "the warning lists `{name}`: {message}"
            );
        }
        assert!(
            message.contains("alias"),
            "the warning mentions aliases: {message}"
        );
    }

    /// A broken manifest does not take the session down.
    #[test]
    fn a_broken_manifest_is_a_warning_and_ansi() {
        let dir = tempfile::tempdir().expect("temp dir");
        manifest(dir.path(), "[defaults]\ndialect = \"nope\"\n");
        let (dialect, notes) = resolve_start_dialect(None, dir.path());
        assert_eq!(dialect, Dialect::Ansi);
        assert!(
            matches!(&notes[..], [Note::Warning(message)] if message.contains("unknown dialect")),
            "{notes:?}"
        );
    }
}
