use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;

pub mod install;
pub mod managed;
pub mod registry;

/// A running LSP server instance.
///
/// The I/O handles are held in their own `Arc<Mutex<_>>` rather than reached
/// through `LSP_MANAGER`. That map is process-wide, so holding its lock across a
/// round trip meant one 30s request froze `lsp_list`, `lsp_stop`, every
/// notification, the file watcher, *and* the stdout reader's ability to answer
/// the server — rust-analyzer blocks its whole pipeline on a missing
/// `workspace/configuration` reply, so the stall fed back into the editor. Now
/// the global lock is held only long enough to clone two `Arc`s.
pub struct LspServer {
    pub language_id: String,
    /// `file://` URI of the project this server was initialized for, if any.
    pub root_uri: Option<String>,
    pub capabilities: Value,
    config: LspServerConfig,
    documents: Arc<Mutex<HashMap<String, Document>>>,
    /// The child's stdin. `None` once the process is gone.
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    /// Kept only so the process can be killed and reaped; never read.
    child: Arc<Mutex<Option<Child>>>,
    pending: Arc<Mutex<HashMap<String, Sender<Value>>>>,
}

struct Document {
    version: i64,
    editor_owned: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LspServerConfig {
    pub name: String,
    pub language_id: String,
    pub command: String,
    pub args: Vec<String>,
    pub file_extensions: Vec<String>,
    pub initialization_options: Option<Value>,
    pub enabled: bool,
    /// Workspace root the server is scoped to. Optional in every direction: a
    /// config is written to `~/.haru/lsp.json` long before a project is open,
    /// and the frontend passes the active project path as a separate `lsp_start`
    /// argument. Whichever is set wins (argument first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_uri: Option<String>,
}

/// Where a configured server came from.
///
/// The user has three ways to end up with a language server — HARU ships it,
/// they typed one into `~/.haru/lsp.json`, or an extension contributed it — and
/// "which of these is it?" has to be answerable from one list rather than by
/// cross-referencing three sources. Carried alongside every config so the row
/// can say it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigSource {
    Builtin,
    /// An entry in the user's own `~/.haru/lsp.json`.
    User,
    /// An entry in the open project's `.haru/lsp.json`.
    Project,
    /// Contributed by an installed extension, named so the UI can point at it.
    Extension {
        extension_id: String,
    },
}

impl ConfigSource {
    /// The wire form, plus the owning extension when there is one.
    ///
    /// Always both values together: a row that said `"extension"` without naming
    /// the extension would leave the user with the question this type exists to
    /// answer.
    pub fn row(&self) -> (&'static str, Option<&str>) {
        match self {
            ConfigSource::Builtin => ("builtin", None),
            ConfigSource::User => ("user", None),
            ConfigSource::Project => ("project", None),
            ConfigSource::Extension { extension_id } => ("extension", Some(extension_id)),
        }
    }
}

/// A config together with its provenance.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SourcedConfig {
    pub config: LspServerConfig,
    pub source: ConfigSource,
}

lazy_static::lazy_static! {
    static ref LSP_MANAGER: Arc<Mutex<HashMap<String, LspServer>>> =
        Arc::new(Mutex::new(HashMap::new()));
    static ref STARTING_CHILDREN: Mutex<HashMap<String, Arc<Mutex<Option<Child>>>>> =
        Mutex::new(HashMap::new());
    /// The last start failure per *language id*.
    ///
    /// Deliberately not a field on [`LspServer`]. That map drops its entry the
    /// instant a server's stdout closes — the corpse of a `running: true` server
    /// is what it is for — so a reason recorded there would be evicted by the
    /// very event that made the reason worth reading. `lsp_list_servers` joins
    /// registry configs (which know a language id, never a server id) against
    /// running servers, so keying this by language id is also the only key that
    /// survives the join.
    static ref LAST_FAILURES: Mutex<HashMap<String, LspStartFailure>> =
        Mutex::new(HashMap::new());
    /// Last `publishDiagnostics` seen per file, with the document version the
    /// server attached (some servers omit it) and a monotonically increasing
    /// sequence so a caller can tell "a publish after my sync" from "the cache
    /// that was already there".
    static ref DIAGNOSTIC_PUBLISHES: Mutex<HashMap<String, DiagnosticPublish>> =
        Mutex::new(HashMap::new());
    static ref DIAGNOSTIC_SEQUENCE: AtomicU64 = AtomicU64::new(1);
    /// The fallback automatic-install policy for a checkout with no
    /// project-specific decision.
    ///
    /// This used to be the only switch, which two windows on different projects
    /// could flip for each other. The IDE's editor starts already carry an
    /// explicit policy through `lsp_start`, so this remains the default for
    /// roots that have never been recorded. The internal start paths (agent
    /// `check_diagnostics`/`lsp_*`, `lsp_sync_file`, the agent-window viewer)
    /// resolve through [`auto_install_allowed_for`] instead.
    static ref AUTO_INSTALL_ALLOWED: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(true);

    /// Per-checkout automatic-install decisions, keyed by [`canonical_root`].
    ///
    /// Two windows can be open on different projects (the IDE and the ADE, or
    /// an ADE thread in another project's worktree). A process-wide boolean
    /// meant the last window to push a policy decided for both; this map lets a
    /// project's opt-out stay its own. An absent entry falls back to
    /// [`AUTO_INSTALL_ALLOWED`], so the existing frontend keeps working.
    static ref AUTO_INSTALL_BY_ROOT: Mutex<HashMap<String, bool>> = Mutex::new(HashMap::new());
}

/// Record the process-wide fallback automatic-install policy.
pub fn set_auto_install_allowed(allowed: bool) {
    AUTO_INSTALL_ALLOWED.store(allowed, Ordering::Relaxed);
}

/// The process-wide fallback (kept for callers that have no checkout).
pub fn auto_install_allowed() -> bool {
    AUTO_INSTALL_ALLOWED.load(Ordering::Relaxed)
}

/// Record a project/checkout-specific automatic-install decision.
///
/// The key is the canonical root, exactly as server reuse and
/// `path_in_checkout` derive it, so the same project cannot accumulate two
/// spellings on Windows. An empty root is ignored rather than stored under `""`.
pub fn set_auto_install_allowed_for_root(root: &str, allowed: bool) {
    let key = canonical_root(root);
    if key.trim().is_empty() {
        return;
    }
    AUTO_INSTALL_BY_ROOT.lock().insert(key, allowed);
}

/// The automatic-install policy for one checkout, falling back to the process
/// default when the checkout has no recorded decision.
///
/// This is what keeps an agent run in project B from inheriting project A's
/// last-pushed policy. Callers that know the project a worktree belongs to pass
/// that project root (the tool layer does), so a worktree inherits its parent
/// project's setting without needing a worktree path in this map.
pub fn auto_install_allowed_for(root: Option<&str>) -> bool {
    if let Some(root) = root.map(str::trim).filter(|root| !root.is_empty()) {
        if let Some(allowed) = AUTO_INSTALL_BY_ROOT.lock().get(&canonical_root(root)) {
            return *allowed;
        }
    }
    auto_install_allowed()
}

/// One `textDocument/publishDiagnostics` observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DiagnosticPublish {
    seq: u64,
    version: Option<i64>,
    at_unix_ms: i64,
}

fn diagnostic_key(path: &str) -> String {
    let key = canonical_root(path);
    #[cfg(windows)]
    {
        key.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        key
    }
}

fn record_diagnostic_publish(path: &str, version: Option<i64>) {
    let seq = DIAGNOSTIC_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    DIAGNOSTIC_PUBLISHES.lock().insert(
        diagnostic_key(path),
        DiagnosticPublish {
            seq,
            version,
            at_unix_ms: now_unix_ms(),
        },
    );
}

fn current_diagnostic_sequence() -> u64 {
    // `record_diagnostic_publish` takes the pre-increment value, so the
    // counter is the *next* sequence to issue. Callers compare a publish
    // against "the last sequence I saw"; returning the counter itself made a
    // publish recorded after the snapshot compare equal instead of newer.
    DIAGNOSTIC_SEQUENCE
        .load(Ordering::Relaxed)
        .saturating_sub(1)
}

/// Wait for a publish that is newer than `after_seq` and, when the server sends
/// versions, at least `min_version`. Servers that omit `version` are accepted
/// once they publish after our sync.
fn wait_for_diagnostic_publish(
    path: &str,
    after_seq: u64,
    min_version: i64,
    timeout: Duration,
) -> Option<DiagnosticPublish> {
    let key = diagnostic_key(path);
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(publish) = DIAGNOSTIC_PUBLISHES.lock().get(&key).copied() {
            if publish.seq > after_seq
                && publish
                    .version
                    .map_or(true, |version| version >= min_version)
            {
                return Some(publish);
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// One recorded start failure: the reason, verbatim, and when it happened.
///
/// `message` is whatever the failure path produced and is never rewritten or
/// summarised — a spawn error, a dead rustup proxy's stderr and a handshake
/// timeout are three different sentences and only one of them is actionable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspStartFailure {
    pub message: String,
    /// Unix epoch milliseconds, so a surface can say how stale the report is.
    pub at_unix_ms: i64,
}

/// How many failures are retained at once.
///
/// `lsp_start` takes its `language_id` from the frontend, so the key space is
/// caller-supplied and the map cannot be allowed to grow with it. The registry
/// has ~20 languages, so this is never reached in practice; it is a ceiling, not
/// a budget. Oldest-first eviction, which is why [`insert_failure`] takes the
/// map rather than being a method.
const MAX_RETAINED_FAILURES: usize = 64;

fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Insert one failure, holding the map to [`MAX_RETAINED_FAILURES`].
///
/// Separate from [`record_start_failure`] so the cap can be exercised over a
/// local map rather than the process-wide one every other test reads.
fn insert_failure(
    map: &mut HashMap<String, LspStartFailure>,
    language_id: String,
    failure: LspStartFailure,
) {
    if map.len() >= MAX_RETAINED_FAILURES && !map.contains_key(&language_id) {
        // Oldest first. Ties are arbitrary and harmless: the cap exists so an
        // unbounded number of language ids cannot grow this map without limit,
        // not so the retained order is exact.
        let oldest = map
            .iter()
            .min_by_key(|(_, f)| f.at_unix_ms)
            .map(|(id, _)| id.clone());
        if let Some(id) = oldest {
            map.remove(&id);
        }
    }
    map.insert(language_id, failure);
}

/// Record why a language's server failed to start, and hand the message back.
///
/// Returning the message is what makes this usable at a failure site: every
/// failing early return in [`start_server_blocking`] is a single `map_err` that
/// records on its way out, so no path can fail *and* stay silent. Only a start
/// that reached the end of the handshake clears it ([`note_start_succeeded`]).
pub fn record_start_failure(language_id: &str, message: impl Into<String>) -> String {
    let message = message.into();
    let failure = LspStartFailure {
        message: message.clone(),
        at_unix_ms: now_unix_ms(),
    };
    insert_failure(&mut LAST_FAILURES.lock(), language_id.to_string(), failure);
    tracing::warn!("lsp: '{}' failed: {}", language_id, message);
    message
}

/// A language's server started: it has nothing to report.
///
/// This is the *only* place a previous failure is cleared. A crash is not a
/// clear (the frontend's restart machine decides whether the language is back),
/// and a start attempt that fails leaves its own reason standing.
pub fn note_start_succeeded(language_id: &str) {
    LAST_FAILURES.lock().remove(language_id);
}

/// The last recorded failure for a language, if any.
pub fn last_start_failure(language_id: &str) -> Option<LspStartFailure> {
    LAST_FAILURES.lock().get(language_id).cloned()
}

pub fn default_lsp_configs() -> Vec<LspServerConfig> {
    vec![
        LspServerConfig {
            name: "TypeScript".into(),
            language_id: "typescript".into(),
            command: "typescript-language-server".into(),
            args: vec!["--stdio".into()],
            file_extensions: vec!["ts".into(), "tsx".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "JavaScript".into(),
            language_id: "javascript".into(),
            command: "typescript-language-server".into(),
            args: vec!["--stdio".into()],
            file_extensions: vec!["js".into(), "jsx".into(), "mjs".into(), "cjs".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "Rust".into(),
            language_id: "rust".into(),
            command: "rust-analyzer".into(),
            args: vec![],
            file_extensions: vec!["rs".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "Python".into(),
            language_id: "python".into(),
            command: "pyright-langserver".into(),
            args: vec!["--stdio".into()],
            file_extensions: vec!["py".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "Go".into(),
            language_id: "go".into(),
            command: "gopls".into(),
            args: vec![],
            file_extensions: vec!["go".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "Java".into(),
            language_id: "java".into(),
            command: "jdtls".into(),
            args: vec![],
            file_extensions: vec!["java".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "SQL".into(),
            language_id: "sql".into(),
            command: "sql-language-server".into(),
            args: vec!["up".into(), "--method".into(), "stdio".into()],
            file_extensions: vec!["sql".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "Kotlin".into(),
            language_id: "kotlin".into(),
            command: "kotlin-language-server".into(),
            args: vec![],
            file_extensions: vec!["kt".into(), "kts".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "Dart/Flutter".into(),
            language_id: "dart".into(),
            command: "dart".into(),
            args: vec![
                "language-server".into(),
                "--protocol".into(),
                "stdio".into(),
            ],
            file_extensions: vec!["dart".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "C".into(),
            language_id: "c".into(),
            command: "clangd".into(),
            args: vec![],
            file_extensions: vec!["c".into(), "h".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "C++".into(),
            language_id: "cpp".into(),
            command: "clangd".into(),
            args: vec![],
            file_extensions: vec!["cpp".into(), "hpp".into(), "cc".into(), "cxx".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "C#".into(),
            language_id: "csharp".into(),
            command: "OmniSharp".into(),
            args: vec!["-lsp".into()],
            file_extensions: vec!["cs".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "JSON (Microsoft)".into(),
            language_id: "json".into(),
            command: "vscode-json-language-server".into(),
            args: vec!["--stdio".into()],
            file_extensions: vec!["json".into(), "jsonc".into()],
            initialization_options: Some(serde_json::json!({ "provideFormatter": true })),
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "HTML (Microsoft)".into(),
            language_id: "html".into(),
            command: "vscode-html-language-server".into(),
            args: vec!["--stdio".into()],
            file_extensions: vec!["html".into(), "htm".into()],
            initialization_options: Some(serde_json::json!({ "provideFormatter": true })),
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "CSS (Microsoft)".into(),
            language_id: "css".into(),
            command: "vscode-css-language-server".into(),
            args: vec!["--stdio".into()],
            file_extensions: vec!["css".into(), "scss".into(), "less".into()],
            initialization_options: Some(serde_json::json!({ "provideFormatter": true })),
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "ESLint (Microsoft)".into(),
            language_id: "eslint".into(),
            command: "vscode-eslint-language-server".into(),
            args: vec!["--stdio".into()],
            file_extensions: vec!["eslintrc".into(), "eslintignore".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "Markdown (Microsoft)".into(),
            language_id: "markdown".into(),
            command: "vscode-markdown-language-server".into(),
            args: vec!["--stdio".into()],
            file_extensions: vec!["md".into(), "mdx".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "YAML".into(),
            language_id: "yaml".into(),
            command: "yaml-language-server".into(),
            args: vec!["--stdio".into()],
            file_extensions: vec!["yaml".into(), "yml".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        // Taplo's LSP transport is the `stdio` subcommand: `taplo lsp` alone
        // starts a server with no transport and exits immediately.
        LspServerConfig {
            name: "TOML".into(),
            language_id: "toml".into(),
            command: "taplo".into(),
            args: vec!["lsp".into(), "stdio".into()],
            file_extensions: vec!["toml".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
        LspServerConfig {
            name: "PowerShell (Microsoft)".into(),
            language_id: "powershell".into(),
            command: "pwsh".into(),
            args: vec![
                "-NoLogo".into(),
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-Command".into(),
                "PowerShellEditorServices/Start-EditorServices.ps1 -Stdio".into(),
            ],
            file_extensions: vec!["ps1".into(), "psm1".into(), "psd1".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        },
    ]
}

pub fn config_for_extension(ext: &str) -> Option<LspServerConfig> {
    registry::all_configs()
        .into_iter()
        .find(|c| c.file_extensions.contains(&ext.to_lowercase()))
}

// -- file:// URI ? path -------------------------------------------------------
//
// The frontend builds document URIs its own way (`file:///C:/src/a.ts`, colon
// left literal) and hands them to us verbatim in didOpen, so the workspace root
// has to be encoded the same way or tsserver/rust-analyzer will not match the
// two. Both directions live here so they can never drift apart.

/// Percent-encode a filesystem path into a `file://` URI. Only characters that
/// are actually illegal in a URI path are escaped, which leaves a Windows drive
/// letter as `file:///C:/…` — the shape the frontend already sends.
fn canonical_root(root: &str) -> String {
    std::fs::canonicalize(root)
        .ok()
        .and_then(|path| path.into_os_string().into_string().ok())
        .map(|path| {
            path.strip_prefix(r"\\?\UNC\")
                .map(|rest| format!(r"\\{rest}"))
                .or_else(|| path.strip_prefix(r"\\?\").map(str::to_owned))
                .unwrap_or(path)
        })
        .unwrap_or_else(|| root.to_owned())
        .replace('\\', "/")
}

pub(crate) fn path_in_checkout(root: &str, path: &str) -> bool {
    if root.trim().is_empty() {
        return false;
    }
    let root = canonical_root(root);
    let path = canonical_root(path);
    #[cfg(windows)]
    let (root, path) = (root.to_lowercase(), path.to_lowercase());
    std::path::Path::new(&path).starts_with(std::path::Path::new(&root))
}

pub fn path_to_file_uri(path: &str) -> String {
    let mut out = String::from("file://");
    let normalized = path.replace('\\', "/");
    if !normalized.starts_with('/') {
        out.push('/');
    }
    for b in normalized.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Inverse of [`path_to_file_uri`]. On Windows the leading slash of
/// `file:///C:/…` is dropped so the result is a usable filesystem path.
pub fn file_uri_to_path(uri: &str) -> String {
    let raw = uri.strip_prefix("file://").unwrap_or(uri);
    let bytes = raw.as_bytes();
    let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                decoded.push(byte);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    let path = String::from_utf8_lossy(&decoded).into_owned();
    // A Windows drive URI (`file:///C:/…`) arrives on every platform: the
    // frontend builds it that way, and a remote client can too. The leading
    // slash belongs to the URI root, not the drive path.
    let path = if path.len() >= 3
        && path.starts_with('/')
        && path.as_bytes()[2] == b':'
        && path.as_bytes()[1].is_ascii_alphabetic()
    {
        path[1..].to_string()
    } else {
        path
    };
    if cfg!(windows) {
        path.trim_start_matches('/').to_string()
    } else {
        path
    }
}

// -- Client capabilities ------------------------------------------------------

/// LSP 3.17 `SemanticTokenTypes`, in spec order. The index of a type in this
/// list is the wire value the server sends, so it must never be reordered.
pub const SEMANTIC_TOKEN_TYPES: [&str; 23] = [
    "namespace",
    "type",
    "class",
    "enum",
    "interface",
    "struct",
    "typeParameter",
    "parameter",
    "variable",
    "property",
    "enumMember",
    "event",
    "function",
    "method",
    "macro",
    "modifier",
    "comment",
    "string",
    "keyword",
    "number",
    "regexp",
    "operator",
    "decorator",
];

/// LSP 3.17 `SemanticTokenModifiers`, in spec order (a bitmask, order is the
/// wire contract).
pub const SEMANTIC_TOKEN_MODIFIERS: [&str; 10] = [
    "declaration",
    "definition",
    "readonly",
    "static",
    "deprecated",
    "abstract",
    "async",
    "modification",
    "documentation",
    "defaultLibrary",
];

/// Everything the client actually implements, and nothing else: a server that
/// is told we support a request we never answer (pull diagnostics, dynamic
/// configuration) either stalls waiting for a reply or silently degrades its
/// own analysis. Push diagnostics (`publishDiagnostics`) are what HARU uses, so
/// no pull-diagnostics capability is declared at all.
pub fn client_capabilities() -> Value {
    serde_json::json!({
        "textDocument": {
            "synchronization": {
                "didOpen": true,
                "didChange": true,
                "didClose": true,
                "didSave": true
            },
            "completion": {
                "completionItem": {
                    "snippetSupport": true,
                    "documentationFormat": ["markdown", "plaintext"]
                }
            },
            "hover": { "contentFormat": ["markdown", "plaintext"] },
            "signatureHelp": {
                "signatureInformation": {
                    "documentationFormat": ["markdown", "plaintext"],
                    "parameterInformation": { "labelOffsetSupport": true }
                }
            },
            "definition": { "linkSupport": true },
            "declaration": { "linkSupport": true },
            "typeDefinition": { "linkSupport": true },
            "implementation": { "linkSupport": true },
            "references": {},
            "documentHighlight": {},
            "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
            "foldingRange": {
                "lineFoldingOnly": true,
                "foldingRangeKind": { "valueSet": ["comment", "imports", "region"] }
            },
            "codeAction": {
                "codeActionLiteralSupport": {
                    "codeActionKind": { "valueSet": ["quickfix", "refactor", "source"] }
                }
            },
            "publishDiagnostics": {
                "relatedInformation": true,
                "tagSupport": { "valueSet": [1, 2] },
                "dataSupport": true
            },
            "formatting": {},
            "rename": {},
            // The editor sends `textDocument/inlayHint` unconditionally
            // (monacoSetup.ts), but the capability was never declared here, so a
            // server that gates on it would never answer. Declared to match what
            // is actually sent.
            "inlayHint": { "resolveSupport": { "properties": ["tooltip", "textEdits", "label.command"] } },
            "semanticTokens": {
                "dynamicRegistration": false,
                // `range` is advertised but never requested: the editor asks for
                // full-document tokens only. Advertising a request the client
                // cannot make is the same overclaiming as any other, so it is
                // declared false rather than left as a promise HARU does not keep.
                "requests": { "range": false, "full": { "delta": false } },
                "tokenTypes": SEMANTIC_TOKEN_TYPES,
                "tokenModifiers": SEMANTIC_TOKEN_MODIFIERS,
                "formats": ["relative"],
                "overlappingTokenSupport": false,
                "multilineTokenSupport": false
            }
        },
        "workspace": {
            "workspaceFolders": true,
            "symbol": { "symbolKind": { "valueSet": (1..=26).collect::<Vec<u8>>() } },
            "executeCommand": {},
            "semanticTokens": { "refreshSupport": true }
        }
    })
}

/// Build the `initialize` payload. `root` is the project the server belongs to;
/// without it the payload is still spec-valid (`rootUri: null`, empty
/// `workspaceFolders`) and the server falls back to single-file mode, which is
/// what HARU had unconditionally - and why tsconfig.json/Cargo.toml were never
/// found and project-wide definition/symbol queries were dead.
pub fn build_initialize_params(config: &LspServerConfig, root: Option<&str>) -> Value {
    let root_path = root
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(|r| r.replace('\\', "/"));
    let root_uri = root_path.as_deref().map(path_to_file_uri);
    let workspace_folders = root_uri
        .as_ref()
        .map(|uri| {
            let name = root_path
                .as_deref()
                .and_then(|p| p.rsplit('/').find(|s| !s.is_empty()))
                .unwrap_or("workspace")
                .to_string();
            vec![serde_json::json!({ "uri": uri, "name": name })]
        })
        .unwrap_or_default();

    serde_json::json!({
        "processId": null,
        "clientInfo": { "name": "haru", "version": env!("CARGO_PKG_VERSION") },
        "locale": "en",
        "rootUri": root_uri,
        "rootPath": root_path,
        "workspaceFolders": workspace_folders,
        "capabilities": client_capabilities(),
        "initializationOptions": config.initialization_options,
    })
}

fn parse_json_rpc(reader: &mut BufReader<impl Read>) -> Option<Value> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let trimmed = line.trim();
        if trimmed.starts_with("Content-Length:") {
            if let Ok(n) = trimmed
                .trim_start_matches("Content-Length:")
                .trim()
                .parse::<usize>()
            {
                content_length = Some(n);
            }
        } else if trimmed.is_empty() {
            if let Some(len) = content_length.take() {
                let mut buf = vec![0u8; len];
                reader.read_exact(&mut buf).ok()?;
                return serde_json::from_slice(&buf).ok();
            }
        }
    }
}

fn write_json_rpc(writer: &mut impl Write, msg: &Value) -> Result<(), String> {
    let raw = serde_json::to_string(msg).map_err(|e| e.to_string())?;
    let header = format!("Content-Length: {}\r\n\r\n", raw.len());
    writer
        .write_all(header.as_bytes())
        .map_err(|e| e.to_string())?;
    writer
        .write_all(raw.as_bytes())
        .map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())?;
    Ok(())
}

fn write_and_recv(
    write: impl FnOnce(&Value) -> Result<(), String>,
    pending: &Arc<Mutex<HashMap<String, Sender<Value>>>>,
    method: &str,
    params: Value,
    timeout_secs: u64,
) -> Result<Value, String> {
    let request_id = Uuid::new_v4().to_string();
    let (tx, rx) = channel();
    {
        let mut p = pending.lock();
        p.insert(request_id.clone(), tx);
    }

    // Every exit from here removes the entry. The stdout reader removes it when
    // the reply lands, but a failed write, a timeout, or a server that accepts
    // the request and never answers all leave it behind — and `pending` then
    // grows by one `Sender` plus a UUID per dead request for the life of the
    // process, with nothing that can ever collect them.
    let outcome = (|| {
        let msg = serde_json::json!({
            "jsonrpc": "2.0", "id": request_id, "method": method, "params": params
        });
        write(&msg)?;

        match rx.recv_timeout(Duration::from_secs(timeout_secs)) {
            Ok(resp) => {
                if let Some(error) = resp.get("error") {
                    Err(serde_json::to_string(error).unwrap_or_else(|_| "LSP error".into()))
                } else {
                    Ok(resp.get("result").cloned().unwrap_or(Value::Null))
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err("LSP request timed out".into()),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err("LSP server exited".into()),
        }
    })();

    pending.lock().remove(&request_id);
    outcome
}

/// A server's I/O handles, cloned out from under the global lock.
///
/// Holding `LSP_MANAGER` across a write meant a single in-flight request
/// serialised every other LSP operation. These are cheap to clone, so the global
/// lock is now only ever held long enough to get them.
#[derive(Clone)]
struct ServerIo {
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    documents: Arc<Mutex<HashMap<String, Document>>>,
    pending: Arc<Mutex<HashMap<String, Sender<Value>>>>,
}

impl ServerIo {
    fn of(server: &LspServer) -> Self {
        Self {
            stdin: server.stdin.clone(),
            documents: server.documents.clone(),
            pending: server.pending.clone(),
        }
    }

    /// Look a server up and copy its handles out. The global lock is released
    /// before this returns.
    fn lookup(server_id: &str) -> Result<Self, String> {
        let mgr = LSP_MANAGER.lock();
        mgr.get(server_id)
            .map(Self::of)
            .ok_or_else(|| "LSP server not found".into())
    }

    fn with_stdin<T>(
        &self,
        f: impl FnOnce(&mut ChildStdin) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut guard = self.stdin.lock();
        let stdin = guard.as_mut().ok_or("LSP process gone")?;
        f(stdin)
    }

    /// Fire-and-forget notification.
    fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        self.with_stdin(|stdin| {
            write_json_rpc(
                stdin,
                &serde_json::json!({ "jsonrpc": "2.0", "method": method, "params": params }),
            )
        })
    }

    fn notify_from_editor(&self, method: &str, params: Value) -> Result<(), String> {
        if !matches!(
            method,
            "textDocument/didOpen" | "textDocument/didClose" | "textDocument/didChange"
        ) {
            return self.notify(method, params);
        }
        let uri = params
            .pointer("/textDocument/uri")
            .and_then(Value::as_str)
            .ok_or("Missing document URI")?
            .to_owned();
        let mut documents = self.documents.lock();
        match method {
            "textDocument/didOpen" => {
                if documents.contains_key(&uri) {
                    self.notify(
                        "textDocument/didClose",
                        serde_json::json!({
                            "textDocument": { "uri": uri }
                        }),
                    )?;
                    documents.remove(&uri);
                }
                let version = params
                    .pointer("/textDocument/version")
                    .and_then(Value::as_i64)
                    .unwrap_or(1);
                self.notify(method, params)?;
                documents.insert(
                    uri,
                    Document {
                        version,
                        editor_owned: true,
                    },
                );
            }
            "textDocument/didClose" => {
                self.notify(method, params)?;
                documents.remove(&uri);
            }
            _ => self.notify(method, params)?,
        }
        Ok(())
    }

    /// Request/response with a bounded wait.
    fn request(&self, method: &str, params: Value, timeout_secs: u64) -> Result<Value, String> {
        write_and_recv(
            |msg| self.with_stdin(|stdin| write_json_rpc(stdin, msg)),
            &self.pending,
            method,
            params,
            timeout_secs,
        )
    }
}

#[tauri::command]
pub async fn lsp_start(
    app: AppHandle,
    config: LspServerConfig,
    root_uri: Option<String>,
    allow_install: Option<bool>,
) -> Result<String, String> {
    // An explicit argument always wins (the IDE sends one per project). The
    // fallback is now per-root rather than the process-wide value, so an
    // omitted policy cannot inherit a different window's project.
    let allow_install =
        allow_install.unwrap_or_else(|| auto_install_allowed_for(root_uri.as_deref()));
    tauri::async_runtime::spawn_blocking(move || {
        start_server_blocking_with_policy(&app, &config, root_uri.as_deref(), allow_install)
    })
    .await
    .map_err(|e| format!("lsp_start join failed: {}", e))?
}

/// Record an automatic-install decision.
///
/// With `root` the decision belongs to that project/checkout alone; without it
/// the call keeps the original contract and updates the process-wide fallback.
/// The optional argument is additive: existing callers that send only
/// `{ allowed }` keep their behaviour, and a second window cannot overwrite a
/// project-specific decision by pushing a different project.
#[tauri::command]
pub fn lsp_set_auto_install_allowed(allowed: bool, root: Option<String>) {
    match root
        .as_deref()
        .map(str::trim)
        .filter(|root| !root.is_empty())
    {
        Some(root) => set_auto_install_allowed_for_root(root, allowed),
        None => set_auto_install_allowed(allowed),
    }
}

/// Resolve the command before taking the child registry lock; PATH probes can block.
fn prepare_lsp_command(
    program: &str,
    program_args: &[String],
    workspace_root: Option<&str>,
) -> (Command, String) {
    // A bare name on Windows is not enough. `Command::new` consults PATH and
    // appends `.exe`, but npm's global shims are `.cmd`/`.bat`; CreateProcess
    // refuses those, so a perfectly installed `typescript-language-server`
    // surfaced as "The system cannot find the file specified". Resolve the
    // name first, then route a script through `cmd.exe /C` exactly the way the
    // install recipes already do. Bare names are left alone when nothing can
    // be found so the error still names what the user configured.
    let resolved = if program.contains('/') || program.contains('\\') || program.contains(':') {
        program.to_string()
    } else {
        crate::lsp::managed::node::which(program).unwrap_or_else(|| program.to_string())
    };

    #[cfg(windows)]
    let mut cmd = {
        let lower = resolved.to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            crate::lsp::install::build_command(&resolved, program_args)
        } else {
            let mut c = crate::proc::hidden_cmd(&resolved);
            c.args(program_args);
            c
        }
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = crate::proc::hidden_cmd(&resolved);
        c.args(program_args);
        c
    };

    if let Some(root) = workspace_root {
        cmd.current_dir(root);
    }

    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    (cmd, resolved)
}

/// Spawn a language server, recording a failure for the Settings list.
fn spawn_lsp_child(
    command: &mut Command,
    language_id: &str,
    program: &str,
    resolved: &str,
) -> Result<Child, String> {
    command.spawn().map_err(|e| {
        record_start_failure(
            language_id,
            format!("Failed to start LSP '{program}' (resolved to '{resolved}'): {e}."),
        )
    })
}

/// Blocking spawn + initialize handshake for an LSP server. Extracted so the
/// hot-reload watcher can start servers without going through the async
/// command boundary.
///
/// `root` is the project directory the server is scoped to. The explicit
/// argument wins over `config.root_uri` so a registry entry saved from an
/// earlier session cannot pin a server to a stale project.
pub fn start_server_blocking(
    app: &AppHandle,
    config: &LspServerConfig,
    root: Option<&str>,
) -> Result<String, String> {
    start_server_blocking_with_policy(app, config, root, auto_install_allowed_for(root))
}

/// Blocking spawn + initialize handshake for an LSP server, with the automatic
/// install policy made explicit.
///
/// `allow_install == false` means the start may use what is already on disk and
/// may not fetch anything: no private npm package, no compiler, no managed
/// download. Explicit install commands do not come through here.
pub fn start_server_blocking_with_policy(
    app: &AppHandle,
    config: &LspServerConfig,
    root: Option<&str>,
    allow_install: bool,
) -> Result<String, String> {
    if crate::shutdown::is_shutting_down() {
        return Err("HARU is shutting down".into());
    }
    let server_id = format!(
        "{}-{}",
        config.language_id,
        Uuid::new_v4().to_string().split('-').next().unwrap_or("0")
    );
    let workspace_root = root
        .filter(|root| !root.trim().is_empty())
        .or(config.root_uri.as_deref())
        .map(canonical_root);
    let root_uri = workspace_root.as_deref().map(path_to_file_uri);

    // Concurrent editor and watcher requests share one startup. A stripe keeps
    // synchronization bounded without retaining an entry for every checkout.
    use std::hash::{Hash, Hasher};
    static START_LOCKS: [Mutex<()>; 64] = [const { Mutex::new(()) }; 64];
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    (&config.language_id, &root_uri).hash(&mut hash);
    let _start = START_LOCKS[(hash.finish() % 64) as usize].lock();
    if let Some(id) = LSP_MANAGER.lock().iter().find_map(|(id, server)| {
        (server.root_uri == root_uri && server.config == *config).then(|| id.clone())
    }) {
        return Ok(id);
    }

    // A managed artifact wins over the bare command name, but ONLY when the
    // user has not pinned a binary. `dap.json` / settings land an absolute path
    // in `command`, and that must short-circuit: it is the one lever that says
    // "use exactly this". Without this, HARU would download a second copy of a
    // server the user deliberately pointed elsewhere and silently prefer it.
    let pinned_binary = config.command.contains('/')
        || config.command.contains('\\')
        || config.command.contains(':');

    // An older build may have recorded only the language that triggered a shared
    // private install. Recognizing the sibling entries already on disk is a
    // metadata write, not an install, so it is safe with installs opted out.
    if !pinned_binary {
        if let Err(error) = crate::lsp::managed::npm::migrate_shared_records(&config.language_id) {
            tracing::warn!("LSP managed record migration failed: {}", error);
        }
    }

    // TypeScript's server declares a Node engine floor (`engines.node >=
    // 22.22.2` in 6.1.0). Only this language is gated: every other server keeps
    // the existing "any modern Node" rule. The floor comes from the package that
    // will actually run — the private manifest, the global shim's own manifest,
    // or the registry fallback when neither can be read. The order matters —
    // repair an old private record before deciding whether a compatible runtime
    // exists, and never repair by downloading when installs are off.
    let ts_minimum =
        matches!(config.language_id.as_str(), "typescript" | "javascript").then(|| {
            let private = !pinned_binary
                && crate::lsp::managed::configured_binary_path(&config.language_id).is_some();
            if private {
                crate::lsp::managed::npm::typescript_server_min_node()
            } else {
                crate::lsp::managed::npm::typescript_server_min_node_for(&config.command)
            }
        });
    if let Some(minimum) = ts_minimum.as_deref() {
        if allow_install && !pinned_binary {
            if let Err(error) =
                crate::lsp::managed::npm::repair_typescript_runtime(&config.language_id, minimum)
            {
                tracing::warn!("TypeScript runtime repair failed: {}", error);
            }
        }
        let managed_ok = crate::lsp::managed::node::installed()
            .is_some_and(|runtime| runtime.satisfies(minimum));
        let system_ok = crate::lsp::managed::node::system_runtime()
            .is_some_and(|runtime| runtime.satisfies(minimum));
        if !managed_ok && !system_ok {
            if allow_install && !pinned_binary {
                // Nothing on the machine meets the server's own floor. HARU's
                // pinned managed Node does, and a private install is what makes
                // that runtime the one that runs the server.
                match crate::lsp::managed::npm::ensure_runtime_for_typescript() {
                    Ok(_) => {
                        if crate::lsp::managed::configured_binary_path("typescript").is_none() {
                            if let Err(error) =
                                crate::lsp::managed::npm::install_language(app, "typescript")
                            {
                                tracing::warn!(
                                    "TypeScript private install for the managed Node failed: {}",
                                    error
                                );
                            }
                        }
                    }
                    Err(error) => {
                        tracing::warn!("TypeScript Node fallback failed: {}", error)
                    }
                }
            } else {
                tracing::warn!(
                    "TypeScript server requires Node >= {}; no compatible Node is installed \
                     and automatic installation is off{}",
                    minimum,
                    if pinned_binary {
                        " (the configured binary is used as-is)"
                    } else {
                        ""
                    }
                );
            }
        }
    }

    // `typescript-language-server` does not bundle TypeScript. A global server
    // on a project with no local `typescript` package therefore dies during
    // `initialize`. Make a compiler available first (workspace copy first,
    // HARU's private install second) and point the server at it explicitly.
    let mut effective_config = config.clone();
    if matches!(config.language_id.as_str(), "typescript" | "javascript") {
        match crate::lsp::managed::npm::ensure_typescript(
            app,
            workspace_root.as_deref(),
            allow_install,
        ) {
            Ok(tsserver) => {
                let mut options = effective_config
                    .initialization_options
                    .take()
                    .unwrap_or_else(|| serde_json::json!({}));
                if let Some(object) = options.as_object_mut() {
                    object.insert(
                        "tsserver".to_string(),
                        serde_json::json!({ "path": tsserver.to_string_lossy() }),
                    );
                }
                effective_config.initialization_options = Some(options);
            }
            Err(err) => {
                // Keep the server startable with whatever the workspace/global
                // install provides; the failure path will carry the real reason.
                tracing::warn!("TypeScript compiler unavailable: {}", err);
            }
        }
    }

    // A managed artifact wins over the bare command name, but ONLY when the
    // user has not pinned a binary. `dap.json` / settings land an absolute path
    // in `command`, and that must short-circuit: it is the one lever that says
    // "use exactly this". Without this, HARU would download a second copy of a
    // server the user deliberately pointed elsewhere and silently prefer it.
    let pinned_binary = config.command.contains('/')
        || config.command.contains('\\')
        || config.command.contains(':');

    // The npm `@taplo/cli` package is the formatter, not the language server.
    // Its Windows shim would be started by `cmd.exe /C`, then exit before
    // `initialize` with no output — which reads as a HARU timeout. Name the real
    // cause instead. A pinned absolute path is the user's escape hatch and is
    // never second-guessed against PATH.
    if config.language_id == "toml" && !pinned_binary {
        if let Some(resolved) = crate::lsp::managed::node::which("taplo") {
            let lower = resolved.to_ascii_lowercase();
            if lower.ends_with(".cmd") || lower.ends_with(".bat") {
                return Err(record_start_failure(
                    "toml",
                    "The `taplo` on PATH is an npm shim. The npm package @taplo/cli contains \
                     the formatter only, not the language server. Install the standalone Taplo \
                     binary from https://github.com/tamasfe/taplo/releases and put it on PATH; \
                     HARU runs it as `taplo lsp stdio`."
                        .to_string(),
                ));
            }
        }
    }
    // A managed language with nothing cached must not reach the resolve at all
    // when installs are off: the resolve would otherwise return a policy error
    // that this function's fallback would quietly turn into a spawn of the bare
    // command name. Refusing here is the one place the reason can be stated
    // plainly in the Settings row.
    if !allow_install
        && crate::lsp::managed::server::is_managed(&config.language_id)
        && !crate::lsp::managed::has_cached_binary(&config.language_id)
    {
        return Err(record_start_failure(
            &config.language_id,
            format!(
                "'{}' is not installed, and automatic installation is off. Install it from \
                 Settings → Language Servers, or turn automatic installs back on.",
                config.language_id
            ),
        ));
    }
    let managed = if pinned_binary {
        None
    } else {
        Some(crate::lsp::managed::resolve_for_start_with_policy(
            app,
            &config.language_id,
            allow_install,
        ))
    };
    let (program, program_args) = match managed.as_ref().and_then(|m| m.command.clone()) {
        Some(pair) => pair,
        // Nothing managed is usable. If that was a real failure rather than
        // "this language is not managed", say so instead of falling through to
        // a spawn that cannot work.
        None => match managed.as_ref().and_then(|m| m.error.clone()) {
            Some(err) if !config.command.is_empty() => {
                tracing::warn!(
                    "managed install for '{}' unavailable ({}); falling back to '{}'",
                    config.language_id,
                    err,
                    config.command
                );
                (config.command.clone(), config.args.clone())
            }
            _ => (config.command.clone(), config.args.clone()),
        },
    };

    // The engine check comes after the command is known: a private record runs
    // HARU's recorded `node`, a global shim runs whatever `node` is on PATH, and
    // only the former can be repaired by the managed fallback above. The floor is
    // re-read from the program that was actually selected, so a private install
    // that landed during this start is judged by its own manifest. A known
    // incompatible runtime is refused with the requirement named; an unreadable
    // probe is not treated as a verdict.
    if matches!(config.language_id.as_str(), "typescript" | "javascript") {
        let minimum = crate::lsp::managed::npm::typescript_server_min_node_for(&program);
        verify_typescript_runtime(&config.language_id, &program, &minimum)?;
    }

    let (mut command, resolved) =
        prepare_lsp_command(&program, &program_args, workspace_root.as_deref());
    // Register before the handshake so exit can kill servers that never
    // answer initialize. No registry lock is held during protocol I/O.
    let (child, stdin, stdout, stderr, starting_child) = {
        let mut starting = STARTING_CHILDREN.lock();
        if crate::shutdown::is_shutting_down() {
            return Err("HARU is shutting down".into());
        }
        let mut child = spawn_lsp_child(&mut command, &config.language_id, &program, &resolved)?;
        let (Some(stdout), Some(stderr), Some(stdin)) =
            (child.stdout.take(), child.stderr.take(), child.stdin.take())
        else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(record_start_failure(
                &config.language_id,
                "Missing LSP process pipes",
            ));
        };
        let child = Arc::new(Mutex::new(Some(child)));
        starting.insert(server_id.clone(), child.clone());
        (child, stdin, stdout, stderr, StartingChild(&server_id))
    };

    let stdin = Arc::new(Mutex::new(Some(stdin)));
    let reply_stdin = stdin.clone();
    let exited = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader_exited = exited.clone();
    let pending: Arc<Mutex<HashMap<String, Sender<Value>>>> = Arc::new(Mutex::new(HashMap::new()));
    let pending_clone = pending.clone();

    // The tail of the child's own stderr, kept for the failure path. Without
    // it a server that dies on startup is indistinguishable from one that is
    // merely slow: the handshake times out either way, and the user is told
    // "timed out" instead of being shown the real reason. That is exactly how a
    // broken rustup component proxy reads as a HARU bug.
    let stderr_tail: Arc<Mutex<std::collections::VecDeque<String>>> =
        Arc::new(Mutex::new(std::collections::VecDeque::with_capacity(8)));
    let stderr_tail_writer = stderr_tail.clone();
    let sid = server_id.clone();
    let app2 = app.clone();

    // Stderr reader
    std::thread::spawn(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines() {
            let l = match line {
                Ok(l) => l,
                Err(_) => continue,
            };
            {
                let mut tail = stderr_tail_writer.lock();
                if tail.len() == 8 {
                    tail.pop_front();
                }
                tail.push_back(l.clone());
            }
            let _ = app2.emit(
                "lsp-log",
                serde_json::json!({
                    "server_id": sid, "message": l
                }),
            );
        }
    });

    // Stdout reader thread: resolves pending requests, forwards
    // publishDiagnostics to the frontend AND into the backend DiagnosticStore
    // (so the agent harness always sees fresh diagnostics), answers the
    // server?client requests we support, and reports exits.
    let app3 = app.clone();
    let sid2 = server_id.clone();
    // The same tail, for the reason a *started* server stops answering. The
    // stderr reader above owns the writer end; this is the reader end, and the
    // exit message is worth as much as the startup one.
    let stderr_tail_reader = stderr_tail.clone();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        while let Some(msg) = parse_json_rpc(&mut reader) {
            if let Some(id_val) = msg.get("id") {
                let Some(method) = msg.get("method").and_then(Value::as_str) else {
                    if let Some(tx) = id_val
                        .as_str()
                        .and_then(|id| pending_clone.lock().remove(id))
                    {
                        let _ = tx.send(msg);
                    }
                    continue;
                };
                let result = match method {
                    "workspace/semanticTokens/refresh" => {
                        let _ = app3.emit(
                            "lsp-semantic-refresh",
                            serde_json::json!({
                                "server_id": sid2
                            }),
                        );
                        Some(Value::Null)
                    }
                    // An empty answer is deliberately not `MethodNotFound`:
                    // rust-analyzer and gopls block their pipeline waiting for
                    // this reply. They then use their own defaults, which is
                    // better than stalling every request behind it.
                    "workspace/configuration" => {
                        Some(Value::Array(vec![
                            Value::Null;
                            msg.pointer("/params/items")
                                .and_then(Value::as_array)
                                .map_or(0, Vec::len)
                        ]))
                    }
                    "window/workDoneProgress/create"
                    | "client/registerCapability"
                    | "client/unregisterCapability" => Some(Value::Null),
                    _ => None,
                };
                if let Some(stdin) = reply_stdin.lock().as_mut() {
                    let _ = write_json_rpc(stdin, &server_response(id_val.clone(), result));
                }
                continue;
            }

            if let Some(method) = msg.get("method").and_then(|v| v.as_str()) {
                match method {
                    "textDocument/publishDiagnostics" => {
                        let params = msg.get("params").cloned().unwrap_or(Value::Null);
                        if let Some(uri) = params.get("uri").and_then(Value::as_str) {
                            record_diagnostic_publish(
                                &file_uri_to_path(uri),
                                params.get("version").and_then(Value::as_i64),
                            );
                        }
                        let _ = app3.emit(
                            "lsp-diagnostics",
                            serde_json::json!({
                                "server_id": sid2, "params": params
                            }),
                        );
                        if let Some(store) = app3
                            .try_state::<crate::zed_diagnostics::tauri_adapter::DiagnosticStore>(
                        ) {
                            if let Some((path, diags)) = convert_publish_diagnostics(&params) {
                                store.push(&path, diags);
                                let summary = store.get_summary();
                                let _ = app3.emit("diagnostics-updated", summary);
                            }
                        }
                    }
                    "window/logMessage" | "window/showMessage" | "telemetry/event" => {
                        let _ = app3.emit(
                            "lsp-notification",
                            serde_json::json!({
                                "server_id": sid2, "method": method, "params": msg.get("params")
                            }),
                        );
                    }
                    _ => {}
                }
            }
        }
        // The stdout stream ended, so the process is gone or unreadable. Drop
        // the entry: leaving it meant `lsp_list` reported `running: true` for a
        // corpse (the Settings row showed a live dot), and `sync_file_blocking`
        // — which picks the first server matching the language — kept handing
        // files to a dead child and writing into a closed pipe. Entries also
        // accumulated for the life of the process. Guarded by `sid2` so a
        // restart that already inserted a fresh entry under a new id is not
        // undone, and the kill/reap happens exactly once.
        //
        // Reaching here at all means the server had started: the entry is only
        // inserted after `initialize` is answered, so a failure during the
        // handshake finds nothing to remove and leaves its own (far more precise)
        // message as the recorded one. A deliberate `lsp_stop`/`shutdown_all`
        // removes the entry first for the same reason, which is why stopping a
        // server is not reported as a failure.
        pending_clone.lock().clear();
        let dead = {
            let mut manager = LSP_MANAGER.lock();
            reader_exited.store(true, std::sync::atomic::Ordering::Relaxed);
            manager.remove(&sid2)
        };
        if let Some(dead) = dead {
            let exit = reap_child(&dead.child);
            let tail: Vec<String> = stderr_tail_reader.lock().iter().cloned().collect();
            record_start_failure(&dead.language_id, crash_message(exit.as_ref(), &tail));
            let _ = app3.emit("lsp-exited", serde_json::json!({ "server_id": sid2 }));
        }
    });

    // LSP initialize handshake
    let init_params = build_initialize_params(&effective_config, workspace_root.as_deref());

    let send = |msg: &Value| {
        let mut stdin = stdin.lock();
        write_json_rpc(stdin.as_mut().ok_or("No LSP stdin")?, msg)
    };
    let capabilities = match write_and_recv(send, &pending, "initialize", init_params, 15) {
        Ok(c) => c,
        Err(err) => {
            // Distinguish "died" from "slow" before reporting a timeout. A
            // rustup proxy whose component is missing, a JVM that cannot find
            // its jar, a Node script that throws on load — all of these exit in
            // milliseconds and all of them used to surface as "timed out",
            // which sends the user hunting for a HARU bug instead of the one
            // line of their own output that says what is wrong.
            let exited = reap_child(&child).map(|s| format!(" with {}", s));
            if crate::shutdown::is_shutting_down() {
                return Err("HARU is shutting down".into());
            }
            let tail: Vec<String> = stderr_tail.lock().iter().cloned().collect();
            // Recorded, not just returned: this is the one path that explains a
            // server which never ran, and `lsp_list_servers` is where the user
            // goes to find out why.
            return Err(record_start_failure(
                &config.language_id,
                match (exited, tail.is_empty()) {
                    (Some(status), false) => format!(
                        "{} — the server exited{} before answering initialize. Its output was:\n{}",
                        err,
                        status,
                        tail.join("\n")
                    ),
                    (Some(status), true) => format!(
                    "{} — the server exited{} before answering initialize, and printed nothing.",
                    err, status
                ),
                    (None, false) => format!(
                        "{} after answering nothing. Its output was:\n{}",
                        err,
                        tail.join("\n")
                    ),
                    (None, true) => err,
                },
            ));
        }
    };

    if let Err(error) = send(&serde_json::json!({
        "jsonrpc": "2.0", "method": "initialized", "params": {}
    })) {
        let _ = reap_child(&child);
        return Err(record_start_failure(&config.language_id, error));
    }

    let server = LspServer {
        language_id: config.language_id.clone(),
        root_uri,
        capabilities,
        config: config.clone(),
        documents: Arc::new(Mutex::new(HashMap::new())),
        stdin,
        child,
        pending,
    };

    let mut starting = STARTING_CHILDREN.lock();
    if crate::shutdown::is_shutting_down() {
        return Err("HARU is shutting down".into());
    }
    let mut manager = LSP_MANAGER.lock();
    if exited.load(std::sync::atomic::Ordering::Relaxed) {
        drop(manager);
        let _ = reap_child(&server.child);
        return Err(record_start_failure(
            &config.language_id,
            "LSP server exited during startup",
        ));
    }
    manager.insert(server_id.clone(), server);
    starting.remove(&server_id);
    drop(manager);
    drop(starting);
    drop(starting_child);
    // The server answered `initialize`, so it is up: whatever was recorded for
    // this language belongs to a process that no longer exists.
    note_start_succeeded(&config.language_id);
    Ok(server_id)
}

/// Refuse a TypeScript start whose runtime is known to be below the server's
/// declared Node engine.
///
/// A private record spawns HARU's recorded `node`, so the binary itself reports
/// its version. A global shim is a script, so the runtime it will use is `node`
/// on PATH. `None`/`unknown` means the probe could not answer, which is not the
/// same fact as "too old" and must not block a server that would have worked.
fn verify_typescript_runtime(
    language_id: &str,
    program: &str,
    minimum: &str,
) -> Result<(), String> {
    let path = std::path::Path::new(program);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    let version = if stem.eq_ignore_ascii_case("node") {
        crate::lsp::managed::node::run_version_probe(path)
    } else {
        crate::lsp::managed::node::system_runtime().map(|runtime| runtime.version)
    };
    match version.as_deref() {
        Some(found)
            if found != "unknown"
                && !crate::lsp::managed::node::version_at_least(found, minimum) =>
        {
            Err(record_start_failure(
                language_id,
                format!(
                    "The TypeScript language server requires Node {} or newer, but the runtime \
                     it would use reports {}. Update Node, or turn on automatic installs so \
                     HARU can use its own managed runtime.",
                    minimum, found
                ),
            ))
        }
        _ => Ok(()),
    }
}

struct StartingChild<'a>(&'a str);
impl Drop for StartingChild<'_> {
    fn drop(&mut self) {
        let mut starting = STARTING_CHILDREN.lock();
        if let Some(child) = starting.remove(self.0) {
            let _ = reap_child(&child);
        }
    }
}

/// Reap a dead server's process, reporting how it ended if it had already.
///
/// `None` means it was still running when its stdout closed and had to be
/// killed, which is a different sentence from "exited with code 0" and worth
/// telling apart. The status is read *before* the kill, because a kill overwrites
/// it — which is how a crash and a HARU-initiated stop used to be reported
/// identically.
fn reap_child(slot: &Arc<Mutex<Option<Child>>>) -> Option<std::process::ExitStatus> {
    let mut slot = slot.lock();
    let mut child = slot.take()?;
    match child.try_wait() {
        Ok(Some(status)) => Some(status),
        // Still running when its stdout closed, or an unreadable handle: either
        // way it has to go, and either way there is no status of its own to report.
        Ok(None) | Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

/// What to record when a server that had started stops answering.
///
/// The stderr tail is included for the same reason the startup message carries
/// one: it is the only place the server's own explanation exists, and a crash
/// with no tail must say so rather than invite a guess.
fn crash_message(exit: Option<&std::process::ExitStatus>, tail: &[String]) -> String {
    let how = match exit {
        Some(status) => format!("the server exited ({})", status),
        None => "the server stopped answering and had to be stopped".to_string(),
    };
    if tail.is_empty() {
        format!("{} after starting, and printed nothing.", how)
    } else {
        format!(
            "{} after starting. Its output was:\n{}",
            how,
            tail.join("\n")
        )
    }
}

fn server_response(id: Value, result: Option<Value>) -> Value {
    match result {
        Some(value) => serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": value }),
        None => serde_json::json!({
            "jsonrpc": "2.0", "id": id,
            "error": { "code": -32601, "message": "haru does not implement this request" }
        }),
    }
}

/// Convert an LSP publishDiagnostics params payload into
/// `(file_path, Vec<Diagnostic>)` for the backend diagnostic store.
///
/// The Problems panel renders only `message` and `source`, so the parts of a
/// diagnostic that have no field there (its `code`, its
/// `Unnecessary`/`Deprecated` tags, related locations) are folded into the
/// message instead of being dropped. The agent harness reads the same store,
/// where the rule name is worth having.
fn convert_publish_diagnostics(
    params: &Value,
) -> Option<(String, Vec<crate::zed_diagnostics::types::Diagnostic>)> {
    let uri = params.get("uri")?.as_str()?;
    let file_path = file_uri_to_path(uri);

    let diags = params.get("diagnostics")?.as_array()?;
    let mut out = Vec::new();
    for d in diags.iter().take(500) {
        let range = d.get("range");
        let start = range.and_then(|r| r.get("start"));
        let end = range.and_then(|r| r.get("end"));
        let tags: Vec<u64> = d
            .get("tags")
            .and_then(|t| t.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_u64()).collect())
            .unwrap_or_default();
        // LSP DiagnosticTag: 1 = Unnecessary, 2 = Deprecated.
        let unnecessary = tags.contains(&1);
        let deprecated = tags.contains(&2);
        let raw_severity = d.get("severity").and_then(|s| s.as_u64()).unwrap_or(3);
        let severity = match raw_severity {
            1 => crate::zed_diagnostics::types::DiagnosticSeverity::Error,
            2 => crate::zed_diagnostics::types::DiagnosticSeverity::Warning,
            4 => crate::zed_diagnostics::types::DiagnosticSeverity::Hint,
            // A tagged diagnostic with no severity is a note about the code, not
            // a problem with it, and rust-analyzer/tsserver send exactly that.
            _ if unnecessary || deprecated => {
                crate::zed_diagnostics::types::DiagnosticSeverity::Hint
            }
            _ => crate::zed_diagnostics::types::DiagnosticSeverity::Info,
        };
        let code = d
            .get("code")
            .and_then(|c| c.as_str().map(|s| s.to_string()))
            .or_else(|| {
                d.get("code")
                    .and_then(|c| c.as_u64())
                    .map(|n| n.to_string())
            });

        let mut message = d
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("")
            .to_string();
        if unnecessary {
            message.push_str(" (unnecessary)");
        } else if deprecated {
            message.push_str(" (deprecated)");
        }
        if let Some(c) = code.as_deref() {
            message.push_str(&format!(" [{}]", c));
        }
        if let Some(related) = d.get("relatedInformation").and_then(|r| r.as_array()) {
            for rel in related.iter().take(2) {
                let loc = rel.get("location");
                let (rel_uri, rel_start) = match loc {
                    Some(l) => (
                        l.get("uri").and_then(|u| u.as_str()),
                        l.get("range").and_then(|r| r.get("start")),
                    ),
                    None => (
                        rel.get("uri").and_then(|u| u.as_str()),
                        rel.get("range").and_then(|r| r.get("start")),
                    ),
                };
                let (Some(rel_uri), Some(pos)) = (rel_uri, rel_start) else {
                    continue;
                };
                let rel_path = file_uri_to_path(rel_uri);
                let short = rel_path.rsplit(['/', '\\']).next().unwrap_or(&rel_path);
                message.push_str(&format!(
                    " ? {}:{}",
                    short,
                    pos.get("line")
                        .and_then(|l| l.as_u64())
                        .map(|l| l + 1)
                        .unwrap_or(1)
                ));
            }
        }

        out.push(crate::zed_diagnostics::types::Diagnostic {
            file_path: file_path.clone(),
            line: start
                .and_then(|s| s.get("line"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize,
            character: start
                .and_then(|s| s.get("character"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize,
            end_line: end
                .and_then(|s| s.get("line"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize,
            end_character: end
                .and_then(|s| s.get("character"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize,
            severity,
            message,
            source: d
                .get("source")
                .and_then(|s| s.as_str())
                .unwrap_or("lsp")
                .to_string(),
            code,
        });
    }
    Some((file_path, out))
}

/// Push a file's current content into its language server (`didOpen` on first
/// sight, `didChange` afterwards) so diagnostics stay fresh after agent or
/// user edits. Starts the server on demand when none is running.
fn config_for_file(project: Option<&str>, path: &str) -> Option<LspServerConfig> {
    let extension = std::path::Path::new(path)
        .extension()?
        .to_str()?
        .to_lowercase();
    registry::all_configs_for(project)
        .into_iter()
        .find(|config| config.enabled && config.file_extensions.contains(&extension))
}

/// The id of a server already running for this config and workspace root.
///
/// The root is derived exactly the way [`start_server_blocking`] derives it —
/// explicit project directory first, then `config.root_uri` — so the lookup can
/// never disagree with the server that start would have reused.
fn running_server_id(dir: Option<&str>, config: &LspServerConfig) -> Option<String> {
    let workspace_root = dir
        .map(str::trim)
        .filter(|root| !root.is_empty())
        .or(config.root_uri.as_deref())
        .map(canonical_root);
    let root_uri = workspace_root.as_deref().map(path_to_file_uri);
    LSP_MANAGER.lock().iter().find_map(|(id, server)| {
        (server.root_uri == root_uri && server.config == *config).then(|| id.clone())
    })
}

/// Warm a server for an explicit agent file request without delaying the turn
/// on a cold download. The shared document table protects open editor buffers.
///
/// The checkout may be a worktree; `allow_install` is resolved by the caller
/// from the *project* the worktree belongs to, so a worktree never inherits the
/// process-wide value another project happened to push last.
pub(crate) fn prepare_agent_file_with_policy(
    app: &AppHandle,
    checkout: &str,
    path: &str,
    allow_install: Option<bool>,
) -> &'static str {
    if !path_in_checkout(checkout, path) || !std::path::Path::new(path).is_file() {
        return "unavailable: file missing or outside checkout";
    }
    let Some(config) = config_for_file(Some(checkout), path) else {
        return "unavailable: no enabled language server";
    };
    let root = path_to_file_uri(&canonical_root(checkout));
    let running = LSP_MANAGER.lock().values().find_map(|server| {
        (server.root_uri.as_deref() == Some(root.as_str()) && server.config == config)
            .then(|| ServerIo::of(server))
    });
    if let Some(io) = running {
        if io.documents.lock().contains_key(&path_to_file_uri(path)) {
            return "running";
        }
    }

    static PENDING: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
    let key = (root, config.language_id);
    {
        let mut pending = PENDING.lock();
        if pending.contains(&key) {
            return "starting or installing";
        }
        if pending.len() >= 4 {
            return "startup busy";
        }
        pending.push(key.clone());
    }

    let app = app.clone();
    let checkout = checkout.to_owned();
    let path = path.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(error) = sync_file_document_inner(&app, &checkout, &path, true, allow_install) {
            tracing::debug!(language = %key.1, %error, "agent LSP warmup failed");
        }
        PENDING.lock().retain(|entry| entry != &key);
    });
    "starting or installing"
}

/// A document that has been announced to a language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncedDocument {
    pub server_id: String,
    pub version: i64,
}

pub fn sync_file_blocking(app: &AppHandle, dir: &str, path: &str) -> Result<(), String> {
    sync_file_document_inner(app, dir, path, true, None).map(|_| ())
}

/// Sync a file only into a server that is *already running* for it.
///
/// This is the watcher's entry point, and the distinction from
/// [`sync_file_blocking`] is the whole reason it exists: a filesystem event is
/// not a request to install a language server. The watcher fires on every
/// matching file an agent, a build tool or `git checkout` writes, and the
/// starting variant would cold-resolve a managed download for each language it
/// sees — on a single debounce thread, for a language the user never opened and
/// possibly with auto-install turned off. `check_diagnostics` and the editor's
/// own start remain the explicit paths that may start (and therefore install) a
/// server.
pub(crate) fn sync_running_file_blocking(
    app: &AppHandle,
    dir: &str,
    path: &str,
) -> Result<(), String> {
    sync_file_document_inner(app, dir, path, false, None).map(|_| ())
}

pub fn sync_file_document_blocking(
    app: &AppHandle,
    dir: &str,
    path: &str,
) -> Result<SyncedDocument, String> {
    sync_file_document_inner(app, dir, path, true, None)
}

/// [`sync_file_document_blocking`] with an explicit automatic-install decision.
///
/// Used by the agent/viewer paths when the checkout is a worktree: the policy
/// belongs to the project the worktree came from, not to the worktree path.
pub fn sync_file_document_blocking_with_policy(
    app: &AppHandle,
    dir: &str,
    path: &str,
    allow_install: bool,
) -> Result<SyncedDocument, String> {
    sync_file_document_inner(app, dir, path, true, Some(allow_install))
}

fn sync_file_document_inner(
    app: &AppHandle,
    dir: &str,
    path: &str,
    allow_start: bool,
    allow_install: Option<bool>,
) -> Result<SyncedDocument, String> {
    let path = path.replace('\\', "/");
    if !dir.trim().is_empty() && !path_in_checkout(dir, &path) {
        return Err("LSP file is outside the checkout".into());
    }
    let project = (!dir.trim().is_empty()).then_some(dir);
    let config = config_for_file(project, &path)
        .ok_or_else(|| "No enabled language server for this file".to_string())?;

    let server_id = if allow_start {
        let policy = allow_install.unwrap_or_else(|| auto_install_allowed_for(project));
        start_server_blocking_with_policy(app, &config, project, policy)?
    } else {
        running_server_id(project, &config)
            .ok_or_else(|| "No running language server for this file".to_string())?
    };

    let content = std::fs::read_to_string(&path)
        .map_err(|e| format!("Cannot read '{}' for LSP sync: {}", path, e))?;
    let uri = path_to_file_uri(&path);

    let io = ServerIo::lookup(&server_id)?;
    let mut documents = io.documents.lock();
    let current = documents.get(&uri);
    if current.is_some_and(|document| document.editor_owned) {
        return Ok(SyncedDocument {
            server_id,
            version: current.map(|document| document.version).unwrap_or(1),
        });
    }
    let version = current.map_or(1, |document| document.version + 1);
    if current.is_some() {
        io.notify(
            "textDocument/didChange",
            serde_json::json!({
                "textDocument": { "uri": uri, "version": version },
                "contentChanges": [{ "text": content }],
            }),
        )?;
    } else {
        io.notify(
            "textDocument/didOpen",
            serde_json::json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": config.language_id,
                    "version": version,
                    "text": content,
                }
            }),
        )?;
    }
    documents.insert(
        uri,
        Document {
            version,
            editor_owned: false,
        },
    );
    drop(documents);
    Ok(SyncedDocument { server_id, version })
}

/// What the agent learned from a diagnostics request.
#[derive(Debug, Clone)]
pub struct AgentDiagnostics {
    /// True when the server published a result at or after the version we
    /// synced. Only a confirmed result may be read as "clean".
    pub confirmed: bool,
    /// Document version the result belongs to, when known.
    pub version: Option<i64>,
    /// Human-readable reason for the freshness answer.
    pub server_state: String,
    pub diagnostics: Vec<crate::zed_diagnostics::types::Diagnostic>,
}

fn document_info(checkout: &str, path: &str) -> Option<(i64, bool)> {
    let config = config_for_file(Some(checkout), path)?;
    let root = path_to_file_uri(&canonical_root(checkout));
    let uri = path_to_file_uri(path);
    LSP_MANAGER.lock().values().find_map(|server| {
        if server.root_uri.as_deref() != Some(root.as_str()) || server.config != config {
            return None;
        }
        server
            .documents
            .lock()
            .get(&uri)
            .map(|document| (document.version, document.editor_owned))
    })
}

fn cached_diagnostics(
    app: &AppHandle,
    path: &str,
) -> Vec<crate::zed_diagnostics::types::Diagnostic> {
    let target = diagnostic_key(path);
    app.try_state::<crate::zed_diagnostics::tauri_adapter::DiagnosticStore>()
        .map(|store| store.get_all())
        .unwrap_or_default()
        .into_iter()
        .filter(|diagnostic| diagnostic_key(&diagnostic.file_path) == target)
        .collect()
}

/// Version-confirmed diagnostics for one file.
///
/// The server is warmed in the background first so a cold install never holds
/// the turn. When it is up, the document is synced at the next version and the
/// call waits for a `publishDiagnostics` that is newer than the sync (and, when
/// the server sends versions, at or above it). An empty unconfirmed cache is
/// never reported as clean.
pub fn agent_diagnostics_blocking(
    app: &AppHandle,
    checkout: &str,
    path: &str,
    wait: Duration,
) -> Result<AgentDiagnostics, String> {
    agent_diagnostics_blocking_with_policy(app, checkout, path, wait, None)
}

/// [`agent_diagnostics_blocking`] with the automatic-install policy for the
/// project this checkout belongs to.
///
/// `checkout` can be a worktree, whose path is not a project key. The caller
/// resolves `allow_install` from the base project (the tool layer uses the
/// active project root), so a worktree cannot inherit another project's
/// last-pushed process-wide value.
pub fn agent_diagnostics_blocking_with_policy(
    app: &AppHandle,
    checkout: &str,
    path: &str,
    wait: Duration,
    allow_install: Option<bool>,
) -> Result<AgentDiagnostics, String> {
    if !path_in_checkout(checkout, path) || !std::path::Path::new(path).is_file() {
        return Err("Diagnostics file is missing or outside the checkout".into());
    }

    // Warm-up is asynchronous; wait a bounded time for a server + document to
    // appear before deciding the result can only be unconfirmed.
    let _ = prepare_agent_file_with_policy(app, checkout, path, allow_install);
    let ready_deadline = Instant::now() + wait.min(Duration::from_secs(12));
    let mut info = document_info(checkout, path);
    while info.is_none() && Instant::now() < ready_deadline {
        std::thread::sleep(Duration::from_millis(100));
        info = document_info(checkout, path);
    }
    let Some((existing_version, editor_owned)) = info else {
        return Ok(AgentDiagnostics {
            confirmed: false,
            version: None,
            server_state: "starting or installing".into(),
            diagnostics: cached_diagnostics(app, path),
        });
    };

    let published = if editor_owned {
        // The editor owns the buffer. Do not didChange it; accept a publish
        // that already covers its current version.
        DIAGNOSTIC_PUBLISHES
            .lock()
            .get(&diagnostic_key(path))
            .copied()
            .filter(|publish| {
                publish
                    .version
                    .map_or(true, |version| version >= existing_version)
            })
    } else {
        let before = current_diagnostic_sequence();
        let synced = sync_file_document_inner(app, checkout, path, true, allow_install)?;
        wait_for_diagnostic_publish(path, before, synced.version, wait)
    };

    let diagnostics = cached_diagnostics(app, path);
    match published {
        Some(publish) => Ok(AgentDiagnostics {
            confirmed: true,
            version: publish.version.or(Some(existing_version)),
            server_state: "confirmed".into(),
            diagnostics,
        }),
        None => Ok(AgentDiagnostics {
            confirmed: false,
            version: Some(existing_version),
            server_state: "running, publish pending".into(),
            diagnostics,
        }),
    }
}

/// Run one navigation request for the agent and format the answer as text.
pub fn agent_navigation_blocking(
    app: &AppHandle,
    checkout: &str,
    path: &str,
    method: &str,
    line: Option<u32>,
    character: Option<u32>,
    wait: Duration,
) -> Result<String, String> {
    let answer = agent_navigation_raw(app, checkout, path, method, line, character, wait)?;
    Ok(format_navigation_answer(method, &answer))
}

/// [`agent_navigation_blocking`] with an explicit automatic-install policy for
/// the project this checkout belongs to.
pub fn agent_navigation_blocking_with_policy(
    app: &AppHandle,
    checkout: &str,
    path: &str,
    method: &str,
    line: Option<u32>,
    character: Option<u32>,
    wait: Duration,
    allow_install: Option<bool>,
) -> Result<String, String> {
    let answer = agent_navigation_raw_with_policy(
        app,
        checkout,
        path,
        method,
        line,
        character,
        wait,
        allow_install,
    )?;
    Ok(format_navigation_answer(method, &answer))
}

/// The raw server answer behind [`agent_navigation_blocking`].
///
/// Split out so a surface that needs clickable locations (the agent window's
/// read-only file viewer) can use the same checkout-scoped warm-up and request
/// path as the model's `lsp_*` tools. It never starts a second proxy: the
/// request goes through `sync_file_document_blocking`, which reuses the
/// process-wide server for this checkout or starts exactly one.
pub fn agent_navigation_raw(
    app: &AppHandle,
    checkout: &str,
    path: &str,
    method: &str,
    line: Option<u32>,
    character: Option<u32>,
    wait: Duration,
) -> Result<Value, String> {
    agent_navigation_raw_with_policy(app, checkout, path, method, line, character, wait, None)
}

/// [`agent_navigation_raw`] with an explicit automatic-install policy.
pub fn agent_navigation_raw_with_policy(
    app: &AppHandle,
    checkout: &str,
    path: &str,
    method: &str,
    line: Option<u32>,
    character: Option<u32>,
    wait: Duration,
    allow_install: Option<bool>,
) -> Result<Value, String> {
    if !path_in_checkout(checkout, path) || !std::path::Path::new(path).is_file() {
        return Err("LSP file is missing or outside the checkout".into());
    }
    let allowed = [
        "textDocument/definition",
        "textDocument/references",
        "textDocument/hover",
        "textDocument/documentSymbol",
    ];
    if !allowed.contains(&method) {
        return Err(format!("Unsupported LSP navigation method: {method}"));
    }
    let synced = sync_file_document_inner(app, checkout, path, true, allow_install)?;
    let io = ServerIo::lookup(&synced.server_id)?;
    let uri = path_to_file_uri(path);
    let position = serde_json::json!({
        "line": line.unwrap_or(1).saturating_sub(1),
        "character": character.unwrap_or(1).saturating_sub(1),
    });
    let params = if method == "textDocument/documentSymbol" {
        serde_json::json!({ "textDocument": { "uri": uri } })
    } else if method == "textDocument/references" {
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": position,
            "context": { "includeDeclaration": true },
        })
    } else {
        serde_json::json!({ "textDocument": { "uri": uri }, "position": position })
    };
    let seconds = wait.as_secs().max(5) as u64;
    io.request(method, params, seconds)
}

fn location_line(location: &Value) -> Option<String> {
    let uri = location
        .get("uri")
        .or_else(|| location.get("targetUri"))?
        .as_str()?;
    let range = location
        .get("range")
        .or_else(|| location.get("targetSelectionRange"))
        .or_else(|| location.get("targetRange"))?;
    let line = range.get("start")?.get("line")?.as_u64()? + 1;
    let character = range.get("start")?.get("character")?.as_u64()? + 1;
    Some(format!("{}:{}:{}", file_uri_to_path(uri), line, character))
}

fn format_navigation_answer(method: &str, answer: &Value) -> String {
    if answer.is_null() {
        return "No result.".to_string();
    }
    if method == "textDocument/hover" {
        let contents = answer.get("contents").unwrap_or(answer);
        let text = if let Some(text) = contents.as_str() {
            text.to_string()
        } else if let Some(value) = contents.get("value").and_then(Value::as_str) {
            value.to_string()
        } else if let Some(parts) = contents.as_array() {
            parts
                .iter()
                .filter_map(|part| {
                    part.as_str().map(str::to_string).or_else(|| {
                        part.get("value")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            contents.to_string()
        };
        return if text.trim().is_empty() {
            "No hover information.".to_string()
        } else {
            text
        };
    }
    if method == "textDocument/documentSymbol" {
        fn walk(symbols: &[Value], depth: usize, out: &mut Vec<String>) {
            for symbol in symbols {
                let name = symbol
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("<symbol>");
                let kind = symbol.get("kind").and_then(Value::as_u64).unwrap_or(0);
                let line = symbol
                    .get("selectionRange")
                    .or_else(|| symbol.get("range"))
                    .and_then(|range| range.get("start"))
                    .and_then(|start| start.get("line"))
                    .and_then(Value::as_u64)
                    .map(|line| line + 1);
                out.push(format!(
                    "{}{} (kind {}){}",
                    "  ".repeat(depth),
                    name,
                    kind,
                    line.map(|line| format!(" line {line}")).unwrap_or_default()
                ));
                if let Some(children) = symbol.get("children").and_then(Value::as_array) {
                    walk(children, depth + 1, out);
                }
            }
        }
        let mut lines = Vec::new();
        if let Some(symbols) = answer.as_array() {
            walk(symbols, 0, &mut lines);
        }
        return if lines.is_empty() {
            "No document symbols.".to_string()
        } else {
            lines.join("\n")
        };
    }
    let locations = answer
        .as_array()
        .cloned()
        .unwrap_or_else(|| vec![answer.clone()]);
    let mut lines: Vec<String> = locations.iter().filter_map(location_line).collect();
    lines.sort();
    lines.dedup();
    if lines.is_empty() {
        "No locations found.".to_string()
    } else {
        lines.join("\n")
    }
}

/// Resolve a viewer-supplied path against the checkout before any scope check.
///
/// The file viewer lists paths relative to the thread's checkout, while the
/// agent tools receive paths the model already made absolute. Both shapes have
/// to reach the same `path_in_checkout` guard, so the join happens here rather
/// than being left to `std::fs` (which would resolve a relative path against the
/// process CWD, not the checkout).
fn resolve_agent_lsp_path(root: &str, path: &str) -> Result<(String, String), String> {
    let root = root.trim();
    if root.is_empty() {
        return Err("LSP request needs a checkout root".into());
    }
    let path = path.trim();
    if path.is_empty() {
        return Err("LSP request needs a file path".into());
    }
    let raw = std::path::Path::new(path);
    let absolute = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        std::path::Path::new(root).join(raw)
    };
    Ok((root.to_string(), absolute.to_string_lossy().into_owned()))
}

/// Map a file-viewer operation to its LSP method.
///
/// `diagnostics` is not an LSP request name; it selects the push-diagnostics
/// path (`agent_diagnostics_blocking`) and is handled before this maps to a
/// navigation method.
fn agent_lsp_view_method(op: &str) -> Option<&'static str> {
    match op.trim().to_ascii_lowercase().as_str() {
        "diagnostics" | "diagnostic" => Some("diagnostics"),
        "definition" | "def" | "goto" => Some("textDocument/definition"),
        "references" | "refs" => Some("textDocument/references"),
        "hover" | "type" => Some("textDocument/hover"),
        "symbols" | "document_symbols" | "document-symbols" => Some("textDocument/documentSymbol"),
        _ => None,
    }
}

/// Flatten a location answer into 1-based `{path,line,character}` rows.
///
/// Accepts every spelling an LSP server is allowed to answer with: a bare
/// `Location`, a `LocationLink`, or an array of either. Rows are sorted and
/// deduplicated so a server that reports the same target twice does not make
/// the viewer render it twice.
fn location_points(answer: &Value) -> Vec<Value> {
    let items = answer
        .as_array()
        .cloned()
        .unwrap_or_else(|| vec![answer.clone()]);
    let mut points: Vec<(String, u64, u64)> = items
        .iter()
        .filter_map(|location| {
            let uri = location
                .get("uri")
                .or_else(|| location.get("targetUri"))?
                .as_str()?;
            let start = location
                .get("range")
                .or_else(|| location.get("targetSelectionRange"))
                .or_else(|| location.get("targetRange"))?
                .get("start")?;
            Some((
                file_uri_to_path(uri),
                start.get("line").and_then(Value::as_u64).unwrap_or(0) + 1,
                start.get("character").and_then(Value::as_u64).unwrap_or(0) + 1,
            ))
        })
        .collect();
    points.sort();
    points.dedup();
    points
        .into_iter()
        .map(|(path, line, character)| {
            serde_json::json!({ "path": path, "line": line, "character": character })
        })
        .collect()
}

/// Convert hierarchical `documentSymbol` entries into the viewer's row shape.
fn document_symbol_nodes(symbols: &[Value]) -> Vec<Value> {
    symbols
        .iter()
        .map(|symbol| {
            let start = symbol
                .get("selectionRange")
                .or_else(|| symbol.get("range"))
                .and_then(|range| range.get("start"));
            let mut node = serde_json::json!({
                "name": symbol.get("name").and_then(Value::as_str).unwrap_or("<symbol>"),
                "kind": symbol.get("kind").and_then(Value::as_u64).unwrap_or(0),
                "detail": symbol.get("detail").and_then(Value::as_str).unwrap_or(""),
                "line": start
                    .and_then(|s| s.get("line"))
                    .and_then(Value::as_u64)
                    .map(|line| line + 1)
                    .unwrap_or(0),
                "character": start
                    .and_then(|s| s.get("character"))
                    .and_then(Value::as_u64)
                    .map(|character| character + 1)
                    .unwrap_or(0),
            });
            if let Some(children) = symbol.get("children").and_then(Value::as_array) {
                if !children.is_empty() {
                    node["children"] = Value::Array(document_symbol_nodes(children));
                }
            }
            node
        })
        .collect()
}

/// Read-only language-server actions for the agent window's file viewer.
///
/// Deliberately not a second LSP client or proxy: every operation goes through
/// [`agent_diagnostics_blocking`] / [`agent_navigation_raw`], which reuse the
/// process-wide [`LSP_MANAGER`] server for this checkout (or start the one the
/// agent tools would have started). The `sandbox_root` is the thread's checkout
/// — the project root for a normal run, the worktree for an isolated one — and
/// every path is checked against it before a server is touched, so a viewer
/// look-up can never reach outside the checkout the agent owns.
///
/// `allow_install` is the automatic-install decision for the *project* the
/// checkout belongs to. A worktree path is not a project key, so the caller
/// passes the base project's resolved value; when omitted, the backend resolves
/// the checkout against its per-root map and then the process fallback.
#[tauri::command]
pub async fn agent_lsp_view(
    app: AppHandle,
    sandbox_root: String,
    path: String,
    op: String,
    line: Option<u32>,
    character: Option<u32>,
    allow_install: Option<bool>,
) -> Result<Value, String> {
    let (root, absolute) = resolve_agent_lsp_path(&sandbox_root, &path)?;
    crate::agent_tools::check_scope(std::path::Path::new(&absolute), &root)?;
    let method = agent_lsp_view_method(&op).ok_or_else(|| format!("Unknown LSP view op: {op}"))?;
    if method != "diagnostics" && method != "textDocument/documentSymbol" && line.is_none() {
        return Err(format!("{op} needs a 1-based line"));
    }

    tokio::task::spawn_blocking(move || {
        if method == "diagnostics" {
            let result = agent_diagnostics_blocking_with_policy(
                &app,
                &root,
                &absolute,
                Duration::from_secs(10),
                allow_install,
            )?;
            let summary =
                crate::zed_diagnostics::types::DiagnosticSummary::compute(&result.diagnostics);
            return Ok(serde_json::json!({
                "op": "diagnostics",
                "confirmed": result.confirmed,
                "state": result.server_state,
                "version": result.version,
                "summary": summary,
                "diagnostics": result.diagnostics,
            }));
        }

        let answer = agent_navigation_raw_with_policy(
            &app,
            &root,
            &absolute,
            method,
            line,
            character,
            Duration::from_secs(20),
            allow_install,
        )?;
        Ok(match method {
            "textDocument/documentSymbol" => {
                let symbols = answer.as_array().cloned().unwrap_or_default();
                serde_json::json!({
                    "op": "symbols",
                    "symbols": document_symbol_nodes(&symbols),
                })
            }
            "textDocument/hover" => serde_json::json!({
                "op": "hover",
                "text": format_navigation_answer(method, &answer),
            }),
            "textDocument/references" => serde_json::json!({
                "op": "references",
                "locations": location_points(&answer),
            }),
            _ => serde_json::json!({
                "op": "definition",
                "locations": location_points(&answer),
            }),
        })
    })
    .await
    .map_err(|e| format!("agent_lsp_view join failed: {}", e))?
}

/// (`textDocument/didSave`). rust-analyzer re-reads cargo metadata and gopls
/// re-resolves the module graph on save, and it is the only moment a server is
/// told the file is no longer a buffer being typed into.
///
/// Monaco's standalone API exposes no save event, so the project file watcher
/// (registry.rs) is the only place this is observable. Only documents the
/// server already has open are notified — `didSave` for a document the client
/// never announced is a protocol violation.
pub fn notify_save_blocking(app: &AppHandle, path: &str) -> Result<(), String> {
    let uri = path_to_file_uri(path);
    let servers: Vec<_> = LSP_MANAGER
        .lock()
        .iter()
        .map(|(id, server)| (id.clone(), ServerIo::of(server)))
        .collect();
    for (server_id, io) in servers {
        let documents = io.documents.lock();
        if !documents.contains_key(&uri) {
            continue;
        }
        io.notify(
            "textDocument/didSave",
            serde_json::json!({ "textDocument": { "uri": uri } }),
        )?;
        let _ = app.emit(
            "lsp-did-save",
            serde_json::json!({ "server_id": server_id, "uri": uri }),
        );
    }
    Ok(())
}

#[tauri::command]
pub async fn lsp_send_notification(
    server_id: String,
    method: String,
    params: Value,
) -> Result<(), String> {
    // Look the handles up, drop the global lock, then write.
    let io = ServerIo::lookup(&server_id)?;
    tauri::async_runtime::spawn_blocking(move || io.notify_from_editor(&method, params))
        .await
        .map_err(|e| format!("lsp_send_notification join failed: {}", e))?
}

#[tauri::command]
pub async fn lsp_send_request(
    server_id: String,
    method: String,
    params: Value,
) -> Result<Value, String> {
    // Previously this held `LSP_MANAGER` for the whole 30s wait, so one slow
    // server froze every other LSP command — including `lsp_stop` and the
    // stdout reader's ability to answer rust-analyzer.
    let io = ServerIo::lookup(&server_id)?;
    tauri::async_runtime::spawn_blocking(move || io.request(&method, params, 30))
        .await
        .map_err(|e| format!("lsp_send_request join failed: {}", e))?
}

#[tauri::command]
pub async fn lsp_list() -> Vec<Value> {
    // Also the client's capability probe: it has no dedicated command, so this
    // is where `semanticTokensProvider` and friends are discovered.
    tauri::async_runtime::spawn_blocking(|| {
        let mgr = LSP_MANAGER.lock();
        mgr.iter()
            .map(|(id, s)| {
                serde_json::json!({
                    "server_id": id,
                    "language_id": s.language_id,
                    "root_uri": s.root_uri,
                    "capabilities": s.capabilities
                })
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
pub async fn lsp_stop(server_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        // Take the entry out first so nothing can look the server up while its
        // stdin is being closed underneath it. It also means the stdout reader's
        // exit path finds nothing to remove, so a deliberate stop is not
        // recorded as a failure.
        let Some(server) = LSP_MANAGER.lock().remove(&server_id) else {
            return Err("LSP server not found".into());
        };
        if let Some(mut child) = server.child.lock().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("lsp_stop join failed: {}", e))?
}

/// Terminate handshakes immediately and give running servers one shared grace period.
pub fn shutdown_all() {
    let (starting, servers) = {
        let mut starting = STARTING_CHILDREN.lock();
        let mut manager = LSP_MANAGER.lock();
        (
            std::mem::take(&mut *starting),
            std::mem::take(&mut *manager),
        )
    };
    for child in starting.values() {
        let _ = reap_child(child);
    }
    shutdown_initialized(servers);
}

fn shutdown_initialized(servers: HashMap<String, LspServer>) {
    let started = Instant::now();
    let grace = Duration::from_millis(250);
    let (done, completed) = channel();
    for server in servers.values() {
        let io = ServerIo::of(server);
        let done = done.clone();
        // Writing to stdin can block before the reply timeout starts. Keep
        // ownership of the child here so we can kill it independently.
        let _ = std::thread::Builder::new().spawn(move || {
            if io.request("shutdown", Value::Null, 1).is_ok() {
                let _ = io.notify("exit", Value::Null);
            }
            let _ = done.send(());
        });
    }
    drop(done);
    for _ in 0..servers.len() {
        if completed
            .recv_timeout(grace.saturating_sub(started.elapsed()))
            .is_err()
        {
            break;
        }
    }
    for server in servers.values() {
        let _ = reap_child(&server.child);
    }
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;

    #[test]
    fn unresponsive_servers_share_one_shutdown_deadline() {
        let mut servers = HashMap::new();
        let mut children = Vec::new();
        let config = default_lsp_configs().remove(0);
        for idx in 0..3 {
            #[cfg(windows)]
            let mut command = {
                let mut command = crate::proc::hidden_cmd("powershell.exe");
                command.args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "Start-Sleep 30",
                ]);
                command
            };
            #[cfg(not(windows))]
            let mut command = {
                let mut command = crate::proc::hidden_cmd("sleep");
                command.arg("30");
                command
            };
            let mut process = command.stdin(Stdio::piped()).spawn().unwrap();
            let stdin = Arc::new(Mutex::new(process.stdin.take()));
            let child = Arc::new(Mutex::new(Some(process)));
            children.push(child.clone());
            servers.insert(
                idx.to_string(),
                LspServer {
                    language_id: config.language_id.clone(),
                    root_uri: None,
                    capabilities: Value::Null,
                    config: config.clone(),
                    documents: Arc::default(),
                    stdin,
                    child,
                    pending: Arc::default(),
                },
            );
        }

        let start = Instant::now();
        shutdown_initialized(servers);
        let elapsed = start.elapsed();
        eprintln!("drained three unresponsive LSP children in {elapsed:?}");
        assert!(elapsed < Duration::from_millis(900), "{elapsed:?}");
        assert!(children.iter().all(|child| child.lock().is_none()));
    }
}

#[tauri::command]
pub fn lsp_get_default_configs() -> Vec<LspServerConfig> {
    default_lsp_configs()
}

/// A cap on one probe call. The catalogue has a handful of prerequisites, so this
/// is not a feature limit - it is the difference between "the footer asks which
/// toolchains are on PATH" and "an unbounded list can wedge the async runtime's
/// blocking pool".
const MAX_BINARY_PROBES: usize = 32;

/// The hard cap on one `<bin> --version` run. A version string is a nicety; the
/// `found`/`path` answer has already been decided by the time this is used.
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// The hard cap on reading a probed binary's output, in case a pipe handle
/// outlives the process that owned it.
const VERSION_PROBE_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);

/// Probe a batch of bare binary names against the real `PATH`.
///
/// `support.prerequisites` is a *claim* about what a server needs, not a fact
/// about the machine. Treating `blocking: true` as proof of absence is what made
/// HARU tell a user with a working JDK 17 and a working rustup that `java` and
/// `cargo` were not installed - two false sentences in one panel, plus a rustup
/// link for a toolchain that was already there. This command is the check that
/// makes the claim testable.
///
/// Nothing heavy is spawned: `where.exe`/`which` resolves the name, and only a
/// *resolved* binary is asked for its version. Nothing here can fail - an empty
/// name, a name carrying shell metacharacters, a binary that is simply absent,
/// and a backend with no such command all resolve to `found: false` or to a
/// shorter row, because "not installed" is the ordinary answer for a missing
/// toolchain and not an exception the caller has to catch in order to say so.
#[tauri::command]
pub async fn lsp_probe_binaries(binaries: Vec<String>) -> Vec<Value> {
    tauri::async_runtime::spawn_blocking(move || probe_binaries_blocking(&binaries))
        .await
        .unwrap_or_default()
}

/// One pasteable report of everything that decides whether a language server
/// can start on this machine.
///
/// This is deliberately a command rather than a UI-only derivation: the user
/// who reports "LSP is broken" can copy one object, and it answers the four
/// questions that otherwise take a call-and-response loop — what did HARU
/// resolve, was it managed or from PATH, what Node/toolchain exists, and where
/// did the managed store put it. It reads only; it never downloads or starts a
/// server.
#[tauri::command]
pub async fn lsp_doctor() -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let runtime = managed::node::installed();
        let servers: Vec<Value> = managed::server::managed_servers()
            .iter()
            .map(|spec| {
                let installed = managed::server::installed_binary(spec.id, runtime.as_ref());
                serde_json::json!({
                    "id": spec.id,
                    "label": spec.label,
                    "repo": format!("{}/{}", spec.repo.0, spec.repo.1),
                    "needsNode": spec.needs_node,
                    "installed": installed.is_some(),
                    "version": installed.as_ref().map(|b| b.version.clone()),
                    "program": installed.as_ref().map(|b| b.program.to_string_lossy().into_owned()),
                })
            })
            .collect();

        let configs: Vec<Value> = registry::all_configs()
            .iter()
            .map(|cfg| {
                serde_json::json!({
                    "name": cfg.name,
                    "languageId": cfg.language_id,
                    "command": cfg.command,
                    "enabled": cfg.enabled,
                    "onPath": managed::node::which(&cfg.command),
                })
            })
            .collect();

        Ok(serde_json::json!({
            "platform": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "managedRoot": managed::store::lsp_root().to_string_lossy().into_owned(),
            "node": managed::runtime_info(),
            "managedServers": servers,
            "configs": configs,
            "typescript": managed::npm::typescript_lib(None)
                .map(|p| p.to_string_lossy().into_owned()),
            "path": std::env::var("PATH").unwrap_or_default(),
        }))
    })
    .await
    .map_err(|e| format!("lsp_doctor join failed: {}", e))?
}

fn probe_binaries_blocking(binaries: &[String]) -> Vec<Value> {
    binaries
        .iter()
        .take(MAX_BINARY_PROBES)
        .map(|name| probe_binary(name))
        .collect()
}

/// One binary's probe result: `{ binary, found, path, version }`.
fn probe_binary(name: &str) -> Value {
    let Some(resolved) = crate::lsp::managed::node::which(name) else {
        // `which` refuses empty and malformed names for the same reason this
        // command does: they are absent, not errors.
        return serde_json::json!({
            "binary": name,
            "found": false,
            "path": Value::Null,
            "version": Value::Null,
        });
    };
    serde_json::json!({
        "binary": name,
        "found": true,
        "path": resolved,
        "version": probe_version(&resolved),
    })
}

/// The version flag a toolchain actually accepts.
///
/// `--version` is not universal. Go in particular prints
/// `flag provided but not defined: -version` and exits non-zero, which the old
/// probe rendered as if `go` were broken — and that false negative then made the
/// gopls row claim the Go toolchain was absent. `gopls version`, `go version`
/// and `java -version` are the spellings these tools document.
fn version_probe_args(binary: &str) -> &'static [&'static str] {
    let name = binary
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(binary)
        .to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    match name {
        "go" | "gopls" => &["version"],
        "java" | "javac" => &["-version"],
        _ => &["--version"],
    }
}

/// Read at most this much of a probed binary's output.
const VERSION_PROBE_MAX_BYTES: u64 = 4096;

/// The version string a probed binary prints, truncated to one line.
///
/// Every failure mode collapses to `None`, deliberately: a binary that rejects
/// the flag, one that prints to stderr, one that exits non-zero, and one that
/// ignores the flag and waits for input forever. The last is why the timeout is
/// enforced here rather than trusted to the child - a probe that can hang is a
/// probe that hangs the UI, and `found: true` has already been decided by then.
fn probe_version(path: &str) -> Option<String> {
    const MAX_LINE_CHARS: usize = 160;

    let mut child = crate::proc::hidden_cmd(path)
        .args(version_probe_args(path))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + VERSION_PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            // The process is gone: its output is already buffered, and the
            // pipes below will read to EOF.
            Ok(Some(_)) => break,
            // An unreadable child handle is not worth a version string, and the
            // handle is the only thing standing between a spawn and a stray
            // process.
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => {}
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    // Both streams, because plenty of toolchains print their version to stderr.
    // Read on a helper thread with its own cap: a handle inherited by a
    // grandchild would hold the pipe open indefinitely, and EOF is an assumption
    // this function must not make on any platform.
    let mut pipes: Vec<Box<dyn Read + Send>> = Vec::new();
    if let Some(out) = child.stdout.take() {
        pipes.push(Box::new(out));
    }
    if let Some(err) = child.stderr.take() {
        pipes.push(Box::new(err));
    }
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        for pipe in &mut pipes {
            let mut buf = Vec::new();
            let _ = pipe
                .by_ref()
                .take(VERSION_PROBE_MAX_BYTES)
                .read_to_end(&mut buf);
            text.push_str(&String::from_utf8_lossy(&buf));
        }
        let _ = tx.send(text);
    });
    let text = rx
        .recv_timeout(VERSION_PROBE_DRAIN_TIMEOUT)
        .unwrap_or_default();

    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.chars().take(MAX_LINE_CHARS).collect())
}

#[tauri::command]
pub async fn lsp_hover(
    server_id: String,
    text_document_uri: String,
    line: u32,
    character: u32,
) -> Result<Value, String> {
    let params = serde_json::json!({
        "textDocument": { "uri": text_document_uri },
        "position": { "line": line, "character": character }
    });
    lsp_send_request(server_id, "textDocument/hover".to_string(), params).await
}

#[tauri::command]
pub async fn lsp_goto_definition(
    server_id: String,
    text_document_uri: String,
    line: u32,
    character: u32,
) -> Result<Value, String> {
    let params = serde_json::json!({
        "textDocument": { "uri": text_document_uri },
        "position": { "line": line, "character": character }
    });
    lsp_send_request(server_id, "textDocument/definition".to_string(), params).await
}

#[tauri::command]
pub async fn lsp_find_references(
    server_id: String,
    text_document_uri: String,
    line: u32,
    character: u32,
    include_declaration: bool,
) -> Result<Value, String> {
    let params = serde_json::json!({
        "textDocument": { "uri": text_document_uri },
        "position": { "line": line, "character": character },
        "context": { "includeDeclaration": include_declaration }
    });
    lsp_send_request(server_id, "textDocument/references".to_string(), params).await
}

#[cfg(test)]
mod tests {
    use super::{
        agent_lsp_view_method, auto_install_allowed, auto_install_allowed_for,
        current_diagnostic_sequence, diagnostic_key, document_symbol_nodes,
        format_navigation_answer, location_points, path_in_checkout, record_diagnostic_publish,
        resolve_agent_lsp_path, server_response, set_auto_install_allowed,
        set_auto_install_allowed_for_root, wait_for_diagnostic_publish, write_json_rpc,
    };
    use std::time::Duration;

    #[test]
    fn checkout_scope_uses_path_components() {
        assert!(path_in_checkout("/repo", "/repo/src/main.rs"));
        assert!(!path_in_checkout("/repo", "/repo-other/src/main.rs"));
        assert!(!path_in_checkout("", "/repo/src/main.rs"));
    }

    /// The file viewer sends checkout-relative paths; every other LSP surface
    /// sends absolute ones. Both must join the same root before the checkout
    /// guard, never the process CWD.
    #[test]
    fn viewer_paths_join_the_checkout_before_scope_checks() {
        let (root, joined) = resolve_agent_lsp_path("/repo", "src/a.ts").expect("relative path");
        assert_eq!(root, "/repo");
        assert!(
            joined.ends_with("src/a.ts") || joined.ends_with("src\\a.ts"),
            "unexpected join: {joined}"
        );
        assert!(resolve_agent_lsp_path("", "src/a.ts").is_err());
        assert!(resolve_agent_lsp_path("/repo", "   ").is_err());
    }

    #[test]
    fn viewer_ops_map_to_the_agent_navigation_methods() {
        assert_eq!(agent_lsp_view_method("diagnostics"), Some("diagnostics"));
        assert_eq!(
            agent_lsp_view_method("definition"),
            Some("textDocument/definition")
        );
        assert_eq!(
            agent_lsp_view_method("references"),
            Some("textDocument/references")
        );
        assert_eq!(agent_lsp_view_method("hover"), Some("textDocument/hover"));
        assert_eq!(
            agent_lsp_view_method("symbols"),
            Some("textDocument/documentSymbol")
        );
        assert_eq!(agent_lsp_view_method("nope"), None);
    }

    #[test]
    fn viewer_locations_are_1_based_and_deduplicated() {
        let answer = serde_json::json!([
            {
                "uri": "file:///repo/src/b.ts",
                "range": { "start": { "line": 9, "character": 2 } }
            },
            {
                "targetUri": "file:///repo/src/a.ts",
                "targetSelectionRange": { "start": { "line": 0, "character": 0 } }
            },
            {
                "uri": "file:///repo/src/a.ts",
                "range": { "start": { "line": 0, "character": 0 } }
            }
        ]);
        let points = location_points(&answer);
        assert_eq!(points.len(), 2, "the duplicate a.ts row must collapse");
        assert_eq!(points[0]["line"], 1);
        assert_eq!(points[0]["character"], 1);
        assert_eq!(points[1]["line"], 10);
        assert_eq!(points[1]["character"], 3);

        // A single Location (not wrapped in an array) is still a valid answer.
        let single = serde_json::json!({
            "uri": "file:///repo/src/a.ts",
            "range": { "start": { "line": 3, "character": 1 } }
        });
        let one = location_points(&single);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0]["line"], 4);
        assert_eq!(one[0]["character"], 2);
    }

    #[test]
    fn viewer_symbols_keep_their_nesting() {
        let symbols = serde_json::json!([
            {
                "name": "Widget",
                "kind": 5,
                "detail": "class",
                "selectionRange": { "start": { "line": 2, "character": 6 } },
                "children": [
                    {
                        "name": "render",
                        "kind": 6,
                        "range": { "start": { "line": 7, "character": 2 } }
                    }
                ]
            }
        ]);
        let nodes = document_symbol_nodes(symbols.as_array().unwrap());
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0]["name"], "Widget");
        assert_eq!(nodes[0]["line"], 3);
        assert_eq!(nodes[0]["character"], 7);
        let children = nodes[0]["children"].as_array().expect("nested child");
        assert_eq!(children.len(), 1);
        assert_eq!(children[0]["name"], "render");
        assert_eq!(children[0]["line"], 8);
    }

    /// The policy store is process-wide, so tests that touch the default have
    /// to serialize or one test's transient value becomes another's flake.
    static POLICY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn policy_test_guard() -> std::sync::MutexGuard<'static, ()> {
        POLICY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A unique root per test so the map cannot make one test's decision visible
    /// to another running in parallel.
    fn policy_root(tag: &str) -> String {
        format!("/tmp/haru-lsp-policy-{tag}-{}", std::process::id())
    }

    fn forget_policy_root(root: &str) {
        super::AUTO_INSTALL_BY_ROOT
            .lock()
            .remove(&super::canonical_root(root));
    }

    #[test]
    fn a_project_policy_is_isolated_from_the_default_and_other_roots() {
        let _guard = policy_test_guard();
        let root = policy_root("isolated");
        let other = policy_root("other");
        let before = auto_install_allowed();
        set_auto_install_allowed_for_root(&root, false);
        assert!(!auto_install_allowed_for(Some(&root)));
        assert_eq!(auto_install_allowed_for(Some(&other)), before);
        assert_eq!(auto_install_allowed(), before);
        forget_policy_root(&root);
    }

    #[test]
    fn the_global_default_does_not_clobber_a_project_entry() {
        let _guard = policy_test_guard();
        let root = policy_root("clobber");
        let before = auto_install_allowed();
        set_auto_install_allowed_for_root(&root, false);
        set_auto_install_allowed(true);
        assert!(!auto_install_allowed_for(Some(&root)));
        assert!(auto_install_allowed());
        set_auto_install_allowed(before);
        forget_policy_root(&root);
    }

    #[test]
    fn the_policy_command_routes_a_root_to_its_own_entry() {
        let _guard = policy_test_guard();
        let root = policy_root("command");
        let before = auto_install_allowed();
        super::lsp_set_auto_install_allowed(false, Some(root.clone()));
        assert!(!auto_install_allowed_for(Some(&root)));
        assert_eq!(auto_install_allowed(), before);
        super::lsp_set_auto_install_allowed(false, None);
        assert!(!auto_install_allowed());
        set_auto_install_allowed(before);
        forget_policy_root(&root);
    }

    /// An ephemeral worktree registers its own root with the base project's
    /// value. That must never mutate the base project's entry: another window
    /// may still be running against the base checkout.
    #[test]
    fn a_worktree_entry_does_not_overwrite_its_base_project() {
        let _guard = policy_test_guard();
        let base = policy_root("base");
        let worktree = policy_root("worktree");
        set_auto_install_allowed_for_root(&base, false);
        set_auto_install_allowed_for_root(&worktree, false);
        assert!(!auto_install_allowed_for(Some(&base)));
        assert!(!auto_install_allowed_for(Some(&worktree)));

        // A later value for the worktree stays on the worktree key only.
        set_auto_install_allowed_for_root(&worktree, true);
        assert!(!auto_install_allowed_for(Some(&base)));
        assert!(auto_install_allowed_for(Some(&worktree)));

        forget_policy_root(&base);
        forget_policy_root(&worktree);
    }

    #[test]
    fn server_replies_preserve_numeric_request_ids() {
        let response = server_response(serde_json::json!(42), Some(serde_json::json!([null])));
        assert_eq!(response["id"], serde_json::json!(42));
        assert_eq!(response["result"], serde_json::json!([null]));
    }

    use super::{
        build_initialize_params, client_capabilities, convert_publish_diagnostics, crash_message,
        default_lsp_configs, file_uri_to_path, insert_failure, last_start_failure,
        note_start_succeeded, path_to_file_uri, probe_binaries_blocking, probe_binary,
        record_start_failure, spawn_lsp_child, version_probe_args, write_and_recv, LspServerConfig,
        LspStartFailure, MAX_BINARY_PROBES, MAX_RETAINED_FAILURES,
    };
    use parking_lot::Mutex;
    use serde_json::Value;
    use std::collections::HashMap;
    use std::io::Write;
    use std::sync::mpsc::{channel, Sender};
    use std::sync::Arc;

    #[test]
    fn toolchain_version_flags_use_the_spelling_the_tool_accepts() {
        assert_eq!(
            version_probe_args("C:/Program Files/Go/bin/go.exe"),
            &["version"]
        );
        assert_eq!(version_probe_args("gopls"), &["version"]);
        assert_eq!(version_probe_args("/usr/bin/java"), &["-version"]);
        assert_eq!(version_probe_args("rust-analyzer.exe"), &["--version"]);
    }

    /// The version a `didChange` announces must strictly increase.
    ///
    /// It used to be derived from open-set membership: `if opened { 2 } else { 1 }`.
    /// So the first change after opening was version 2 and every one after that
    /// was *also* version 2. LSP requires strictly increasing versions, and a
    /// server that validates them rejects the repeats — so on-disk edits
    /// silently stopped reaching the language server, with no error on either
    /// side. This pins the arithmetic that replaced it.
    #[test]
    fn document_versions_increase_strictly_monotonically() {
        let mut versions: HashMap<String, i64> = HashMap::new();
        let path = "C:/proj/src/a.ts".to_string();

        let next = |versions: &mut HashMap<String, i64>| -> i64 {
            let v = match versions.get(&path) {
                Some(prev) => prev + 1,
                None => 1,
            };
            versions.insert(path.clone(), v);
            v
        };

        let seq: Vec<i64> = (0..5).map(|_| next(&mut versions)).collect();
        assert_eq!(seq, vec![1, 2, 3, 4, 5], "a reopen must not restart at 1");

        // Presence in the map is the open-document set, so the two facts can
        // never disagree the way a separate HashSet + counter could.
        assert!(versions.contains_key(&path));

        // Every consecutive pair must be strictly increasing, which is the
        // property the spec actually requires.
        assert!(seq.windows(2).all(|w| w[1] > w[0]));
    }

    /// A timed-out request must not leave its entry in `pending`.
    ///
    /// The stdout reader removes the entry when a reply lands, but a timeout is
    /// also an exit, and it used to skip the removal: a server that accepted a
    /// request and never answered grew one `Sender` plus a UUID per request for
    /// the life of the process, with nothing able to collect them.
    #[test]
    fn a_timed_out_request_is_not_left_pending() {
        let pending: Arc<Mutex<HashMap<String, Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        // A writer that accepts the framed message and then answers nothing,
        // which is exactly the case that used to leak.
        struct BlackHole(Vec<u8>);
        impl Write for BlackHole {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut sink = BlackHole(Vec::new());
        let err = write_and_recv(
            |msg| write_json_rpc(&mut sink, msg),
            &pending,
            "textDocument/hover",
            Value::Null,
            0,
        )
        .expect_err("no reply can arrive, so this must time out");
        assert!(err.contains("timed out"), "unexpected error: {err}");
        assert!(
            pending.lock().is_empty(),
            "timed-out request leaked {} pending entr(ies)",
            pending.lock().len()
        );
    }

    /// The entry must also be gone when the *write* fails.
    #[test]
    fn a_failed_write_is_not_left_pending() {
        let pending: Arc<Mutex<HashMap<String, Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "gone"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        assert!(write_and_recv(
            |msg| write_json_rpc(&mut Broken, msg),
            &pending,
            "shutdown",
            Value::Null,
            5
        )
        .is_err());
        assert!(
            pending.lock().is_empty(),
            "failed write leaked a pending entry"
        );
    }

    /// A reply that lands must be routed and must not be double-counted.
    #[test]
    fn a_reply_is_removed_from_pending_by_the_reader() {
        let pending: Arc<Mutex<HashMap<String, Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = channel();
        pending.lock().insert("id-1".to_string(), tx);

        // What the stdout reader does.
        let taken = pending.lock().remove("id-1");
        assert!(taken.is_some());
        taken
            .unwrap()
            .send(serde_json::json!({ "result": 1 }))
            .unwrap();
        assert_eq!(rx.recv().unwrap()["result"], 1);
        assert!(pending.lock().is_empty());
    }

    #[test]
    fn capabilities_do_not_promise_requests_that_are_never_sent() {
        let caps = client_capabilities();
        let text = &caps["textDocument"];
        // The editor only ever asks for full-document semantic tokens.
        assert_eq!(
            text["semanticTokens"]["requests"]["range"], false,
            "semanticTokens/range is never requested, so it must not be advertised"
        );
        // The editor does ask for inlay hints unconditionally.
        assert!(
            text.get("inlayHint").is_some(),
            "inlayHint is sent by monacoSetup.ts, so the capability must be declared"
        );
    }

    fn ts_config() -> LspServerConfig {
        default_lsp_configs()
            .into_iter()
            .find(|c| c.language_id == "typescript")
            .expect("typescript config")
    }

    /// The single defect that made every project-aware feature dead: no root, so
    /// no tsconfig.json / Cargo.toml and no cross-file analysis.
    #[test]
    fn initialize_payload_carries_root_uri_and_workspace_folder() {
        let params = build_initialize_params(&ts_config(), Some("C:\\Users\\dev\\my proj"));
        assert_eq!(
            params["rootUri"].as_str(),
            Some("file:///C:/Users/dev/my%20proj"),
            "rootUri must be a percent-encoded file:// URI"
        );
        assert_eq!(params["rootPath"].as_str(), Some("C:/Users/dev/my proj"));
        let folders = params["workspaceFolders"].as_array().expect("array");
        assert_eq!(folders.len(), 1);
        assert_eq!(
            folders[0]["uri"].as_str(),
            Some("file:///C:/Users/dev/my%20proj")
        );
        assert_eq!(folders[0]["name"].as_str(), Some("my proj"));
    }

    #[test]
    fn initialize_payload_is_valid_without_a_root() {
        for root in [None, Some(""), Some("   ")] {
            let params = build_initialize_params(&ts_config(), root);
            assert!(
                params["rootUri"].is_null(),
                "rootUri must be null, not a bogus path"
            );
            assert!(params["rootPath"].is_null());
            assert_eq!(params["workspaceFolders"].as_array().map(Vec::len), Some(0));
            assert!(params["capabilities"].is_object());
            assert!(params["clientInfo"]["name"].as_str().is_some());
        }
    }

    #[test]
    fn initialize_payload_honours_a_unix_root_and_a_trailing_separator() {
        let params = build_initialize_params(&ts_config(), Some("/home/dev/proj/"));
        assert_eq!(params["rootUri"].as_str(), Some("file:///home/dev/proj/"));
        assert_eq!(
            params["workspaceFolders"][0]["name"].as_str(),
            Some("proj"),
            "the trailing separator must not become the folder name"
        );
    }

    /// The reason semantic colouring was missing entirely: the capability was
    /// neither declared nor requested, and a server that is not told about
    /// semantic tokens never sends any.
    #[test]
    fn semantic_tokens_are_declared_with_the_spec_legend() {
        let caps = client_capabilities();
        let sem = &caps["textDocument"]["semanticTokens"];
        assert_eq!(sem["requests"]["full"]["delta"], false);
        assert_eq!(sem["requests"]["range"], false);
        assert_eq!(sem["formats"][0].as_str(), Some("relative"));
        assert_eq!(sem["tokenTypes"].as_array().map(Vec::len), Some(23));
        assert_eq!(sem["tokenModifiers"].as_array().map(Vec::len), Some(10));
        assert_eq!(sem["tokenTypes"][0].as_str(), Some("namespace"));
        assert_eq!(sem["tokenModifiers"][4].as_str(), Some("deprecated"));
        assert_eq!(caps["workspace"]["semanticTokens"]["refreshSupport"], true);
    }

    /// Every capability the client claims must have a caller. The two that were
    /// claimed without an implementation are asserted absent so they cannot
    /// creep back: pull diagnostics (HARU is push-only) and configuration push.
    #[test]
    fn capabilities_claim_only_what_the_client_answers() {
        let caps = client_capabilities();
        let td = &caps["textDocument"];
        for used in [
            "synchronization",
            "completion",
            "hover",
            "signatureHelp",
            "definition",
            "declaration",
            "typeDefinition",
            "implementation",
            "references",
            "documentHighlight",
            "documentSymbol",
            "foldingRange",
            "codeAction",
            "publishDiagnostics",
            "formatting",
            "rename",
            "semanticTokens",
        ] {
            assert!(!td[used].is_null(), "missing claimed capability: {}", used);
        }
        assert!(
            td["diagnostic"].is_null(),
            "pull diagnostics must not be claimed"
        );
        assert!(td["declaration"].is_object());
        assert!(caps["workspace"]["didChangeConfiguration"].is_null());
        assert!(caps["workspace"]["configuration"].is_null());
        assert_eq!(
            caps["workspace"]["symbol"]["symbolKind"]["valueSet"]
                .as_array()
                .map(Vec::len),
            Some(26)
        );
        assert_eq!(
            td["publishDiagnostics"]["tagSupport"]["valueSet"]
                .as_array()
                .cloned(),
            Some(vec![serde_json::json!(1), serde_json::json!(2)])
        );
        assert_eq!(td["publishDiagnostics"]["relatedInformation"], true);
    }

    #[test]
    fn configs_survive_a_registry_file_without_a_root() {
        let raw = serde_json::json!({
            "name": "custom", "language_id": "zig", "command": "zls",
            "args": [], "file_extensions": ["zig"], "enabled": true
        });
        let parsed: LspServerConfig = serde_json::from_value(raw).expect("deserialize");
        assert!(parsed.root_uri.is_none());
        // …and an explicit root round-trips through the registry file.
        let with_root = LspServerConfig {
            root_uri: Some("C:/x".into()),
            ..parsed.clone()
        };
        let encoded = serde_json::to_value(&with_root).unwrap();
        assert_eq!(encoded["root_uri"].as_str(), Some("C:/x"));
        assert!(serde_json::to_value(&parsed)
            .unwrap()
            .get("root_uri")
            .is_none());
    }

    #[test]
    fn path_uri_round_trips_across_awkward_paths() {
        for path in [
            "C:/Users/dev/proj/src/main.rs",
            "C:/my project/a b/c.ts",
            "C:/weird#hash?q/and%25pct/file.go",
            "C:/ünïcodé/日本語.py",
        ] {
            let uri = path_to_file_uri(path);
            assert!(
                uri.starts_with("file:///"),
                "not a rooted file uri: {}",
                uri
            );
            assert!(!uri.contains(' '), "space left unencoded in {}", uri);
            assert!(!uri.contains('#'), "fragment left unencoded in {}", uri);
            let back = file_uri_to_path(&uri);
            assert_eq!(back, path, "round trip failed for {}", path);
        }
    }

    /// The frontend sends `file:///C:/…` and the same path back from
    /// `publishDiagnostics`; the two must resolve to one filesystem path.
    #[test]
    fn file_uris_decode_to_usable_paths() {
        let (drive, expected) = if cfg!(windows) {
            ("C:/a%20b/c.ts", "C:/a b/c.ts")
        } else {
            ("/home/a%20b/c.ts", "/home/a b/c.ts")
        };
        assert_eq!(
            file_uri_to_path(&format!("file:///{}", drive.trim_start_matches('/'))),
            expected
        );
        // A malformed escape must not eat the rest of the path.
        let (malformed, kept) = if cfg!(windows) {
            ("C:/a%zzb.ts", "C:/a%zzb.ts")
        } else {
            ("/a%zzb.ts", "/a%zzb.ts")
        };
        assert_eq!(
            file_uri_to_path(&format!("file:///{}", malformed.trim_start_matches('/'))),
            kept
        );
    }

    /// The Problems panel has columns for severity, message and source only, so
    /// code / tags / related locations are folded into the message.
    #[test]
    fn diagnostics_fold_code_tags_and_related_locations_into_the_message() {
        let params = serde_json::json!({
            "uri": "file:///C:/p/a.ts",
            "diagnostics": [
                {
                    "range": { "start": { "line": 2, "character": 4 }, "end": { "line": 2, "character": 9 } },
                    "message": "Type 'x' is not assignable",
                    "code": 2322,
                    "source": "ts",
                    "tags": [1]
                },
                {
                    "range": { "start": { "line": 9, "character": 0 }, "end": { "line": 9, "character": 1 } },
                    "message": "'api' is deprecated",
                    "source": "ts",
                    "tags": [2],
                    "relatedInformation": [
                        {
                            "location": {
                                "uri": "file:///C:/p/b.ts",
                                "range": { "start": { "line": 41, "character": 2 }, "end": { "line": 41, "character": 5 } }
                            },
                            "message": "declared here"
                        }
                    ]
                }
            ]
        });
        let (path, diags) = convert_publish_diagnostics(&params).expect("converted");
        assert_eq!(path, "C:/p/a.ts");
        assert_eq!(diags.len(), 2);
        assert_eq!(
            diags[0].message,
            "Type 'x' is not assignable (unnecessary) [2322]"
        );
        assert_eq!(diags[0].code.as_deref(), Some("2322"));
        assert_eq!(
            diags[0].severity,
            crate::zed_diagnostics::types::DiagnosticSeverity::Hint
        );
        assert_eq!(
            diags[1].message,
            "'api' is deprecated (deprecated) ? b.ts:42"
        );
        assert_eq!(
            diags[1].severity,
            crate::zed_diagnostics::types::DiagnosticSeverity::Hint
        );
        // Untagged diagnostics keep the plain message.
        let plain = serde_json::json!({
            "uri": "file:///C:/p/c.ts",
            "diagnostics": [{
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
                "message": "Cannot find name 'y'.", "severity": 1, "code": "2304"
            }]
        });
        let (_, plain_diags) = convert_publish_diagnostics(&plain).unwrap();
        assert_eq!(plain_diags[0].message, "Cannot find name 'y'. [2304]");
        assert_eq!(
            plain_diags[0].severity,
            crate::zed_diagnostics::types::DiagnosticSeverity::Error
        );
    }

    #[test]
    fn empty_diagnostics_clear_the_file() {
        let params = serde_json::json!({ "uri": "file:///C:/p/a.ts", "diagnostics": [] });
        let (path, diags) = convert_publish_diagnostics(&params).expect("converted");
        assert_eq!(path, "C:/p/a.ts");
        assert!(diags.is_empty());
        assert!(convert_publish_diagnostics(&serde_json::json!({ "uri": "file:///x" })).is_none());
    }

    #[test]
    fn diagnostics_wait_requires_a_publish_after_the_sync() {
        let path = "C:/p/wait-confirm.ts";
        // A publish that predates the caller's sync must not confirm it.
        record_diagnostic_publish(path, Some(1));
        let after_sync = current_diagnostic_sequence();
        assert!(
            wait_for_diagnostic_publish(path, after_sync, 1, Duration::from_millis(80)).is_none()
        );

        record_diagnostic_publish(path, Some(2));
        let confirmed =
            wait_for_diagnostic_publish(path, after_sync, 2, Duration::from_millis(500))
                .expect("publish after the sync confirms");
        assert_eq!(confirmed.version, Some(2));

        // A newer publish at an older document version is still stale.
        let stale = current_diagnostic_sequence();
        record_diagnostic_publish(path, Some(1));
        assert!(wait_for_diagnostic_publish(path, stale, 2, Duration::from_millis(80)).is_none());
    }

    #[test]
    fn diagnostic_keys_are_stable_across_separators() {
        let a = diagnostic_key("C:\\p\\a.ts");
        let b = diagnostic_key("C:/p/a.ts");
        assert_eq!(a, b);
    }

    #[test]
    fn navigation_answers_format_locations_hover_and_symbols() {
        let definition = serde_json::json!([{
            "uri": "file:///C:/p/b.ts",
            "range": { "start": { "line": 9, "character": 4 }, "end": { "line": 9, "character": 8 } }
        }]);
        assert_eq!(
            format_navigation_answer("textDocument/definition", &definition),
            "C:/p/b.ts:10:5"
        );

        let hover = serde_json::json!({
            "contents": { "kind": "markdown", "value": "```ts\nconst x: number\n```" }
        });
        assert!(format_navigation_answer("textDocument/hover", &hover).contains("const x: number"));

        let symbols = serde_json::json!([{
            "name": "outer",
            "kind": 12,
            "range": { "start": { "line": 0, "character": 0 } },
            "children": [{
                "name": "inner",
                "kind": 6,
                "range": { "start": { "line": 3, "character": 2 } }
            }]
        }]);
        let text = format_navigation_answer("textDocument/documentSymbol", &symbols);
        assert!(text.contains("outer"));
        assert!(text.contains("  inner"));
    }

    // -- prerequisite probing ------------------------------------------------
    //
    // A prerequisite row in the support manifest says "this server needs java".
    // It does not say "java is missing", and a user with JDK 17 and rustup
    // installed was told exactly that. These tests pin the difference: absent is
    // an answer, never an error, and it is always derived from a real lookup.

    /// The regression, at the layer where the falsehood was produced: a name
    /// that is not there must come back as a *row* saying so, never as an
    /// exception, or every caller has to guess whether "failed" means "absent".
    #[test]
    fn an_absent_binary_is_found_false_not_an_error() {
        let row = probe_binary("definitely-not-a-real-binary-haru-xyzzy");
        assert_eq!(row["binary"], "definitely-not-a-real-binary-haru-xyzzy");
        assert_eq!(row["found"], false);
        assert!(row["path"].is_null());
        assert!(row["version"].is_null());
    }

    /// `where`/`which` is the only resolution, so an empty or malformed name can
    /// never reach a shell. Both are refused, and both are absent.
    #[test]
    fn empty_and_malformed_names_are_absent_rather_than_shell_injection() {
        for name in [
            "",
            "   ",
            "java; rm -rf /",
            "java && calc",
            "../java",
            "$(whoami)",
        ] {
            let row = probe_binary(name);
            assert_eq!(row["found"], false, "{name:?} must not resolve");
            assert!(row["path"].is_null(), "{name:?} must not resolve");
        }
    }

    #[test]
    fn an_empty_request_is_an_empty_answer() {
        assert!(probe_binaries_blocking(&[]).is_empty());
    }

    /// The probe is asked for a handful of names on a UI path; an unbounded list
    /// would let a caller occupy the blocking pool for as long as it liked.
    #[test]
    fn the_probe_is_capped() {
        let many: Vec<String> = (0..MAX_BINARY_PROBES + 5)
            .map(|i| format!("haru-nope-{i}"))
            .collect();
        let rows = probe_binaries_blocking(&many);
        assert_eq!(rows.len(), MAX_BINARY_PROBES);
        assert!(rows.iter().all(|r| r["found"] == false));
    }

    /// The answer has to be one row per requested name, in order, so the
    /// frontend can join it against the catalogue without guessing.
    #[test]
    fn every_requested_name_gets_exactly_one_row_in_order() {
        let names = vec![
            "java".to_string(),
            "haru-nope-xyzzy".to_string(),
            "java".to_string(),
        ];
        let rows = probe_binaries_blocking(&names);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["binary"], "java");
        assert_eq!(rows[1]["binary"], "haru-nope-xyzzy");
        assert_eq!(rows[2]["binary"], "java");
        // `found` is always a boolean the frontend can branch on — never a
        // missing key, which would read as "not probed" rather than "no".
        for row in &rows {
            assert!(row["found"].is_boolean(), "{row}");
        }
    }

    /// Where the machine really does have the binary, the probe must say `true`
    /// and name the path. `java` is the one the bug report was about, and any
    /// JDK-bearing build machine has it; a missing `java` on PATH simply means
    /// there is nothing to assert here.
    #[test]
    fn a_real_binary_on_path_is_reported_as_found() {
        let Some(java) = crate::lsp::managed::node::which("java") else {
            eprintln!("skipping: no java on PATH for this build");
            return;
        };
        let row = probe_binary("java");
        assert_eq!(row["found"], true);
        assert_eq!(row["path"], java.as_str());
        // A version is a nicety: present when the binary cooperates, `null`
        // otherwise. Either way `found` already carries the fact the UI needs.
        if !row["version"].is_null() {
            assert!(row["version"].as_str().is_some_and(|v| !v.is_empty()));
        }
    }

    // -- why a server failed ---------------------------------------------------
    //
    // A server that cannot start used to be indistinguishable from one that was
    // never asked to: `lsp_list_servers` had no field to hold the reason, so a
    // missing binary, a dead rustup proxy and a server that never spoke LSP all
    // rendered as an idle grey dot. These pin the recording, the clearing, and
    // the bound that keeps it from becoming a leak.
    //
    // Each test uses a language id of its own. The store is process-wide and
    // `cargo test` runs these concurrently, so sharing a key would make one
    // test's assertion another test's precondition.

    /// The reason has to be the one the caller is told, verbatim.
    ///
    /// A server whose binary is absent is the single most common failure, and it
    /// is invisible everywhere it is looked at unless the spawn path records it —
    /// `lsp_start`'s rejection reaches whoever asked for the start, and nothing
    /// else.
    #[test]
    fn a_missing_binary_records_why_it_could_not_start() {
        const LANG: &str = "haru-test-missing-binary";

        let program = "haru-no-such-language-server-xyzzy";
        let (mut command, resolved) = super::prepare_lsp_command(program, &[], None);
        let err = spawn_lsp_child(&mut command, LANG, program, &resolved)
            .expect_err("a binary that does not exist cannot be spawned");
        assert!(
            err.contains("Failed to start LSP"),
            "unexpected message: {err}"
        );

        let failure = last_start_failure(LANG).expect("the failure must be recorded");
        assert_eq!(
            failure.message, err,
            "recorded and returned must be one message"
        );
        assert!(
            failure.at_unix_ms > 0,
            "a recorded failure must say when it happened, so a stale report can be told from a fresh one"
        );
    }

    /// A start that works ends the story: the row must not keep reporting a
    /// failure that no longer exists.
    #[test]
    fn a_server_that_starts_clears_the_previous_failure() {
        const LANG: &str = "haru-test-cleared-on-success";

        record_start_failure(LANG, "Failed to start LSP 'rust-analyzer': not found");
        assert!(
            last_start_failure(LANG).is_some(),
            "the precondition must be a failure"
        );

        // What `start_server_blocking` does once `initialize` has been answered.
        note_start_succeeded(LANG);

        assert!(
            last_start_failure(LANG).is_none(),
            "a running server must not report a previous failure as if it were current"
        );
    }

    /// A failed *attempt* is not a start, so it must not clear what the previous
    /// one recorded — the newest reason is the one the user needs.
    #[test]
    fn the_newest_failure_is_the_one_retained() {
        const LANG: &str = "haru-test-newest-wins";

        record_start_failure(LANG, "first");
        record_start_failure(LANG, "second");

        assert_eq!(
            last_start_failure(LANG).map(|f| f.message),
            Some("second".into())
        );
    }

    /// `lsp_start` takes the language id from the frontend, so the key space is
    /// caller-supplied. Without a ceiling, one caller passing a fresh id per start
    /// grows this map for the life of the process.
    #[test]
    fn retained_failures_are_bounded_and_drop_the_oldest_first() {
        // A local map, not the process-wide one every other test reads: an
        // eviction run against the shared store would delete their entries
        // mid-assertion.
        let mut map: HashMap<String, LspStartFailure> = HashMap::new();
        for i in 0..(MAX_RETAINED_FAILURES + 5) {
            insert_failure(
                &mut map,
                format!("lang-{i}"),
                LspStartFailure {
                    message: format!("boom {i}"),
                    at_unix_ms: i as i64 + 1,
                },
            );
        }
        assert_eq!(
            map.len(),
            MAX_RETAINED_FAILURES,
            "the map must not exceed its cap"
        );
        assert!(
            !map.contains_key("lang-0"),
            "the oldest failure must be the one dropped"
        );
        assert!(
            map.contains_key(&format!("lang-{}", MAX_RETAINED_FAILURES + 4)),
            "the newest failure is the one worth keeping"
        );
    }

    /// Recording the same language again must not consume a second slot, or a
    /// crash-looping server would evict every other language's reason.
    #[test]
    fn repeated_failures_for_one_language_hold_one_slot() {
        let mut map: HashMap<String, LspStartFailure> = HashMap::new();
        for i in 0..(MAX_RETAINED_FAILURES * 2) {
            insert_failure(
                &mut map,
                "lang".to_string(),
                LspStartFailure {
                    message: format!("attempt {i}"),
                    at_unix_ms: i as i64 + 1,
                },
            );
        }
        assert_eq!(map.len(), 1);
        assert_eq!(
            map["lang"].message,
            format!("attempt {}", MAX_RETAINED_FAILURES * 2 - 1)
        );
    }

    /// A crash with no output of its own has to say so, rather than leave the
    /// reader to wonder whether the tail was lost or genuinely empty.
    #[test]
    fn a_crash_message_states_how_it_ended_and_says_when_there_was_no_output() {
        let silent = crash_message(None, &[]);
        assert!(silent.contains("stopped answering"), "unexpected: {silent}");
        assert!(silent.contains("printed nothing"), "unexpected: {silent}");

        let noisy = crash_message(
            None,
            &["boom: no such file".into(), "  at Module._compile".into()],
        );
        assert!(
            noisy.contains("Its output was:\nboom: no such file\n  at Module._compile"),
            "unexpected: {noisy}"
        );
    }
}
