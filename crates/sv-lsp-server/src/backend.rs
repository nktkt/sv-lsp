//! tower-lsp backend.

use crate::conv::{lsp_symbol_kind, range_for, symbol_range};
use crate::workspace::discover_sources;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use sv_syntax::{
    Symbol, SymbolKind, collect_include_paths, collect_symbols, collect_syntax_diagnostics,
};
use tower_lsp::jsonrpc::Result as JsonResult;
use tower_lsp::lsp_types::*;
use tower_lsp::{Client, LanguageServer};

pub struct Backend {
    client: Client,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    /// Documents the editor currently has open. These are authoritative —
    /// `did_change` updates land here first.
    open: HashMap<Url, Doc>,
    /// Documents discovered on disk during workspace scan. May be replaced by
    /// an `open` entry if the user opens the file later.
    workspace: HashMap<Url, Doc>,
}

#[derive(Default, Clone)]
struct Doc {
    text: String,
    #[allow(dead_code)]
    version: i32,
    symbols: Vec<Symbol>,
}

impl State {
    fn doc(&self, uri: &Url) -> Option<&Doc> {
        self.open.get(uri).or_else(|| self.workspace.get(uri))
    }

    fn iter_docs(&self) -> impl Iterator<Item = (&Url, &Doc)> {
        // open shadows workspace: yield open first, then workspace entries
        // that are not also open.
        self.open.iter().chain(
            self.workspace
                .iter()
                .filter(move |(u, _)| !self.open.contains_key(u)),
        )
    }
}

impl Backend {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            state: Arc::new(Mutex::new(State::default())),
        }
    }

    fn store_open(&self, uri: Url, text: String, version: i32) {
        let symbols = collect_symbols(&text);
        let includes = collect_include_paths(&text);
        let owner_uri = uri.clone();
        {
            let mut state = self.state.lock().unwrap();
            state.open.insert(
                uri,
                Doc {
                    text,
                    version,
                    symbols,
                },
            );
        }
        Self::resolve_includes(&self.state, &owner_uri, &includes);
    }

    /// Resolve each include against the directory containing `owner_uri`.
    /// Newly discovered files are added to the workspace map so cross-file
    /// definition jumps work without a full workspace scan.
    fn resolve_includes(
        state: &Arc<Mutex<State>>,
        owner_uri: &Url,
        includes: &[String],
    ) {
        if includes.is_empty() {
            return;
        }
        let Ok(owner_path) = owner_uri.to_file_path() else {
            return;
        };
        let Some(owner_dir) = owner_path.parent() else {
            return;
        };
        for inc in includes {
            let candidate = owner_dir.join(inc);
            let Ok(canonical) = candidate.canonicalize() else {
                continue;
            };
            let Ok(uri) = Url::from_file_path(&canonical) else {
                continue;
            };
            let already = {
                let s = state.lock().unwrap();
                s.workspace.contains_key(&uri) || s.open.contains_key(&uri)
            };
            if already {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&canonical) else {
                continue;
            };
            let symbols = collect_symbols(&text);
            state.lock().unwrap().workspace.insert(
                uri,
                Doc {
                    text,
                    version: 0,
                    symbols,
                },
            );
        }
    }

    fn close_open(&self, uri: &Url) {
        self.state.lock().unwrap().open.remove(uri);
    }

    async fn scan_workspace_into(client: Client, state: Arc<Mutex<State>>, root: PathBuf) {
        let files = tokio::task::spawn_blocking(move || discover_sources(&root))
            .await
            .unwrap_or_default();

        let mut count = 0usize;
        for path in files {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(uri) = Url::from_file_path(&path) else {
                continue;
            };
            let symbols = collect_symbols(&text);
            state.lock().unwrap().workspace.insert(
                uri,
                Doc {
                    text,
                    version: 0,
                    symbols,
                },
            );
            count += 1;
        }
        client
            .log_message(
                MessageType::INFO,
                format!("workspace scan complete: {count} files"),
            )
            .await;
    }

    async fn publish_syntax_diagnostics(&self, uri: &Url, version: i32) {
        let text = match self.state.lock().unwrap().doc(uri) {
            Some(d) => d.text.clone(),
            None => return,
        };
        let diags = collect_syntax_diagnostics(&text)
            .into_iter()
            .map(|d| Diagnostic {
                range: range_for(&text, d.start_byte, d.end_byte),
                severity: Some(DiagnosticSeverity::ERROR),
                source: Some("sv-lsp/syntax".into()),
                message: d.message,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        self.client
            .publish_diagnostics(uri.clone(), diags, Some(version))
            .await;
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for Backend {
    async fn initialize(&self, params: InitializeParams) -> JsonResult<InitializeResult> {
        // Pick a workspace root. workspace_folders supersedes deprecated
        // root_uri / root_path. Best-effort: take the first folder.
        #[allow(deprecated)]
        let root_path: Option<PathBuf> = params
            .workspace_folders
            .as_ref()
            .and_then(|folders| folders.first().cloned())
            .and_then(|f| f.uri.to_file_path().ok())
            .or_else(|| {
                params
                    .root_uri
                    .as_ref()
                    .and_then(|u| u.to_file_path().ok())
            })
            .or_else(|| params.root_path.clone().map(PathBuf::from));

        if let Some(root) = root_path.clone() {
            // Spawn the scan in the background so initialize returns fast.
            let client = self.client.clone();
            let state = self.state.clone();
            tokio::spawn(async move {
                Self::scan_workspace_into(client, state, root).await;
            });
        }

        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                definition_provider: Some(OneOf::Left(true)),
                references_provider: Some(OneOf::Left(true)),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                document_symbol_provider: Some(OneOf::Left(true)),
                workspace_symbol_provider: Some(OneOf::Left(true)),
                rename_provider: Some(OneOf::Left(true)),
                completion_provider: Some(CompletionOptions {
                    trigger_characters: Some(vec![".".into(), ":".into(), "`".into()]),
                    resolve_provider: Some(false),
                    ..Default::default()
                }),
                ..Default::default()
            },
            server_info: Some(ServerInfo {
                name: "sv-lsp".into(),
                version: Some(env!("CARGO_PKG_VERSION").into()),
            }),
            ..Default::default()
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        self.client
            .log_message(MessageType::INFO, "sv-lsp initialized")
            .await;
    }

    async fn shutdown(&self) -> JsonResult<()> {
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let uri = params.text_document.uri.clone();
        let version = params.text_document.version;
        self.store_open(uri.clone(), params.text_document.text, version);
        self.publish_syntax_diagnostics(&uri, version).await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri.clone();
        let version = params.text_document.version;
        if let Some(change) = params.content_changes.into_iter().last() {
            self.store_open(uri.clone(), change.text, version);
        }
        self.publish_syntax_diagnostics(&uri, version).await;
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        self.close_open(&params.text_document.uri);
        self.client
            .publish_diagnostics(params.text_document.uri, Vec::new(), None)
            .await;
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> JsonResult<Option<GotoDefinitionResponse>> {
        let pos = params.text_document_position_params.position;
        let uri = params.text_document_position_params.text_document.uri;

        let state = self.state.lock().unwrap();
        let Some(doc) = state.doc(&uri) else {
            return Ok(None);
        };
        let Some(offset) = position_to_offset(&doc.text, pos) else {
            return Ok(None);
        };
        let Some(word) = identifier_at(&doc.text, offset) else {
            return Ok(None);
        };

        // 1) Package-qualified `pkg::name`: prefer matches inside `pkg`.
        if let Some(qual) = qualifier_before(&doc.text, offset) {
            let mut hits = Vec::new();
            for (other_uri, other_doc) in state.iter_docs() {
                for sym in &other_doc.symbols {
                    if sym.name != word {
                        continue;
                    }
                    let in_pkg = sym
                        .container
                        .as_deref()
                        .map(|c| c == qual || c.starts_with(&format!("{qual}::")))
                        .unwrap_or(false);
                    if in_pkg {
                        hits.push(Location {
                            uri: other_uri.clone(),
                            range: range_for(
                                &other_doc.text,
                                sym.name_offset,
                                sym.name_offset + sym.name_len,
                            ),
                        });
                    }
                }
            }
            if !hits.is_empty() {
                return Ok(Some(if hits.len() == 1 {
                    GotoDefinitionResponse::Scalar(hits.into_iter().next().unwrap())
                } else {
                    GotoDefinitionResponse::Array(hits)
                }));
            }
            // Fallthrough: no symbol in pkg, drop to unqualified search.
        }

        // 2) Same-file definition wins.
        if let Some(sym) = doc.symbols.iter().find(|s| s.name == word) {
            return Ok(Some(GotoDefinitionResponse::Scalar(Location {
                uri: uri.clone(),
                range: range_for(&doc.text, sym.name_offset, sym.name_offset + sym.name_len),
            })));
        }

        // 3) Cross-file: collect every match across workspace + open docs.
        let mut hits = Vec::new();
        for (other_uri, other_doc) in state.iter_docs() {
            for sym in &other_doc.symbols {
                if sym.name == word {
                    hits.push(Location {
                        uri: other_uri.clone(),
                        range: range_for(
                            &other_doc.text,
                            sym.name_offset,
                            sym.name_offset + sym.name_len,
                        ),
                    });
                }
            }
        }
        if hits.is_empty() {
            Ok(None)
        } else {
            Ok(Some(GotoDefinitionResponse::Array(hits)))
        }
    }

    async fn references(&self, params: ReferenceParams) -> JsonResult<Option<Vec<Location>>> {
        let pos = params.text_document_position.position;
        let uri = params.text_document_position.text_document.uri;
        let include_decl = params.context.include_declaration;

        let state = self.state.lock().unwrap();
        let Some(doc) = state.doc(&uri) else {
            return Ok(None);
        };
        let Some(offset) = position_to_offset(&doc.text, pos) else {
            return Ok(None);
        };
        let Some(word) = identifier_at(&doc.text, offset) else {
            return Ok(None);
        };

        let mut out = Vec::new();
        for (other_uri, other_doc) in state.iter_docs() {
            // Whether this hit is a declaration is determined by checking if
            // it overlaps any of the doc's symbol identifier ranges.
            let decl_ranges: Vec<(usize, usize)> = other_doc
                .symbols
                .iter()
                .filter(|s| s.name == word)
                .map(|s| (s.name_offset, s.name_offset + s.name_len))
                .collect();

            for occ in find_identifier_occurrences(&other_doc.text, &word) {
                let is_decl = decl_ranges
                    .iter()
                    .any(|(s, e)| *s == occ.start && *e == occ.end);
                if is_decl && !include_decl {
                    continue;
                }
                out.push(Location {
                    uri: other_uri.clone(),
                    range: range_for(&other_doc.text, occ.start, occ.end),
                });
            }
        }
        Ok(Some(out))
    }

    async fn hover(&self, params: HoverParams) -> JsonResult<Option<Hover>> {
        let pos = params.text_document_position_params.position;
        let uri = params.text_document_position_params.text_document.uri;

        let state = self.state.lock().unwrap();
        let Some(doc) = state.doc(&uri) else {
            return Ok(None);
        };
        let Some(offset) = position_to_offset(&doc.text, pos) else {
            return Ok(None);
        };
        let Some(word) = identifier_at(&doc.text, offset) else {
            return Ok(None);
        };

        // Find best-effort definition: prefer same file.
        let (def_doc, def_sym) = match doc.symbols.iter().find(|s| s.name == word) {
            Some(s) => (doc, s),
            None => {
                let mut found = None;
                for (_uri, other_doc) in state.iter_docs() {
                    if let Some(s) = other_doc.symbols.iter().find(|s| s.name == word) {
                        found = Some((other_doc, s));
                        break;
                    }
                }
                match found {
                    Some(p) => p,
                    None => return Ok(None),
                }
            }
        };

        let kind_str = match def_sym.kind {
            SymbolKind::Module => "module",
            SymbolKind::Interface => "interface",
            SymbolKind::Package => "package",
            SymbolKind::Class => "class",
            SymbolKind::Function => "function",
            SymbolKind::Task => "task",
            SymbolKind::Typedef => "typedef",
            SymbolKind::Port => "port",
            SymbolKind::Parameter => "parameter",
            SymbolKind::Variable => "variable",
            SymbolKind::Net => "net",
        };
        let line = first_line_at(&def_doc.text, def_sym.name_offset);
        let md = format!("```systemverilog\n{line}\n```\n\n*{kind_str}* `{}`", def_sym.name);

        Ok(Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: md,
            }),
            range: None,
        }))
    }

    async fn rename(&self, params: RenameParams) -> JsonResult<Option<WorkspaceEdit>> {
        let pos = params.text_document_position.position;
        let uri = params.text_document_position.text_document.uri;
        let new_name = params.new_name;

        if !is_valid_sv_identifier(&new_name) {
            return Err(tower_lsp::jsonrpc::Error::invalid_params(format!(
                "'{new_name}' is not a valid SystemVerilog identifier"
            )));
        }

        let state = self.state.lock().unwrap();
        let Some(doc) = state.doc(&uri) else {
            return Ok(None);
        };
        let Some(offset) = position_to_offset(&doc.text, pos) else {
            return Ok(None);
        };
        let Some(word) = identifier_at(&doc.text, offset) else {
            return Ok(None);
        };

        let mut changes: HashMap<Url, Vec<TextEdit>> = HashMap::new();
        for (other_uri, other_doc) in state.iter_docs() {
            let occs = find_identifier_occurrences(&other_doc.text, &word);
            if occs.is_empty() {
                continue;
            }
            let edits = occs
                .into_iter()
                .map(|o| TextEdit {
                    range: range_for(&other_doc.text, o.start, o.end),
                    new_text: new_name.clone(),
                })
                .collect();
            changes.insert(other_uri.clone(), edits);
        }

        if changes.is_empty() {
            return Ok(None);
        }
        Ok(Some(WorkspaceEdit {
            changes: Some(changes),
            ..Default::default()
        }))
    }

    async fn completion(&self, params: CompletionParams) -> JsonResult<Option<CompletionResponse>> {
        let pos = params.text_document_position.position;
        let uri = params.text_document_position.text_document.uri;

        let state = self.state.lock().unwrap();
        let Some(doc) = state.doc(&uri) else {
            return Ok(None);
        };
        let prefix = identifier_prefix_before(&doc.text, position_to_offset(&doc.text, pos))
            .unwrap_or_default();
        let prefix_lc = prefix.to_lowercase();

        let mut items: Vec<CompletionItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for (_uri, other_doc) in state.iter_docs() {
            for sym in &other_doc.symbols {
                if !seen.insert((sym.name.clone(), sym.kind)) {
                    continue;
                }
                if !prefix_lc.is_empty() && !sym.name.to_lowercase().starts_with(&prefix_lc) {
                    continue;
                }
                items.push(CompletionItem {
                    label: sym.name.clone(),
                    kind: Some(completion_kind(sym.kind)),
                    detail: Some(format!("{:?}", sym.kind).to_lowercase()),
                    ..Default::default()
                });
            }
        }

        // Always offer the major SV keywords. They show up at the bottom of
        // the list because of insertion order, which matches user
        // expectations: my code first, then language vocabulary.
        for kw in SV_KEYWORDS {
            if !prefix_lc.is_empty() && !kw.to_lowercase().starts_with(&prefix_lc) {
                continue;
            }
            items.push(CompletionItem {
                label: (*kw).into(),
                kind: Some(CompletionItemKind::KEYWORD),
                ..Default::default()
            });
        }

        // Cap response size — VS Code stops being responsive past ~5k items.
        if items.len() > 1000 {
            items.truncate(1000);
        }

        Ok(Some(CompletionResponse::Array(items)))
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        for change in params.changes {
            let uri = change.uri.clone();
            match change.typ {
                FileChangeType::DELETED => {
                    self.state.lock().unwrap().workspace.remove(&uri);
                }
                FileChangeType::CREATED | FileChangeType::CHANGED => {
                    if let Ok(path) = uri.to_file_path() {
                        if let Ok(text) = std::fs::read_to_string(&path) {
                            let symbols = collect_symbols(&text);
                            self.state.lock().unwrap().workspace.insert(
                                uri,
                                Doc {
                                    text,
                                    version: 0,
                                    symbols,
                                },
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    async fn document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> JsonResult<Option<DocumentSymbolResponse>> {
        let uri = params.text_document.uri;
        let state = self.state.lock().unwrap();
        let symbols = match state.doc(&uri) {
            Some(doc) => doc
                .symbols
                .iter()
                .map(|s| {
                    let r = symbol_range(&doc.text, s);
                    #[allow(deprecated)]
                    SymbolInformation {
                        name: s.name.clone(),
                        kind: lsp_symbol_kind(s.kind),
                        tags: None,
                        deprecated: None,
                        location: Location {
                            uri: uri.clone(),
                            range: r,
                        },
                        container_name: s.container.clone(),
                    }
                })
                .collect::<Vec<_>>(),
            None => Vec::new(),
        };
        Ok(Some(DocumentSymbolResponse::Flat(symbols)))
    }

    async fn symbol(
        &self,
        params: WorkspaceSymbolParams,
    ) -> JsonResult<Option<Vec<SymbolInformation>>> {
        let needle = params.query.to_lowercase();
        let state = self.state.lock().unwrap();
        let mut out = Vec::new();
        for (uri, doc) in state.iter_docs() {
            for s in &doc.symbols {
                if needle.is_empty() || s.name.to_lowercase().contains(&needle) {
                    let r = symbol_range(&doc.text, s);
                    #[allow(deprecated)]
                    out.push(SymbolInformation {
                        name: s.name.clone(),
                        kind: lsp_symbol_kind(s.kind),
                        tags: None,
                        deprecated: None,
                        location: Location {
                            uri: uri.clone(),
                            range: r,
                        },
                        container_name: s.container.clone(),
                    });
                }
            }
        }
        Ok(Some(out))
    }
}

fn position_to_offset(text: &str, pos: Position) -> Option<usize> {
    let mut line = 0u32;
    let mut col = 0u32;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if line == pos.line && col == pos.character {
            return Some(i);
        }
        match bytes[i] {
            b'\n' => {
                if line == pos.line {
                    return Some(i);
                }
                line += 1;
                col = 0;
                i += 1;
            }
            b'\r' => {
                if line == pos.line {
                    return Some(i);
                }
                line += 1;
                col = 0;
                i += 1;
                if i < bytes.len() && bytes[i] == b'\n' {
                    i += 1;
                }
            }
            c if c < 0x80 => {
                col += 1;
                i += 1;
            }
            _ => {
                let len = match bytes[i] {
                    b if b < 0xC0 => 1,
                    b if b < 0xE0 => 2,
                    b if b < 0xF0 => 3,
                    _ => 4,
                };
                let end = (i + len).min(bytes.len());
                let chunk = std::str::from_utf8(&bytes[i..end]).ok()?;
                if let Some(ch) = chunk.chars().next() {
                    col += ch.len_utf16() as u32;
                }
                i = end;
            }
        }
        if line == pos.line && col == pos.character {
            return Some(i);
        }
    }
    if line == pos.line {
        Some(bytes.len())
    } else {
        None
    }
}

fn identifier_at(text: &str, offset: usize) -> Option<String> {
    let bytes = text.as_bytes();
    if offset > bytes.len() {
        return None;
    }
    let mut start = offset;
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = offset;
    while end < bytes.len() && is_ident_byte(bytes[end]) {
        end += 1;
    }
    if start == end {
        None
    } else {
        Some(text[start..end].to_string())
    }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

#[derive(Debug, Clone, Copy)]
struct Occurrence {
    start: usize,
    end: usize,
}

/// Find every byte-range where `needle` appears as a whole identifier in
/// `text`, skipping comments and string literals.
fn find_identifier_occurrences(text: &str, needle: &str) -> Vec<Occurrence> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return out;
    }
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                i = (i + 1).min(bytes.len());
            }
            c if is_ident_byte(c) => {
                let start = i;
                while i < bytes.len() && is_ident_byte(bytes[i]) {
                    i += 1;
                }
                let token = &bytes[start..i];
                if token == n {
                    out.push(Occurrence { start, end: i });
                }
            }
            _ => i += 1,
        }
    }
    out
}

/// If the identifier at `offset` is preceded by `qualifier::`, return the
/// qualifier. Used to disambiguate `pkg_a::T` from `pkg_b::T`.
fn qualifier_before(text: &str, offset: usize) -> Option<String> {
    let bytes = text.as_bytes();
    if offset > bytes.len() {
        return None;
    }
    let mut p = offset;
    // Walk back over the current identifier first.
    while p > 0 && is_ident_byte(bytes[p - 1]) {
        p -= 1;
    }
    // Expect `::` immediately before.
    if p < 2 || bytes[p - 1] != b':' || bytes[p - 2] != b':' {
        return None;
    }
    let mut q = p - 2;
    let qual_end = q;
    while q > 0 && is_ident_byte(bytes[q - 1]) {
        q -= 1;
    }
    if q == qual_end {
        return None;
    }
    Some(text[q..qual_end].to_string())
}

/// Return the identifier-prefix immediately to the left of `offset`. Used by
/// completion. Returns `None` when there is no identifier-shaped text there
/// (e.g. user is at column 0 or after whitespace).
fn identifier_prefix_before(text: &str, offset: Option<usize>) -> Option<String> {
    let offset = offset?;
    let bytes = text.as_bytes();
    let limit = offset.min(bytes.len());
    let mut start = limit;
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    if start == limit {
        None
    } else {
        Some(text[start..limit].to_string())
    }
}

fn is_valid_sv_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    match bytes.next() {
        None => return false,
        Some(b) if !b.is_ascii_alphabetic() && b != b'_' => return false,
        _ => {}
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
}

fn completion_kind(k: SymbolKind) -> CompletionItemKind {
    match k {
        SymbolKind::Module => CompletionItemKind::CLASS,
        SymbolKind::Interface => CompletionItemKind::INTERFACE,
        SymbolKind::Package => CompletionItemKind::MODULE,
        SymbolKind::Class => CompletionItemKind::CLASS,
        SymbolKind::Function => CompletionItemKind::FUNCTION,
        SymbolKind::Task => CompletionItemKind::METHOD,
        SymbolKind::Typedef => CompletionItemKind::TYPE_PARAMETER,
        SymbolKind::Port => CompletionItemKind::PROPERTY,
        SymbolKind::Parameter => CompletionItemKind::CONSTANT,
        SymbolKind::Variable | SymbolKind::Net => CompletionItemKind::VARIABLE,
    }
}

const SV_KEYWORDS: &[&str] = &[
    "always", "always_comb", "always_ff", "always_latch", "and", "assert",
    "assign", "assume", "automatic", "begin", "bind", "break", "case",
    "casex", "casez", "class", "clocking", "config", "const", "continue",
    "cover", "covergroup", "default", "defparam", "do", "edge", "else", "end",
    "endcase", "endclass", "endconfig", "endfunction", "endgenerate",
    "endinterface", "endmodule", "endpackage", "endprimitive", "endprogram",
    "endproperty", "endsequence", "endtask", "enum", "extends", "extern",
    "final", "for", "force", "forever", "fork", "forkjoin", "function",
    "generate", "genvar", "if", "iff", "ifnone", "ignore_bins", "import",
    "inout", "input", "inside", "interface", "join", "join_any", "join_none",
    "local", "localparam", "logic", "modport", "module", "negedge", "new",
    "noshowcancelled", "null", "or", "output", "package", "packed",
    "parameter", "posedge", "primitive", "priority", "program", "property",
    "protected", "pure", "rand", "randc", "randcase", "randomize", "real",
    "realtime", "ref", "reg", "release", "repeat", "return", "shortint",
    "shortreal", "showcancelled", "signed", "static", "string", "struct",
    "super", "supply0", "supply1", "table", "tagged", "task", "this", "time",
    "timeprecision", "timeunit", "tri", "tri0", "tri1", "triand", "trior",
    "trireg", "type", "typedef", "union", "unique", "unique0", "unsigned",
    "use", "uwire", "var", "vectored", "virtual", "void", "wait",
    "wait_order", "wand", "weak", "weak0", "weak1", "while", "wildcard",
    "wire", "with", "within", "wor", "xnor", "xor",
];

fn first_line_at(text: &str, offset: usize) -> &str {
    let bytes = text.as_bytes();
    let limit = offset.min(bytes.len());
    let mut start = limit;
    while start > 0 && bytes[start - 1] != b'\n' {
        start -= 1;
    }
    let mut end = limit;
    while end < bytes.len() && bytes[end] != b'\n' && bytes[end] != b'\r' {
        end += 1;
    }
    text.get(start..end).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifier_at_finds_word() {
        let s = "module top;\n  wire foo_bar;\nendmodule";
        let off = s.find("foo_bar").unwrap() + 2;
        assert_eq!(identifier_at(s, off).as_deref(), Some("foo_bar"));
    }

    #[test]
    fn occurrences_skip_comments_and_strings() {
        let src = r#"
            // module foo
            module foo;
                /* foo in block comment */
                initial $display("foo in string");
                wire foo;
                wire bar = foo + 1;
            endmodule
        "#;
        let occs = find_identifier_occurrences(src, "foo");
        // Should match: declaration, wire foo, foo+1 = 3
        assert_eq!(occs.len(), 3, "expected 3 hits, got {:?}", occs);
    }

    #[test]
    fn first_line_extracts_line() {
        let src = "module foo;\nendmodule\n";
        let off = src.find("foo").unwrap();
        assert_eq!(first_line_at(src, off), "module foo;");
    }
}
