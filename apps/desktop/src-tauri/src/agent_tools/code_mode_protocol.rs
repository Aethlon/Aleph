//! Code Mode protocol, tool catalog and call resolution.
//!
//! Code Mode runs a JavaScript/TypeScript script in a Node subprocess. The
//! script never owns tool execution: every `haru.*` call is a JSON-lines RPC
//! request to the Rust host, which resolves it against [`TOOL_CATALOG`], runs
//! the callback and sends the result back. That keeps the eventual permission
//! gate in Rust, where the rest of the tool router already lives.
//!
//! # Wire format
//!
//! Runner -> host lines are prefixed with a per-run random token so a script's
//! own `console.log` output can never forge a protocol message:
//!
//! ```text
//! 4f2c… {"type":"call","id":1,"tool":"haru.read","args":{"path":"src/lib.rs"}}
//! 4f2c… {"type":"done","ok":true}
//! ```
//!
//! Host -> runner lines are bare JSON written to the child's stdin:
//!
//! ```text
//! {"type":"result","id":1,"ok":true,"value":"…"}
//! ```
//!
//! The runner forwards calls in order and resolves each promise when its
//! matching `result` arrives. Rust executes one call at a time, so a script can
//! interleave reads but not observe out-of-order results.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// Bumped when the host/runner message shape changes.
pub const PROTOCOL_VERSION: u32 = 1;

/// Default cap on the text returned to the model.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 200 * 1024;

/// A script is a source file, not a prompt attachment. Refuse absurd inputs
/// before they are written to a temp file.
pub const MAX_SCRIPT_BYTES: usize = 2 * 1024 * 1024;

/// `timeout_secs == 0` means "use the default".
pub const DEFAULT_TIMEOUT_SECS: u64 = 60;

/// Hard ceiling for the overall run, including all tool calls.
pub const MAX_TIMEOUT_SECS: u64 = 3600;

/// Which language a Code Mode script is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptLanguage {
    JavaScript,
    TypeScript,
}

impl ScriptLanguage {
    /// Accept the names a model or UI is likely to send. Anything else is
    /// refused instead of falling through to a shell.
    pub fn parse(raw: &str) -> Result<Self, CodeModeError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "javascript" | "js" | "node" | "mjs" | "cjs" => Ok(Self::JavaScript),
            "typescript" | "ts" => Ok(Self::TypeScript),
            other => Err(CodeModeError::UnsupportedLanguage(other.to_string())),
        }
    }

    /// Extension for the temporary script file. `.mjs` makes JavaScript ESM
    /// regardless of any package.json near the project, so top-level await is
    /// always available.
    pub fn file_extension(self) -> &'static str {
        match self {
            Self::JavaScript => "mjs",
            Self::TypeScript => "ts",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::JavaScript => "javascript",
            Self::TypeScript => "typescript",
        }
    }
}

/// Side of the child process a chunk of script output came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputStream {
    Stdout,
    Stderr,
}

/// A message emitted by the Node runner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunnerMessage {
    /// Sent once, after the stdin result channel is wired.
    Ready { version: u32 },
    /// The script called `haru.*`.
    Call {
        id: u64,
        tool: String,
        #[serde(default)]
        args: Value,
    },
    /// A chunk of script stdout/stderr. The runner captures both streams and
    /// forwards them as protocol messages so a partial `process.stdout.write`
    /// cannot corrupt the line framing.
    Out { stream: OutputStream, text: String },
    /// The script finished (successfully or with a thrown error).
    Done {
        #[serde(default)]
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// A message emitted by the Rust host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    Result {
        id: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

impl HostMessage {
    pub fn encode(&self) -> Result<String, CodeModeError> {
        let mut line = serde_json::to_string(self)
            .map_err(|e| CodeModeError::Protocol(format!("could not encode host message: {e}")))?;
        line.push('\n');
        Ok(line)
    }
}

/// Parse a line of child stdout. Returns `Ok(None)` for ordinary output that
/// arrived without the run token (for example a V8 warning written before the
/// runner replaces the stream), so the caller can keep it as script output.
pub fn parse_runner_line(line: &str, token: &str) -> Result<Option<RunnerMessage>, CodeModeError> {
    if token.is_empty() {
        return Err(CodeModeError::Protocol(
            "protocol token must not be empty".to_string(),
        ));
    }
    let Some(rest) = line.strip_prefix(token) else {
        return Ok(None);
    };
    let Some(payload) = rest.strip_prefix(' ') else {
        return Err(CodeModeError::Protocol(
            "malformed protocol line: missing space after token".to_string(),
        ));
    };
    if payload.trim().is_empty() {
        return Err(CodeModeError::Protocol(
            "malformed protocol line: empty payload".to_string(),
        ));
    }
    serde_json::from_str(payload)
        .map(Some)
        .map_err(|e| CodeModeError::Protocol(format!("invalid runner message: {e}")))
}

/// Parse a host message. Used by the protocol tests and by any future
/// out-of-process host; the Rust runner itself only encodes.
pub fn parse_host_line(line: &str) -> Result<HostMessage, CodeModeError> {
    serde_json::from_str(line)
        .map_err(|e| CodeModeError::Protocol(format!("invalid host message: {e}")))
}

/// Every tool a Code Mode script may invoke through `haru.tool`, plus the
/// canonical targets of the `haru.*` helpers.
///
/// Deliberately a curated subset of the main tool router: lifecycle tools are
/// absent (a Code Mode script is already inside a turn), and an unknown name is
/// denied here before the callback is reached. The one deliberate exception is
/// `swarm_batch`: it is the batch swarm scheduler, which lives in the host
/// process and routes each of its items through the supervised `delegate_task`
/// path (permissions, session and supervision board included) rather than being
/// a plain router tool. Adding a tool to the router does not silently add it to
/// Code Mode; adding it here is the explicit grant.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub required: &'static [&'static str],
    pub optional: &'static [&'static str],
    /// Writes files, memory or the working tree, or starts a process. The
    /// callback can use this to choose a stricter permission class.
    pub read_only: bool,
}

impl ToolSpec {
    fn accepts(&self, key: &str) -> bool {
        self.required.contains(&key) || self.optional.contains(&key)
    }
}

/// Canonical tool names Code Mode understands. Argument names match the
/// schemas in `swarm::llm::default_tool_schemas` / `static_runtime_tool_schemas`.
pub const TOOL_CATALOG: &[ToolSpec] = &[
    ToolSpec {
        name: "view_file",
        description: "Read a file, optionally starting at a 1-based line offset.",
        required: &["path"],
        optional: &["offset", "limit"],
        read_only: true,
    },
    ToolSpec {
        name: "view_file_range",
        description: "Read an inclusive 1-based line range from a file.",
        required: &["path"],
        optional: &["start_line", "end_line"],
        read_only: true,
    },
    ToolSpec {
        name: "read_lines",
        description: "Read a numbered line range from a file.",
        required: &["path"],
        optional: &["start_line", "end_line"],
        read_only: true,
    },
    ToolSpec {
        name: "batch_read",
        description: "Read up to six files or line ranges in one call.",
        required: &["files"],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "list_dir",
        description: "List a directory inside the project.",
        required: &[],
        optional: &["path"],
        read_only: true,
    },
    ToolSpec {
        name: "grep_search",
        description: "Plain literal line search across the project.",
        required: &["pattern"],
        optional: &["path", "case_sensitive", "max_matches"],
        read_only: true,
    },
    ToolSpec {
        name: "rg_search",
        description: "ripgrep-backed content search with globs and regex support.",
        required: &["query"],
        optional: &[
            "path",
            "regex",
            "case_sensitive",
            "whole_word",
            "include_globs",
            "exclude_globs",
            "max_results",
        ],
        read_only: true,
    },
    ToolSpec {
        name: "find_files",
        description: "Find files whose name contains a substring.",
        required: &["pattern"],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "write_to_file",
        description: "Write full contents to a file, creating parent directories.",
        required: &["path", "content"],
        optional: &[],
        read_only: false,
    },
    ToolSpec {
        name: "apply_patch",
        description: "Apply a SEARCH/REPLACE patch to one file.",
        required: &["path", "patch"],
        optional: &[],
        read_only: false,
    },
    ToolSpec {
        name: "edit_file",
        description: "Replace exact text inside one file (preferred over edit_lines).",
        required: &["path", "old_text", "new_text"],
        optional: &["replace_all"],
        read_only: false,
    },
    ToolSpec {
        name: "edit_lines",
        description: "Replace an inclusive line range with new content.",
        required: &["path", "new_content"],
        optional: &["start_line", "end_line"],
        read_only: false,
    },
    ToolSpec {
        name: "apply_multi_patch",
        description: "Apply up to eight independent SEARCH/REPLACE patches.",
        required: &["patches"],
        optional: &[],
        read_only: false,
    },
    ToolSpec {
        name: "run_command",
        description: "Run a shell command in the project and capture its output.",
        required: &["command"],
        optional: &["timeout_secs", "background"],
        read_only: false,
    },
    ToolSpec {
        name: "remote",
        description: "List, test, execute, SFTP, or forward on a user-configured SSH server. Credentials stay encrypted.",
        required: &["op"],
        optional: &[
            "server",
            "command",
            "timeout_secs",
            "path",
            "remote_path",
            "local_path",
            "bind_port",
            "target_host",
            "target_port",
            "forward_id",
        ],
        read_only: false,
    },
    ToolSpec {
        name: "env",
        description: "List environment keys with filled/empty status, or check one key. Values are never returned.",
        required: &["op"],
        optional: &["key"],
        read_only: true,
    },
    ToolSpec {
        name: "git_status",
        description: "Working-tree status for every tracked file.",
        required: &[],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "git_diff",
        description: "Diffstat of the working tree, optionally narrowed to a path.",
        required: &[],
        optional: &["path"],
        read_only: true,
    },
    ToolSpec {
        name: "check_diagnostics",
        description: "Cached LSP/editor diagnostics for this checkout, with optional file-specific server warmup.",
        required: &[],
        optional: &["path"],
        read_only: true,
    },
    ToolSpec {
        name: "lsp_definition",
        description: "Resolve the definition at a 1-based line/character.",
        required: &["path", "line", "character"],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "lsp_references",
        description: "Find references to the symbol at a 1-based line/character.",
        required: &["path", "line", "character"],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "lsp_hover",
        description: "Read the hover/type information at a 1-based line/character.",
        required: &["path", "line", "character"],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "lsp_document_symbols",
        description: "List the symbols declared in one file.",
        required: &["path"],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "world_status",
        description: "Read-only view of running sessions and pipelines.",
        required: &[],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "world_board",
        description: "Read-only view of agents, claims and recent activity.",
        required: &[],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "memory_search",
        description: "Search project memory (facts, plans, episodes).",
        required: &["query"],
        optional: &["limit"],
        read_only: true,
    },
    ToolSpec {
        name: "memory_overview",
        description: "Counts of what the memory subsystem knows about the project.",
        required: &[],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "memory_graph",
        description: "Query the code knowledge graph around a known focus.",
        required: &[],
        optional: &["focus", "query", "depth"],
        read_only: true,
    },
    ToolSpec {
        name: "graph_search",
        description: "Free-text search over the code knowledge graph.",
        required: &["query"],
        optional: &["limit"],
        read_only: true,
    },
    ToolSpec {
        name: "vanta",
        description: "Vanta repo intelligence for planning, edits and impact: status, map, world, search, context, blast, path and graph notes.",
        required: &["op"],
        optional: &[
            "query",
            "symbol",
            "node",
            "from",
            "to",
            "depth",
            "limit",
            "include_content",
            "body",
            "kind",
            "label",
            "file",
            "line",
            "status",
            "id",
            "author",
        ],
        read_only: false,
    },
    ToolSpec {
        name: "vanta_memory",
        description: "Code-aware durable memory: remember, recall, feedback, forget, tree.",
        required: &["op"],
        optional: &[
            "text",
            "kind",
            "scope",
            "query",
            "id",
            "confidence",
            "links",
            "limit",
            "include_retracted",
        ],
        read_only: false,
    },
    ToolSpec {
        name: "vanta_note",
        description: "Commit-able notes about a project file: write, list, read, retract.",
        required: &["op"],
        optional: &[
            "file",
            "symbol",
            "body",
            "kind",
            "evidence",
            "confidence",
            "id",
            "query",
            "limit",
        ],
        read_only: false,
    },
    ToolSpec {
        name: "save_memory_item",
        description: "Persist a key/value memory item for the project.",
        required: &["key", "value"],
        optional: &[],
        read_only: false,
    },
    ToolSpec {
        name: "todo_write",
        description: "Replace the live per-session todo checklist shown beside the composer.",
        required: &["todos"],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "dependencies",
        description: "Query the indexed dependency graph.",
        required: &[],
        optional: &["direction", "path", "symbol"],
        read_only: true,
    },
    ToolSpec {
        name: "search_web",
        description: "Search the public web via keyless multi-engine + technical vertical consensus; snippets and excerpts are untrusted data.",
        required: &["query"],
        optional: &["mode", "max_results", "enrich"],
        read_only: true,
    },
    ToolSpec {
        name: "prototype.context",
        description: "Read one agent-designed UI component from .haru/components/<id> with every file, hashes and Vanta symbols when available.",
        required: &["componentId"],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "prototype.search",
        description: "Rank the project's UI components for a free-text query by name, description, paths and symbols.",
        required: &["query"],
        optional: &["limit"],
        read_only: true,
    },
    ToolSpec {
        name: "prototype.patch.plan",
        description: "Resolve deterministic style or prop edits inside one component file and persist a hash-bound plan; does not modify the component.",
        required: &["componentId", "file", "changes"],
        optional: &["expectedHash"],
        read_only: true,
    },
    ToolSpec {
        name: "prototype.patch.apply",
        description: "Apply a persisted prototype plan after revalidating hashes; keeps a backup and goes through the approval gate.",
        required: &["planId"],
        optional: &[],
        read_only: false,
    },
    ToolSpec {
        name: "prototype.validate",
        description: "Run bounded offline syntax and structure checks on a component's files and return typed pass/warn/fail/skipped rows.",
        required: &["componentId"],
        optional: &[],
        read_only: true,
    },
    ToolSpec {
        name: "quality.check",
        description: "Run the baseline-aware quality gate over the checkout and return the typed report (cycles, boundaries, tokens, size, validators, affected tests).",
        required: &[],
        optional: &["scope", "paths"],
        read_only: true,
    },
    ToolSpec {
        name: "swarm_batch",
        description: "Durable, keyed batch of supervised delegate_task workers, scoped by project directory and calling thread: submit, status, results, retry, cancel, list, drain. Bounded concurrency, idempotent keyed batches, exact reconciliation against the supervision board. `drain` keeps reconciling and dispatching inside the call until the batch is terminal or timeout_ms expires (bounded by the script deadline) and returns resumable state on timeout. Item kind is a delegate kind (research, edit, verify, pr, bug) or an explicit micro/pure kind (micro, pure, research:micro, read:pure, …): marked read-only kinds get the restricted pure tool schema, micro/pure are prompt-only with no tools. An item may pin its worker model with optional provider/model (validated against configured providers; the same pin is reused on retries).",
        required: &[],
        optional: &["op", "key", "items", "concurrency", "max_retries", "item", "limit", "timeout_ms"],
        // Not a direct mutation of this checkout: every item runs as its own
        // supervised worker in its own dispatch, gated like any delegate_task.
        read_only: false,
    },
];

/// Documentation for the ergonomic helpers the runner injects as `haru`.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct AliasSpec {
    pub name: &'static str,
    /// Canonical tools the helper may choose between, depending on its
    /// arguments. Empty for `haru.tool`, which names a catalog tool directly.
    pub maps_to: &'static [&'static str],
    pub description: &'static str,
}

pub const ALIASES: &[AliasSpec] = &[
    AliasSpec {
        name: "haru.read",
        maps_to: &["view_file", "view_file_range"],
        description: "Read a file. Pass {start_line,end_line} for a range, or {offset,limit}.",
    },
    AliasSpec {
        name: "haru.search",
        maps_to: &["rg_search"],
        description: "Search project contents; args are rg_search's query/path/globs/regex.",
    },
    AliasSpec {
        name: "haru.list",
        maps_to: &["list_dir"],
        description:
            "List a directory as an array (default '.'); large listings expose total/returned/truncated.",
    },
    AliasSpec {
        name: "haru.write",
        maps_to: &["write_to_file"],
        description: "Write a whole file through the write tool.",
    },
    AliasSpec {
        name: "haru.edit",
        maps_to: &["edit_file"],
        description: "Replace exact text in one file: {path, old_text, new_text, replace_all?}.",
    },
    AliasSpec {
        name: "haru.run",
        maps_to: &["run_command"],
        description: "Run a shell command; resolves {ok, exit_code, output}.",
    },
    AliasSpec {
        name: "haru.git",
        maps_to: &["git_status", "git_diff"],
        description: "Git helpers: haru.git('status') or haru.git('diff', {path}).",
    },
    AliasSpec {
        name: "haru.diagnostics",
        maps_to: &["check_diagnostics"],
        description: "Read LSP diagnostics, optionally for one path.",
    },
    AliasSpec {
        name: "haru.lsp",
        maps_to: &[
            "lsp_definition",
            "lsp_references",
            "lsp_hover",
            "lsp_document_symbols",
        ],
        description:
            "LSP helpers: haru.lsp('definition'|'references'|'hover'|'symbols', {path, line, character}).",
    },
    AliasSpec {
        name: "haru.swarm",
        maps_to: &["swarm_batch"],
        description:
            "Batch swarm scheduler scoped to this project and thread: haru.swarm({op:'submit', key, items, concurrency?, max_retries?}) plus status/results/retry/cancel/list/drain. `drain` waits inside the call (bounded by timeout_ms and the script deadline) until the batch finishes, returning resumable state on timeout. Items may pin a worker model with optional provider/model (validated against configured providers; reused on retries) and may opt into the micro profile with an explicit marked kind (micro, pure, research:micro, read:pure, …).",
    },
    AliasSpec {
        name: "haru.tool",
        maps_to: &[],
        description:
            "Call any canonical tool in this catalog by name: haru.tool('view_file', args).",
    },
];

/// A tool call after alias normalization and catalog validation.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedCall {
    /// The name the script used, e.g. `haru.read`.
    pub requested: String,
    /// The canonical tool to execute, e.g. `view_file_range`.
    pub tool: String,
    /// Arguments in the canonical tool's own schema.
    pub args: Value,
    pub read_only: bool,
}

pub fn find_tool(name: &str) -> Option<&'static ToolSpec> {
    TOOL_CATALOG.iter().find(|tool| tool.name == name)
}

/// Resolve a runner call against the catalog.
///
/// The returned `tool` is always a canonical catalog name and `args` is always
/// a JSON object. Alias helpers get their own argument validation here so a
/// typo such as `haru.read(path, {startLine: 4})` is reported as an unknown
/// argument instead of silently reading the whole file.
pub fn resolve_call(tool: &str, args: Value) -> Result<ResolvedCall, CodeModeError> {
    let args = object_args(tool, args)?;
    match tool {
        "haru.read" => resolve_read(args),
        "haru.search" => resolve_search(args),
        "haru.list" => resolve_list(args),
        "haru.write" => resolve_write(args),
        "haru.edit" => resolve_edit(args),
        "haru.run" => resolve_run(args),
        "haru.git" => resolve_git(args),
        "haru.diagnostics" => resolve_diagnostics(args),
        "haru.lsp" => resolve_lsp(args),
        "haru.swarm" => resolve_swarm("haru.swarm", args),
        "swarm_batch" => resolve_swarm("swarm_batch", args),
        other if other.starts_with("haru.") => Err(CodeModeError::UnknownTool(other.to_string())),
        canonical => resolve_canonical(canonical, args),
    }
}

fn object_args(tool: &str, args: Value) -> Result<Map<String, Value>, CodeModeError> {
    match args {
        Value::Null => Ok(Map::new()),
        Value::Object(map) => Ok(map),
        _ => Err(CodeModeError::InvalidRequest(format!(
            "arguments for '{tool}' must be a JSON object"
        ))),
    }
}

fn reject_unknown(
    tool: &str,
    args: &Map<String, Value>,
    allowed: &[&str],
) -> Result<(), CodeModeError> {
    if let Some(key) = args.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(CodeModeError::UnknownArgument {
            tool: tool.to_string(),
            argument: key.clone(),
        });
    }
    Ok(())
}

fn require_present(tool: &str, args: &Map<String, Value>, key: &str) -> Result<(), CodeModeError> {
    match args.get(key) {
        Some(Value::Null) | None => Err(CodeModeError::MissingArgument {
            tool: tool.to_string(),
            argument: key.to_string(),
        }),
        Some(_) => Ok(()),
    }
}

fn require_string(
    tool: &str,
    args: &Map<String, Value>,
    key: &str,
    allow_empty: bool,
) -> Result<String, CodeModeError> {
    require_present(tool, args, key)?;
    match args.get(key).and_then(Value::as_str) {
        Some(value) if allow_empty || !value.is_empty() => Ok(value.to_string()),
        Some(_) => Err(CodeModeError::InvalidArgument {
            tool: tool.to_string(),
            argument: key.to_string(),
            expected: "a non-empty string",
        }),
        None => Err(CodeModeError::InvalidArgument {
            tool: tool.to_string(),
            argument: key.to_string(),
            expected: "a string",
        }),
    }
}

fn optional_string(tool: &str, args: &Map<String, Value>, key: &str) -> Result<(), CodeModeError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(_)) => Ok(()),
        Some(_) => Err(CodeModeError::InvalidArgument {
            tool: tool.to_string(),
            argument: key.to_string(),
            expected: "a string",
        }),
    }
}

fn optional_u64(tool: &str, args: &Map<String, Value>, key: &str) -> Result<(), CodeModeError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(()),
        Some(value) if value.as_u64().is_some() => Ok(()),
        Some(_) => Err(CodeModeError::InvalidArgument {
            tool: tool.to_string(),
            argument: key.to_string(),
            expected: "a non-negative integer",
        }),
    }
}

fn optional_bool(tool: &str, args: &Map<String, Value>, key: &str) -> Result<(), CodeModeError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Bool(_)) => Ok(()),
        Some(_) => Err(CodeModeError::InvalidArgument {
            tool: tool.to_string(),
            argument: key.to_string(),
            expected: "a boolean",
        }),
    }
}

fn optional_string_array(
    tool: &str,
    args: &Map<String, Value>,
    key: &str,
) -> Result<(), CodeModeError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Array(items)) if items.iter().all(Value::is_string) => Ok(()),
        Some(_) => Err(CodeModeError::InvalidArgument {
            tool: tool.to_string(),
            argument: key.to_string(),
            expected: "an array of strings",
        }),
    }
}

fn copy_keys(args: &Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    let mut out = Map::new();
    for key in keys {
        if let Some(value) = args.get(*key) {
            if !value.is_null() {
                out.insert((*key).to_string(), value.clone());
            }
        }
    }
    out
}

fn resolve_read(args: Map<String, Value>) -> Result<ResolvedCall, CodeModeError> {
    const TOOL: &str = "haru.read";
    reject_unknown(
        TOOL,
        &args,
        &["path", "offset", "limit", "start_line", "end_line"],
    )?;
    let path = require_string(TOOL, &args, "path", false)?;
    optional_u64(TOOL, &args, "offset")?;
    optional_u64(TOOL, &args, "limit")?;
    optional_u64(TOOL, &args, "start_line")?;
    optional_u64(TOOL, &args, "end_line")?;

    let ranged = args.get("start_line").is_some_and(|value| !value.is_null())
        || args.get("end_line").is_some_and(|value| !value.is_null());
    let windowed = args.get("offset").is_some_and(|value| !value.is_null())
        || args.get("limit").is_some_and(|value| !value.is_null());
    if ranged && windowed {
        return Err(CodeModeError::InvalidRequest(
            "haru.read accepts either {start_line,end_line} or {offset,limit}, not both"
                .to_string(),
        ));
    }
    if ranged {
        let mut canonical = copy_keys(&args, &["start_line", "end_line"]);
        canonical.insert("path".to_string(), Value::String(path));
        Ok(ResolvedCall {
            requested: TOOL.to_string(),
            tool: "view_file_range".to_string(),
            args: Value::Object(canonical),
            read_only: true,
        })
    } else {
        let mut canonical = copy_keys(&args, &["offset", "limit"]);
        canonical.insert("path".to_string(), Value::String(path));
        Ok(ResolvedCall {
            requested: TOOL.to_string(),
            tool: "view_file".to_string(),
            args: Value::Object(canonical),
            read_only: true,
        })
    }
}

fn resolve_search(args: Map<String, Value>) -> Result<ResolvedCall, CodeModeError> {
    const TOOL: &str = "haru.search";
    reject_unknown(
        TOOL,
        &args,
        &[
            "query",
            "path",
            "regex",
            "case_sensitive",
            "whole_word",
            "include_globs",
            "exclude_globs",
            "max_results",
        ],
    )?;
    let query = require_string(TOOL, &args, "query", false)?;
    optional_string(TOOL, &args, "path")?;
    optional_bool(TOOL, &args, "regex")?;
    optional_bool(TOOL, &args, "case_sensitive")?;
    optional_bool(TOOL, &args, "whole_word")?;
    optional_string_array(TOOL, &args, "include_globs")?;
    optional_string_array(TOOL, &args, "exclude_globs")?;
    optional_u64(TOOL, &args, "max_results")?;

    let mut canonical = copy_keys(
        &args,
        &[
            "path",
            "regex",
            "case_sensitive",
            "whole_word",
            "include_globs",
            "exclude_globs",
            "max_results",
        ],
    );
    canonical.insert("query".to_string(), Value::String(query));
    Ok(ResolvedCall {
        requested: TOOL.to_string(),
        tool: "rg_search".to_string(),
        args: Value::Object(canonical),
        read_only: true,
    })
}

fn resolve_list(args: Map<String, Value>) -> Result<ResolvedCall, CodeModeError> {
    const TOOL: &str = "haru.list";
    reject_unknown(TOOL, &args, &["path"])?;
    let path = match args.get("path") {
        None | Some(Value::Null) => ".".to_string(),
        Some(Value::String(path)) if !path.is_empty() => path.clone(),
        Some(Value::String(_)) => {
            return Err(CodeModeError::InvalidArgument {
                tool: TOOL.to_string(),
                argument: "path".to_string(),
                expected: "a non-empty string",
            })
        }
        Some(_) => {
            return Err(CodeModeError::InvalidArgument {
                tool: TOOL.to_string(),
                argument: "path".to_string(),
                expected: "a string",
            })
        }
    };
    Ok(ResolvedCall {
        requested: TOOL.to_string(),
        tool: "list_dir".to_string(),
        args: json!({ "path": path }),
        read_only: true,
    })
}

fn resolve_write(args: Map<String, Value>) -> Result<ResolvedCall, CodeModeError> {
    const TOOL: &str = "haru.write";
    reject_unknown(TOOL, &args, &["path", "content"])?;
    let path = require_string(TOOL, &args, "path", false)?;
    let content = require_string(TOOL, &args, "content", true)?;
    Ok(ResolvedCall {
        requested: TOOL.to_string(),
        tool: "write_to_file".to_string(),
        args: json!({ "path": path, "content": content }),
        read_only: false,
    })
}

fn resolve_run(args: Map<String, Value>) -> Result<ResolvedCall, CodeModeError> {
    const TOOL: &str = "haru.run";
    reject_unknown(TOOL, &args, &["command", "timeout_secs", "background"])?;
    let command = require_string(TOOL, &args, "command", false)?;
    optional_u64(TOOL, &args, "timeout_secs")?;
    optional_bool(TOOL, &args, "background")?;
    let mut canonical = copy_keys(&args, &["timeout_secs", "background"]);
    canonical.insert("command".to_string(), Value::String(command));
    Ok(ResolvedCall {
        requested: TOOL.to_string(),
        tool: "run_command".to_string(),
        args: Value::Object(canonical),
        read_only: false,
    })
}

fn resolve_git(args: Map<String, Value>) -> Result<ResolvedCall, CodeModeError> {
    const TOOL: &str = "haru.git";
    reject_unknown(TOOL, &args, &["op", "path"])?;
    let op = match args.get("op") {
        None | Some(Value::Null) => "status".to_string(),
        Some(Value::String(op)) if !op.is_empty() => op.to_ascii_lowercase(),
        Some(Value::String(_)) => {
            return Err(CodeModeError::InvalidArgument {
                tool: TOOL.to_string(),
                argument: "op".to_string(),
                expected: "a non-empty string",
            })
        }
        Some(_) => {
            return Err(CodeModeError::InvalidArgument {
                tool: TOOL.to_string(),
                argument: "op".to_string(),
                expected: "a string",
            })
        }
    };
    match op.as_str() {
        "status" => {
            if args.contains_key("path") {
                return Err(CodeModeError::UnknownArgument {
                    tool: format!("{TOOL}(status)"),
                    argument: "path".to_string(),
                });
            }
            Ok(ResolvedCall {
                requested: TOOL.to_string(),
                tool: "git_status".to_string(),
                args: json!({}),
                read_only: true,
            })
        }
        "diff" => {
            optional_string(TOOL, &args, "path")?;
            let canonical = copy_keys(&args, &["path"]);
            Ok(ResolvedCall {
                requested: TOOL.to_string(),
                tool: "git_diff".to_string(),
                args: Value::Object(canonical),
                read_only: true,
            })
        }
        other => Err(CodeModeError::UnsupportedGitOp(other.to_string())),
    }
}

fn resolve_edit(args: Map<String, Value>) -> Result<ResolvedCall, CodeModeError> {
    const TOOL: &str = "haru.edit";
    reject_unknown(
        TOOL,
        &args,
        &["path", "old_text", "new_text", "replace_all"],
    )?;
    let path = require_string(TOOL, &args, "path", false)?;
    let old_text = require_string(TOOL, &args, "old_text", false)?;
    let new_text = require_string(TOOL, &args, "new_text", true)?;
    optional_bool(TOOL, &args, "replace_all")?;
    let mut canonical = copy_keys(&args, &["replace_all"]);
    canonical.insert("path".to_string(), Value::String(path));
    canonical.insert("old_text".to_string(), Value::String(old_text));
    canonical.insert("new_text".to_string(), Value::String(new_text));
    Ok(ResolvedCall {
        requested: TOOL.to_string(),
        tool: "edit_file".to_string(),
        args: Value::Object(canonical),
        read_only: false,
    })
}

fn resolve_diagnostics(args: Map<String, Value>) -> Result<ResolvedCall, CodeModeError> {
    const TOOL: &str = "haru.diagnostics";
    reject_unknown(TOOL, &args, &["path"])?;
    optional_string(TOOL, &args, "path")?;
    Ok(ResolvedCall {
        requested: TOOL.to_string(),
        tool: "check_diagnostics".to_string(),
        args: Value::Object(copy_keys(&args, &["path"])),
        read_only: true,
    })
}

fn resolve_lsp(args: Map<String, Value>) -> Result<ResolvedCall, CodeModeError> {
    const TOOL: &str = "haru.lsp";
    reject_unknown(TOOL, &args, &["op", "path", "line", "character"])?;
    let op = require_string(TOOL, &args, "op", false)?.to_ascii_lowercase();
    let path = require_string(TOOL, &args, "path", false)?;
    let tool = match op.as_str() {
        "definition" | "def" | "goto" => "lsp_definition",
        "references" | "refs" => "lsp_references",
        "hover" | "type" => "lsp_hover",
        "symbols" | "document_symbols" | "document-symbols" => "lsp_document_symbols",
        other => {
            return Err(CodeModeError::InvalidRequest(format!(
                "haru.lsp: unknown op '{other}'; use definition, references, hover, or symbols"
            )))
        }
    };
    let mut canonical = Map::new();
    canonical.insert("path".to_string(), Value::String(path));
    if tool != "lsp_document_symbols" {
        require_present(TOOL, &args, "line")?;
        require_present(TOOL, &args, "character")?;
        optional_u64(TOOL, &args, "line")?;
        optional_u64(TOOL, &args, "character")?;
        canonical.insert("line".to_string(), args["line"].clone());
        canonical.insert("character".to_string(), args["character"].clone());
    }
    Ok(ResolvedCall {
        requested: TOOL.to_string(),
        tool: tool.to_string(),
        args: Value::Object(canonical),
        read_only: true,
    })
}

/// Resolve a batch swarm call.
///
/// Argument validation is delegated to the scheduler's own parser
/// (`code_mode_swarm::parse_request`) so the alias, the canonical
/// `haru.tool('swarm_batch', …)` call and the scheduler entry point can never
/// disagree about what a valid request is. A bad request fails here as an
/// `invalid_call`, before any state is touched.
fn resolve_swarm(requested: &str, args: Map<String, Value>) -> Result<ResolvedCall, CodeModeError> {
    let value = Value::Object(args.clone());
    super::code_mode_swarm::parse_request(&value).map_err(CodeModeError::InvalidRequest)?;
    Ok(ResolvedCall {
        requested: requested.to_string(),
        tool: super::code_mode_swarm::SWARM_TOOL.to_string(),
        args: value,
        read_only: false,
    })
}

fn resolve_canonical(tool: &str, args: Map<String, Value>) -> Result<ResolvedCall, CodeModeError> {
    let spec = find_tool(tool).ok_or_else(|| CodeModeError::UnknownTool(tool.to_string()))?;
    for required in spec.required {
        require_present(tool, &args, required)?;
    }
    if let Some(key) = args.keys().find(|key| !spec.accepts(key)) {
        return Err(CodeModeError::UnknownArgument {
            tool: tool.to_string(),
            argument: key.clone(),
        });
    }
    Ok(ResolvedCall {
        requested: tool.to_string(),
        tool: spec.name.to_string(),
        args: Value::Object(args),
        read_only: spec.read_only,
    })
}

/// Machine-readable catalog for the model prompt or an integration that wants
/// to build its own tool list from this module.
pub fn catalog_json() -> Value {
    let tools: Vec<Value> = TOOL_CATALOG
        .iter()
        .map(|tool| {
            json!({
                "name": tool.name,
                "description": tool.description,
                "required": tool.required,
                "optional": tool.optional,
                "read_only": tool.read_only,
            })
        })
        .collect();
    let aliases: Vec<Value> = ALIASES
        .iter()
        .map(|alias| {
            json!({
                "name": alias.name,
                "maps_to": alias.maps_to,
                "description": alias.description,
            })
        })
        .collect();
    json!({
        "protocol_version": PROTOCOL_VERSION,
        "max_output_bytes": DEFAULT_MAX_OUTPUT_BYTES,
        "aliases": aliases,
        "tools": tools,
    })
}

/// Prompt-sized description of Code Mode. The agent runtime can splice this
/// into a system prompt when it advertises the `code_mode` tool.
pub fn usage_prompt() -> String {
    format!(
        "\
Code Mode runs JavaScript or TypeScript in a Node process. Top-level await is available. \
TypeScript is type-stripped, not type-checked. \
Use the global `haru` object; every call is executed by HARU's tool layer, not by the script:

  await haru.read(path, {{start_line?, end_line?, offset?, limit?}})  -> file text (a directory is an error)
  await haru.search(query, {{path?, regex?, case_sensitive?, include_globs?, exclude_globs?, max_results?}}) -> hits
  await haru.list(path?)                                             -> array of {{name, path, is_dir, size_bytes, extension}};
                                                                        large listings set .total/.returned/.truncated
  await haru.write(path, content)                                    -> write result
  await haru.run(command, {{timeout_secs?, background?}})             -> {{ok, exit_code, output}}
  await haru.git('status') | haru.git('diff', {{path?}})              -> git output
  await haru.swarm({{op:'submit', key, items, concurrency?, max_retries?}}) \
                                                                        -> durable keyed batch of supervised \
                                                                           delegate_task workers, scoped to \
                                                                           this project and thread; item kind \
                                                                           may be an explicit micro/pure kind \
                                                                           (research:micro, read:pure, micro, …) \
                                                                           for a restricted read-only or \
                                                                           prompt-only worker; an item may pin \
                                                                           its worker model with provider?/model? \
                                                                           (validated, reused on retries); poll \
                                                                           with {{op:'status'|'results'}} and \
                                                                           manage with {{op:'retry'|'cancel'}}, \
                                                                           or use {{op:'drain', timeout_ms?}} to \
                                                                           wait in-call until the batch finishes \
                                                                           (see docs/ALEPH_SWARMS.md)
  await haru.<tool>(args)                                            -> any catalog tool by name
  await haru.tool(name, args)                                        -> the same, explicit

Every canonical tool is callable directly, for example \
`haru.save_memory_item({{ key, value }})`, `haru.memory_search({{ query }})`, \
`haru.vanta_memory({{ op: 'remember', text }})` and `haru.vanta_note({{ op: 'list' }})`. \
Use console.log(...) for the result you want returned. Print a compact summary: counts, names and paths, \
or only the relevant lines of a file. Never dump a full directory listing, a whole file, or raw tool JSON \
unless the user explicitly asked for it. Tool errors reject the promise, so catch them when a failure is \
recoverable. Unknown tools and missing arguments are rejected before execution, and a failed call is \
tagged with a stable code ([invalid_call] for a bad name or argument, [tool_error] for a tool that \
refused or failed). The whole script is parsed before it runs, so a syntax error prevents every call. \
There is no shell and no \
Python in Code Mode: use haru.run for commands and haru.write for writes. Output is bounded to {} KB. \
The catalog has {} tools; any of them is callable as haru.<tool>(args).",
        DEFAULT_MAX_OUTPUT_BYTES / 1024,
        TOOL_CATALOG.len()
    )
}

/// Errors from protocol parsing, catalog resolution and the runner.
#[derive(Debug, thiserror::Error)]
pub enum CodeModeError {
    #[error(
        "Code Mode supports only JavaScript and TypeScript scripts; got '{0}'. \
         Python, PowerShell and shell scripts are not executed by Code Mode."
    )]
    UnsupportedLanguage(String),

    #[error("TypeScript Code Mode requires Node 22.6 or newer (found {0})")]
    TypeScriptUnsupported(String),

    #[error(
        "Code Mode needs Node.js, but no `node` executable was found. \
         Install Node 20+ or set HARU_CODE_MODE_NODE to its path."
    )]
    NodeUnavailable,

    #[error("invalid Code Mode request: {0}")]
    InvalidRequest(String),

    #[error("tool '{0}' is not available in Code Mode's catalog")]
    UnknownTool(String),

    #[error("tool '{tool}' requires argument '{argument}'")]
    MissingArgument { tool: String, argument: String },

    #[error("tool '{tool}' argument '{argument}' must be {expected}")]
    InvalidArgument {
        tool: String,
        argument: String,
        expected: &'static str,
    },

    #[error("tool '{tool}' does not accept argument '{argument}'")]
    UnknownArgument { tool: String, argument: String },

    #[error("haru.git does not support op '{0}' (supported: status, diff)")]
    UnsupportedGitOp(String),

    #[error("Code Mode script is too large ({size} bytes; max {max})")]
    ScriptTooLarge { size: usize, max: usize },

    #[error("Code Mode protocol error: {0}")]
    Protocol(String),

    #[error("failed to start the Code Mode Node runner: {0}")]
    RunnerSpawn(String),

    #[error("Code Mode I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Stable machine-readable class of a Code Mode failure.
///
/// One enum for both halves of a run: a setup error ([`CodeModeError::code`])
/// and a recorded outcome (`CodeModeResult::error_code`,
/// `CodeModeCall::error_code`). The display text is for a person or the model;
/// this is what telemetry, the tool bridge and the UI can match on without
/// parsing prose. The snake_case strings are part of the contract: add
/// variants, do not rename them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeModeErrorCode {
    UnsupportedLanguage,
    TypeScriptUnsupported,
    NodeUnavailable,
    InvalidRequest,
    UnknownTool,
    MissingArgument,
    InvalidArgument,
    UnknownArgument,
    UnsupportedGitOp,
    ScriptTooLarge,
    Protocol,
    RunnerSpawn,
    Io,
    /// The script did not parse; no tool operation ran.
    ScriptSyntax,
    /// The script threw or rejected.
    ScriptError,
    /// The run exceeded its wall-clock budget.
    Timeout,
    /// The Node runner exited without reporting a result.
    RunnerExited,
    /// A call was refused by the catalog or its argument validation.
    InvalidCall,
    /// A tool call inside the script failed, including an authorization
    /// refusal reported by the host callback.
    ToolError,
}

impl CodeModeErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedLanguage => "unsupported_language",
            Self::TypeScriptUnsupported => "typescript_unsupported",
            Self::NodeUnavailable => "node_unavailable",
            Self::InvalidRequest => "invalid_request",
            Self::UnknownTool => "unknown_tool",
            Self::MissingArgument => "missing_argument",
            Self::InvalidArgument => "invalid_argument",
            Self::UnknownArgument => "unknown_argument",
            Self::UnsupportedGitOp => "unsupported_git_op",
            Self::ScriptTooLarge => "script_too_large",
            Self::Protocol => "protocol",
            Self::RunnerSpawn => "runner_spawn",
            Self::Io => "io",
            Self::ScriptSyntax => "script_syntax",
            Self::ScriptError => "script_error",
            Self::Timeout => "timeout",
            Self::RunnerExited => "runner_exited",
            Self::InvalidCall => "invalid_call",
            Self::ToolError => "tool_error",
        }
    }

    /// Whether retrying the same request could plausibly succeed. A bad script,
    /// an unknown tool or a protocol mismatch will not; a failed spawn or an
    /// I/O error may be transient.
    pub fn retryable(self) -> bool {
        matches!(self, Self::RunnerSpawn | Self::Io)
    }

    /// Classify the runner's `done` error text.
    ///
    /// The runner leads with `Name: message`, so only the first token is read.
    /// This is a diagnostic classification, never a permission decision.
    pub fn from_script_error(message: &str) -> Self {
        let first = message.lines().next().unwrap_or_default().trim_start();
        if first.starts_with("SyntaxError:") {
            Self::ScriptSyntax
        } else {
            Self::ScriptError
        }
    }
}

impl std::fmt::Display for CodeModeErrorCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl CodeModeError {
    /// The stable code for this error, e.g. `"unknown_argument"`.
    pub fn code(&self) -> CodeModeErrorCode {
        match self {
            Self::UnsupportedLanguage(_) => CodeModeErrorCode::UnsupportedLanguage,
            Self::TypeScriptUnsupported(_) => CodeModeErrorCode::TypeScriptUnsupported,
            Self::NodeUnavailable => CodeModeErrorCode::NodeUnavailable,
            Self::InvalidRequest(_) => CodeModeErrorCode::InvalidRequest,
            Self::UnknownTool(_) => CodeModeErrorCode::UnknownTool,
            Self::MissingArgument { .. } => CodeModeErrorCode::MissingArgument,
            Self::InvalidArgument { .. } => CodeModeErrorCode::InvalidArgument,
            Self::UnknownArgument { .. } => CodeModeErrorCode::UnknownArgument,
            Self::UnsupportedGitOp(_) => CodeModeErrorCode::UnsupportedGitOp,
            Self::ScriptTooLarge { .. } => CodeModeErrorCode::ScriptTooLarge,
            Self::Protocol(_) => CodeModeErrorCode::Protocol,
            Self::RunnerSpawn(_) => CodeModeErrorCode::RunnerSpawn,
            Self::Io(_) => CodeModeErrorCode::Io,
        }
    }

    pub fn retryable(&self) -> bool {
        self.code().retryable()
    }

    /// Structured form for a bridge that wants more than the display text.
    pub fn to_structured(&self) -> Value {
        json!({
            "code": self.code(),
            "message": self.to_string(),
            "retryable": self.retryable(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn language_aliases_are_explicit_and_shells_are_refused() {
        for js in ["javascript", "JS", "node", "mjs", "cjs"] {
            assert_eq!(
                ScriptLanguage::parse(js).expect(js),
                ScriptLanguage::JavaScript
            );
        }
        for ts in ["typescript", "TS"] {
            assert_eq!(
                ScriptLanguage::parse(ts).expect(ts),
                ScriptLanguage::TypeScript
            );
        }
        for refused in ["python", "py", "powershell", "ps1", "sh", "bash", ""] {
            let err = ScriptLanguage::parse(refused).expect_err(refused);
            assert!(matches!(err, CodeModeError::UnsupportedLanguage(_)));
        }
    }

    #[test]
    fn parses_runner_messages_and_ignores_plain_output() {
        let call = format!(
            "{TOKEN} {}",
            r#"{"type":"call","id":7,"tool":"haru.read","args":{"path":"a.rs"}}"#
        );
        match parse_runner_line(&call, TOKEN).unwrap() {
            Some(RunnerMessage::Call { id, tool, args }) => {
                assert_eq!(id, 7);
                assert_eq!(tool, "haru.read");
                assert_eq!(args["path"], "a.rs");
            }
            other => panic!("expected call, got {other:?}"),
        }

        let out = format!(
            "{TOKEN} {}",
            r#"{"type":"out","stream":"stderr","text":"warning\n"}"#
        );
        assert_eq!(
            parse_runner_line(&out, TOKEN).unwrap(),
            Some(RunnerMessage::Out {
                stream: OutputStream::Stderr,
                text: "warning\n".to_string(),
            })
        );

        let done = format!("{TOKEN} {}", r#"{"type":"done","ok":false,"error":"boom"}"#);
        assert_eq!(
            parse_runner_line(&done, TOKEN).unwrap(),
            Some(RunnerMessage::Done {
                ok: false,
                error: Some("boom".to_string()),
            })
        );

        assert_eq!(
            parse_runner_line("console.log output", TOKEN).unwrap(),
            None
        );
        assert_eq!(parse_runner_line("", TOKEN).unwrap(), None);
    }

    #[test]
    fn malformed_protocol_lines_are_errors_not_output() {
        assert!(matches!(
            parse_runner_line(&format!("{TOKEN}not-json"), TOKEN),
            Err(CodeModeError::Protocol(_))
        ));
        assert!(matches!(
            parse_runner_line(&format!("{TOKEN} not-json"), TOKEN),
            Err(CodeModeError::Protocol(_))
        ));
        assert!(matches!(
            parse_runner_line(&format!("{TOKEN} {{\"type\":\"call\"}}"), TOKEN),
            Err(CodeModeError::Protocol(_))
        ));
        assert!(matches!(
            parse_runner_line("anything", ""),
            Err(CodeModeError::Protocol(_))
        ));
    }

    #[test]
    fn host_messages_round_trip() {
        let value = json!({ "text": "ok", "n": 2 });
        let line = HostMessage::Result {
            id: 3,
            ok: true,
            value: Some(value.clone()),
            error: None,
        }
        .encode()
        .unwrap();
        assert!(line.ends_with('\n'));
        assert_eq!(
            parse_host_line(line.trim()).unwrap(),
            HostMessage::Result {
                id: 3,
                ok: true,
                value: Some(value),
                error: None,
            }
        );

        let line = HostMessage::Result {
            id: 4,
            ok: false,
            value: None,
            error: Some("denied".to_string()),
        }
        .encode()
        .unwrap();
        assert_eq!(
            parse_host_line(line.trim()).unwrap(),
            HostMessage::Result {
                id: 4,
                ok: false,
                value: None,
                error: Some("denied".to_string()),
            }
        );
    }

    #[test]
    fn haru_read_picks_the_range_or_whole_file_tool() {
        let ranged = resolve_call(
            "haru.read",
            json!({ "path": "src/main.rs", "start_line": 2, "end_line": 8 }),
        )
        .unwrap();
        assert_eq!(ranged.tool, "view_file_range");
        assert_eq!(ranged.args["path"], "src/main.rs");
        assert_eq!(ranged.args["start_line"], 2);
        assert_eq!(ranged.args["end_line"], 8);

        let whole = resolve_call(
            "haru.read",
            json!({ "path": "src/main.rs", "offset": 4, "limit": 10 }),
        )
        .unwrap();
        assert_eq!(whole.tool, "view_file");
        assert_eq!(whole.args["offset"], 4);
        assert_eq!(whole.args["limit"], 10);
        assert_eq!(whole.requested, "haru.read");
        assert!(whole.read_only);

        let null_range = resolve_call(
            "haru.read",
            json!({ "path": "src/main.rs", "start_line": null }),
        )
        .unwrap();
        assert_eq!(null_range.tool, "view_file");

        assert!(matches!(
            resolve_call(
                "haru.read",
                json!({ "path": "a", "start_line": 1, "offset": 2 })
            ),
            Err(CodeModeError::InvalidRequest(_))
        ));
    }

    #[test]
    fn helper_aliases_map_to_canonical_tools() {
        let search = resolve_call(
            "haru.search",
            json!({
                "query": "TODO",
                "path": "src",
                "include_globs": ["src/**/*.ts"],
                "max_results": 20
            }),
        )
        .unwrap();
        assert_eq!(search.tool, "rg_search");
        assert_eq!(search.args["query"], "TODO");
        assert_eq!(search.args["include_globs"][0], "src/**/*.ts");

        let write =
            resolve_call("haru.write", json!({ "path": "out.txt", "content": "" })).unwrap();
        assert_eq!(write.tool, "write_to_file");
        assert!(!write.read_only);
        assert_eq!(write.args["content"], "");

        let run = resolve_call(
            "haru.run",
            json!({ "command": "cargo check", "timeout_secs": 120, "background": false }),
        )
        .unwrap();
        assert_eq!(run.tool, "run_command");
        assert!(!run.read_only);
        assert_eq!(run.args["timeout_secs"], 120);

        let list = resolve_call("haru.list", json!({})).unwrap();
        assert_eq!(list.tool, "list_dir");
        assert_eq!(list.args["path"], ".");

        let edit = resolve_call(
            "haru.edit",
            json!({ "path": "src/a.rs", "old_text": "a", "new_text": "b", "replace_all": true }),
        )
        .unwrap();
        assert_eq!(edit.tool, "edit_file");
        assert_eq!(edit.args["old_text"], "a");
        assert_eq!(edit.args["replace_all"], true);

        let diagnostics = resolve_call("haru.diagnostics", json!({ "path": "src/a.rs" })).unwrap();
        assert_eq!(diagnostics.tool, "check_diagnostics");
        assert_eq!(diagnostics.args["path"], "src/a.rs");

        let definition = resolve_call(
            "haru.lsp",
            json!({ "op": "definition", "path": "src/a.rs", "line": 4, "character": 2 }),
        )
        .unwrap();
        assert_eq!(definition.tool, "lsp_definition");
        assert_eq!(definition.args["line"], 4);
        assert_eq!(definition.args["character"], 2);

        let symbols =
            resolve_call("haru.lsp", json!({ "op": "symbols", "path": "src/a.rs" })).unwrap();
        assert_eq!(symbols.tool, "lsp_document_symbols");
        assert!(symbols.args.get("line").is_none());

        let bad = resolve_call("haru.lsp", json!({ "op": "rename", "path": "a" })).unwrap_err();
        assert!(matches!(bad, CodeModeError::InvalidRequest(_)));
    }

    #[test]
    fn git_helper_only_exposes_status_and_diff() {
        let status = resolve_call("haru.git", json!({})).unwrap();
        assert_eq!(status.tool, "git_status");
        assert!(status.read_only);

        let diff = resolve_call("haru.git", json!({ "op": "diff", "path": "src/a.rs" })).unwrap();
        assert_eq!(diff.tool, "git_diff");
        assert_eq!(diff.args["path"], "src/a.rs");

        let err = resolve_call("haru.git", json!({ "op": "push" })).unwrap_err();
        assert!(matches!(err, CodeModeError::UnsupportedGitOp(op) if op == "push"));

        let err = resolve_call("haru.git", json!({ "op": "status", "path": "a" })).unwrap_err();
        assert!(matches!(err, CodeModeError::UnknownArgument { .. }));
    }

    #[test]
    fn catalog_validation_rejects_unknown_and_missing_arguments() {
        let ok = resolve_call("view_file", json!({ "path": "README.md" })).unwrap();
        assert_eq!(ok.tool, "view_file");
        assert!(ok.read_only);

        let missing = resolve_call("view_file", json!({})).unwrap_err();
        assert!(
            matches!(missing, CodeModeError::MissingArgument { tool, argument } if tool == "view_file" && argument == "path")
        );

        let unknown =
            resolve_call("view_file", json!({ "path": "a", "startLine": 2 })).unwrap_err();
        assert!(
            matches!(unknown, CodeModeError::UnknownArgument { tool, argument } if tool == "view_file" && argument == "startLine")
        );

        let unknown_tool = resolve_call("definitely_not_a_tool", json!({})).unwrap_err();
        assert!(
            matches!(unknown_tool, CodeModeError::UnknownTool(name) if name == "definitely_not_a_tool")
        );

        let unknown_alias = resolve_call("haru.nope", json!({})).unwrap_err();
        assert!(matches!(unknown_alias, CodeModeError::UnknownTool(name) if name == "haru.nope"));
    }

    #[test]
    fn alias_arguments_are_type_checked() {
        assert!(matches!(
            resolve_call("haru.read", json!({ "path": 4 })),
            Err(CodeModeError::InvalidArgument { .. })
        ));
        assert!(matches!(
            resolve_call(
                "haru.search",
                json!({ "query": "x", "include_globs": "src" })
            ),
            Err(CodeModeError::InvalidArgument { .. })
        ));
        assert!(matches!(
            resolve_call("haru.run", json!({ "command": "" })),
            Err(CodeModeError::InvalidArgument { .. })
        ));
        assert!(matches!(
            resolve_call("haru.write", json!({ "path": "a" })),
            Err(CodeModeError::MissingArgument { .. })
        ));
        assert!(matches!(
            resolve_call("haru.list", json!({ "path": "a", "recursive": true })),
            Err(CodeModeError::UnknownArgument { .. })
        ));
    }

    #[test]
    fn prototype_tools_are_cataloged_with_their_schemas() {
        let context =
            resolve_call("prototype.context", json!({ "componentId": "hero-card" })).unwrap();
        assert_eq!(context.tool, "prototype.context");
        assert!(context.read_only);

        let search =
            resolve_call("prototype.search", json!({ "query": "card", "limit": 5 })).unwrap();
        assert_eq!(search.tool, "prototype.search");

        let plan = resolve_call(
            "prototype.patch.plan",
            json!({
                "componentId": "hero-card",
                "file": "styles.css",
                "changes": [{ "property": "padding", "value": "12px" }]
            }),
        )
        .unwrap();
        assert_eq!(plan.tool, "prototype.patch.plan");

        let apply = resolve_call("prototype.patch.apply", json!({ "planId": "p1" })).unwrap();
        assert_eq!(apply.tool, "prototype.patch.apply");
        assert!(!apply.read_only);

        let validate =
            resolve_call("prototype.validate", json!({ "componentId": "hero-card" })).unwrap();
        assert_eq!(validate.tool, "prototype.validate");

        assert!(matches!(
            resolve_call("prototype.patch.apply", json!({})),
            Err(CodeModeError::MissingArgument { .. })
        ));
        assert!(matches!(
            resolve_call(
                "prototype.context",
                json!({ "componentId": "x", "extra": true })
            ),
            Err(CodeModeError::UnknownArgument { .. })
        ));
    }

    #[test]
    fn quality_check_is_cataloged_as_a_read_only_tool() {
        let call = resolve_call("quality.check", json!({})).unwrap();
        assert_eq!(call.tool, "quality.check");
        assert!(call.read_only);

        let scoped = resolve_call(
            "quality.check",
            json!({ "scope": "project", "paths": ["src/a.rs"] }),
        )
        .unwrap();
        assert_eq!(scoped.args["scope"], "project");

        assert!(matches!(
            resolve_call("quality.check", json!({ "level": "strict" })),
            Err(CodeModeError::UnknownArgument { .. })
        ));
    }

    #[test]
    fn swarm_batch_is_cataloged_under_the_haru_swarm_alias() {
        let alias = resolve_call(
            "haru.swarm",
            json!({
                "op": "submit",
                "key": "batch-1",
                "items": [{ "id": "a", "task": "do work", "kind": "verify" }],
                "concurrency": 4
            }),
        )
        .unwrap();
        assert_eq!(alias.tool, "swarm_batch");
        assert_eq!(alias.requested, "haru.swarm");
        assert!(!alias.read_only);
        assert_eq!(alias.args["key"], "batch-1");
        assert_eq!(alias.args["items"][0]["task"], "do work");

        let canonical =
            resolve_call("swarm_batch", json!({ "op": "status", "key": "batch-1" })).unwrap();
        assert_eq!(canonical.tool, "swarm_batch");
        assert_eq!(canonical.requested, "swarm_batch");

        let shorthand = resolve_call(
            "haru.swarm",
            json!({ "key": "k", "items": [{ "task": "t" }] }),
        )
        .unwrap();
        assert_eq!(shorthand.tool, "swarm_batch");

        // `drain` (bounded in-call wait) resolves through the same alias.
        let drain = resolve_call(
            "haru.swarm",
            json!({ "op": "drain", "key": "batch-1", "timeout_ms": 1000 }),
        )
        .unwrap();
        assert_eq!(drain.tool, "swarm_batch");
        assert_eq!(drain.args["timeout_ms"], 1000);

        assert!(find_tool("swarm_batch").is_some());
        assert!(ALIASES
            .iter()
            .any(|alias| alias.name == "haru.swarm" && alias.maps_to.contains(&"swarm_batch")));

        for bad in [
            json!({ "op": "status" }),
            json!({ "op": "submit", "key": "k", "items": [] }),
            json!({ "op": "submit", "key": "k", "items": [{ "task": "x", "kind": "shell" }] }),
            json!({ "op": "explode", "key": "k" }),
            json!({ "op": "status", "key": "k", "bogus": true }),
        ] {
            let error = resolve_call("haru.swarm", bad).unwrap_err();
            assert!(
                matches!(error, CodeModeError::InvalidRequest(_)),
                "expected invalid request: {error}"
            );
        }
    }

    #[test]
    fn catalog_is_unique_and_machine_readable() {
        let mut names: Vec<&str> = TOOL_CATALOG.iter().map(|tool| tool.name).collect();
        names.sort_unstable();
        let unique = names.len();
        names.dedup();
        assert_eq!(names.len(), unique, "catalog contains a duplicate tool");

        for alias in ALIASES {
            for target in alias.maps_to {
                assert!(
                    find_tool(target).is_some(),
                    "alias {} maps to missing tool {}",
                    alias.name,
                    target
                );
            }
        }

        let catalog = catalog_json();
        assert_eq!(catalog["protocol_version"], PROTOCOL_VERSION);
        assert_eq!(catalog["max_output_bytes"], DEFAULT_MAX_OUTPUT_BYTES);
        assert!(catalog["tools"].as_array().unwrap().len() >= 20);
        assert_eq!(catalog["aliases"].as_array().unwrap().len(), ALIASES.len());
        assert!(catalog["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "run_command" && tool["read_only"] == false));
    }

    #[test]
    fn usage_prompt_names_the_surface() {
        let prompt = usage_prompt();
        for needle in [
            "haru.read",
            "haru.search",
            "haru.write",
            "haru.run",
            "haru.git",
            "haru.swarm",
            "haru.tool",
            "haru.<tool>",
            "save_memory_item",
            "JavaScript or TypeScript",
            "no shell",
        ] {
            assert!(prompt.contains(needle), "prompt is missing {needle}");
        }
    }

    #[test]
    fn errors_expose_stable_codes_and_structured_payloads() {
        let unknown = CodeModeError::UnknownArgument {
            tool: "haru.read".to_string(),
            argument: "startLine".to_string(),
        };
        assert_eq!(unknown.code(), CodeModeErrorCode::UnknownArgument);
        assert_eq!(unknown.code().as_str(), "unknown_argument");
        assert!(!unknown.retryable());
        let structured = unknown.to_structured();
        assert_eq!(structured["code"], "unknown_argument");
        assert_eq!(structured["retryable"], false);
        assert!(structured["message"]
            .as_str()
            .unwrap_or_default()
            .contains("startLine"));

        // Every variant has a distinct, stable code.
        let mut codes = vec![
            CodeModeError::UnsupportedLanguage("python".to_string()).code(),
            CodeModeError::TypeScriptUnsupported("22.5.0".to_string()).code(),
            CodeModeError::NodeUnavailable.code(),
            CodeModeError::InvalidRequest("bad".to_string()).code(),
            CodeModeError::UnknownTool("nope".to_string()).code(),
            CodeModeError::MissingArgument {
                tool: "view_file".to_string(),
                argument: "path".to_string(),
            }
            .code(),
            CodeModeError::InvalidArgument {
                tool: "view_file".to_string(),
                argument: "path".to_string(),
                expected: "a string",
            }
            .code(),
            unknown.code(),
            CodeModeError::UnsupportedGitOp("push".to_string()).code(),
            CodeModeError::ScriptTooLarge { size: 2, max: 1 }.code(),
            CodeModeError::Protocol("bad line".to_string()).code(),
            CodeModeError::RunnerSpawn("node".to_string()).code(),
            // The recorded-outcome half shares the same table.
            CodeModeErrorCode::ScriptSyntax,
            CodeModeErrorCode::ScriptError,
            CodeModeErrorCode::Timeout,
            CodeModeErrorCode::RunnerExited,
            CodeModeErrorCode::InvalidCall,
            CodeModeErrorCode::ToolError,
        ];
        let count = codes.len();
        codes.sort_by_key(|code| code.as_str());
        codes.dedup();
        assert_eq!(codes.len(), count, "codes must be unique");
        assert!(codes.iter().all(|code| !code.as_str().is_empty()));

        // Only environmental failures are advertised as retryable.
        assert!(CodeModeError::RunnerSpawn("node".to_string()).retryable());
        assert!(!CodeModeError::NodeUnavailable.retryable());
        assert!(!CodeModeErrorCode::ToolError.retryable());
    }
}
