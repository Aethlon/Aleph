//! Model-facing durable recall: `thread_history`, `thread_search`,
//! `run_inspect` and `worker_result`.
//!
//! These four tools let a model read its own durable past without relying on
//! what survived in its context window:
//!
//! * `thread_history` — the runs (sessions) of one conversation thread,
//!   oldest first, paginated. Defaults to the calling session's thread.
//! * `thread_search` — keyword search across every thread in this project
//!   (goals, summaries, chat messages and tool output), paginated.
//! * `run_inspect` — one run's metadata plus a paginated transcript of its
//!   turns with compact tool traces.
//! * `worker_result` — a delegated or supervised worker's durable result
//!   (status, summary, findings, changed files, paginated full output), or a
//!   paginated list of the workers delegated from this thread/run.
//!
//! # Scope enforcement
//!
//! Every read is scoped to the calling session's **project**, resolved from
//! `active_tool_session()` through the live `SESSIONS` registry (the harness
//! run loop and the sub-agent runner both install it). The project dir comes
//! from the session state — never from `sandbox_root`, which is a worktree
//! checkout for isolated runs and therefore a different SQLite file. When the
//! active id is not a live session (a finished run, a thread id, a supervised
//! task id), it is resolved through the durable project and supervision
//! records before any read runs.
//!
//! Threads and runs are read from the project DB, so a thread or run from
//! another project simply does not exist here. Supervision rows live in the
//! global DB and carry their own `project_dir`; a worker outside the calling
//! project is reported as not found rather than leaked. Each session meta's
//! `dir` is additionally checked against the project so a copied DB cannot
//! widen the scope.
//!
//! # Legacy supervised parent ids
//!
//! Two legacy shapes are handled explicitly:
//!
//! * older supervision rows wrote the delegating session/run id into
//!   `supervision_tasks.parent_thread_id` (before `parent_run_id` existed);
//!   those rows are matched both as a thread and as a run.
//! * a supervised sub-agent's `sub_agent_tasks.parent_session_id` can be a
//!   session id, a thread id, or the supervision task id itself (when a task
//!   had no recorded parent). Listing follows all of them.
//!
//! # Pagination
//!
//! Every list takes `limit` (clamped to a per-tool maximum) and `offset`, and
//! answers with `total`, `returned`, `has_more` and `next_offset` (null on the
//! last page). `worker_result`'s long output is paged by characters
//! (`output_limit` / `output_offset`) so a full report is never dumped into
//! one turn.

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};
use tauri::AppHandle;

use crate::supervision::{Dispatch, Message, Task};
use crate::swarm::sub_agent::{SubAgentResult, SubAgentStatus, SubAgentTask};

/// The model-facing tool names this module owns.
pub const TOOL_NAMES: [&str; 4] = [
    "thread_history",
    "thread_search",
    "run_inspect",
    "worker_result",
];

/// True when `name` is one of the recall tools owned here.
///
/// The tool dispatcher in `swarm::tools` routes on this predicate so the four
/// arms stay in one place and cannot drift from [`TOOL_NAMES`].
pub fn handles(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
}

// ── Bounds ──────────────────────────────────────────────────────────────────

const THREAD_HISTORY_DEFAULT_LIMIT: usize = 10;
const THREAD_HISTORY_MAX_LIMIT: usize = 50;

const THREAD_SEARCH_DEFAULT_LIMIT: usize = 10;
const THREAD_SEARCH_MAX_LIMIT: usize = 50;

const RUN_INSPECT_DEFAULT_LIMIT: usize = 20;
const RUN_INSPECT_MAX_LIMIT: usize = 100;

const WORKER_LIST_DEFAULT_LIMIT: usize = 10;
const WORKER_LIST_MAX_LIMIT: usize = 50;

/// Characters of a worker's `output` per page. Char-based, not byte-based:
/// UTF-8 boundaries must survive the slice.
const WORKER_OUTPUT_DEFAULT_LIMIT: usize = 4_000;
const WORKER_OUTPUT_MAX_LIMIT: usize = 8_000;

/// Excerpts handed back inside JSON cards.
const MAX_GOAL_CHARS: usize = 240;
const MAX_SUMMARY_CHARS: usize = 600;
const MAX_SNIPPET_CHARS: usize = 240;
const MAX_TURN_CONTENT_CHARS: usize = 1_500;
const MAX_TOOL_ARGUMENT_CHARS: usize = 200;
const MAX_TOOL_OUTPUT_CHARS: usize = 400;
const MAX_MESSAGE_BODY_CHARS: usize = 1_200;

/// Distinct terms a search query may carry. The rest are dropped so a pasted
/// paragraph cannot turn into a full-table AND chain.
const MAX_SEARCH_TERMS: usize = 8;

// ── Tool schemas ────────────────────────────────────────────────────────────

/// The four recall tool declarations, in the `default_tool_schemas` shape
/// (`name` / `description` / `input_schema`).
///
/// Returned separately from `swarm::llm::default_tool_schemas` so this file
/// stays the only owner of the definitions; the wiring point is one
/// `out.extend(crate::swarm::recall::tool_schemas())`.
pub fn tool_schemas() -> Vec<Value> {
    vec![
        json!({
            "name": "thread_history",
            "description": "Read the durable history of one conversation thread in this project: every run (session) in the thread, oldest first, with goal, status, summary, turns and timestamps. Defaults to the calling session's thread. Read-only and project-scoped; a thread from another project is simply not found. Paginate with limit/offset (next_offset is null on the last page). Use run_inspect on a run_id to page through that run's transcript.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string", "description": "Thread id to read (default: the calling session's thread)" },
                    "limit": { "type": "integer", "description": "Runs per page, 1-50 (default 10)" },
                    "offset": { "type": "integer", "description": "Run offset for pagination (default 0)" },
                },
            },
        }),
        json!({
            "name": "thread_search",
            "description": "Search this project's durable conversation history across ALL threads: run goals, summaries, chat messages and tool output. Terms are case-insensitive and all must match. Returns matching runs, best/newest first, with matched_in (goal/summary/message), a snippet, and the thread_id/run_id for follow-up. Read-only and scoped to this project only. Paginate with limit/offset.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search terms separated by spaces; all terms must match" },
                    "limit": { "type": "integer", "description": "Hits per page, 1-50 (default 10)" },
                    "offset": { "type": "integer", "description": "Hit offset for pagination (default 0)" },
                },
                "required": ["query"],
            },
        }),
        json!({
            "name": "run_inspect",
            "description": "Inspect one durable run (session) in this project: its metadata plus a paginated transcript of user/assistant turns with compact tool traces (name, status, argument preview, output excerpt). Use a run_id from thread_history, thread_search or a worker notice. Read-only and project-scoped: a run outside this project is reported as not found. Paginate with limit/offset over the turns, oldest first.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "run_id": { "type": "string", "description": "Run/session id to inspect" },
                    "role": { "type": "string", "enum": ["user", "assistant"], "description": "Optional role filter applied before pagination" },
                    "limit": { "type": "integer", "description": "Turns per page, 1-100 (default 20)" },
                    "offset": { "type": "integer", "description": "Turn offset for pagination (default 0)" },
                },
                "required": ["run_id"],
            },
        }),
        json!({
            "name": "worker_result",
            "description": "Retrieve a delegated or supervised worker's durable result — status, summary, findings, changed files and the full output (paged by characters with output_limit/output_offset) — without relying on a notification. Identify the worker with worker_id (sub-agent id), task_id or dispatch_id; call with no id to page through the workers delegated from this thread/run. Legacy supervised parent ids (a session id stored as the parent thread, a task id as the parent) are handled. Read-only and project-scoped: a worker from another project is not found.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "worker_id": { "type": "string", "description": "Sub-agent id (sub-agent-...); sub_agent_id and id are accepted aliases" },
                    "task_id": { "type": "string", "description": "Supervision task id (task-...); returns its newest dispatch result" },
                    "dispatch_id": { "type": "string", "description": "Supervision dispatch id (dispatch-...)" },
                    "list": { "type": "boolean", "description": "Force listing mode even when an id is given" },
                    "limit": { "type": "integer", "description": "Workers per list page, 1-50 (default 10)" },
                    "offset": { "type": "integer", "description": "Worker list offset (default 0)" },
                    "output_limit": { "type": "integer", "description": "Characters of worker output per page, 1-8000 (default 4000)" },
                    "output_offset": { "type": "integer", "description": "Character offset into the worker output (default 0)" },
                },
            },
        }),
    ]
}

// ── Dispatcher ──────────────────────────────────────────────────────────────

/// Execute one recall tool call, scoped to the calling session.
///
/// Returns the model-facing JSON text (bounded by the per-field excerpt
/// limits above; the caller's `bound()` applies the byte cap on top). Errors
/// are `Err(String)` so the tool runner renders them as `Tool error: ...`.
pub async fn execute(
    app_handle: &AppHandle,
    sandbox_root: &str,
    name: &str,
    args: &Value,
) -> Result<String, String> {
    if !handles(name) {
        return Err(format!("Unknown recall tool '{}'.", name));
    }
    let scope = resolve_scope(app_handle, sandbox_root);
    let project_conn = crate::db::get_db_connection(app_handle, &scope.project_dir)?;
    match name {
        "thread_history" => {
            let (limit, offset) =
                page_args(args, THREAD_HISTORY_DEFAULT_LIMIT, THREAD_HISTORY_MAX_LIMIT)?;
            let thread_id = arg_str(args, &["thread_id", "thread"])
                .map(str::to_string)
                .or_else(|| scope.thread_id.clone())
                .ok_or_else(|| {
                    "thread_history needs a thread_id: this session has no resolvable thread. \
                     Pass the thread id shown by delegate_task or a worker notice."
                        .to_string()
                })?;
            thread_history_response(&project_conn, &scope, &thread_id, limit, offset)
        }
        "thread_search" => {
            let query = arg_str(args, &["query", "q"])
                .ok_or_else(|| "thread_search requires a non-empty 'query'.".to_string())?;
            let (limit, offset) =
                page_args(args, THREAD_SEARCH_DEFAULT_LIMIT, THREAD_SEARCH_MAX_LIMIT)?;
            search_threads_response(&project_conn, &scope, query, limit, offset)
        }
        "run_inspect" => {
            let run_id = arg_str(args, &["run_id", "session_id", "run", "id"])
                .ok_or_else(|| "run_inspect requires 'run_id'.".to_string())?;
            let role = arg_str(args, &["role"]).map(|role| role.to_ascii_lowercase());
            let (limit, offset) =
                page_args(args, RUN_INSPECT_DEFAULT_LIMIT, RUN_INSPECT_MAX_LIMIT)?;
            inspect_run_response(
                &project_conn,
                &scope,
                run_id,
                role.as_deref(),
                limit,
                offset,
            )
        }
        "worker_result" => {
            let supervision_conn = crate::supervision::db_conn(app_handle).ok();
            let worker_id = arg_str(args, &["worker_id", "sub_agent_id", "id"]);
            let task_id = arg_str(args, &["task_id", "task"]);
            let dispatch_id = arg_str(args, &["dispatch_id", "dispatch"]);
            let list_only = arg_bool(args, "list")?.unwrap_or(false);
            let has_id = worker_id.is_some() || task_id.is_some() || dispatch_id.is_some();
            if has_id && !list_only {
                let worker = resolve_worker(
                    &project_conn,
                    supervision_conn.as_deref(),
                    &scope,
                    worker_id,
                    task_id,
                    dispatch_id,
                )?;
                let output_limit = arg_u64(args, "output_limit")?
                    .map(|value| value as usize)
                    .unwrap_or(WORKER_OUTPUT_DEFAULT_LIMIT)
                    .clamp(1, WORKER_OUTPUT_MAX_LIMIT);
                let output_offset = arg_u64(args, "output_offset")?
                    .map(|value| value as usize)
                    .unwrap_or(0);
                worker_result_response(
                    supervision_conn.as_deref(),
                    &scope,
                    &worker,
                    output_limit,
                    output_offset,
                )
            } else {
                let (limit, offset) =
                    page_args(args, WORKER_LIST_DEFAULT_LIMIT, WORKER_LIST_MAX_LIMIT)?;
                worker_list_response(
                    &project_conn,
                    supervision_conn.as_deref(),
                    &scope,
                    limit,
                    offset,
                )
            }
        }
        _ => Err(format!("Unknown recall tool '{}'.", name)),
    }
}

// ── Argument helpers ────────────────────────────────────────────────────────

/// First non-empty string among `keys`. Trimmed; `None` when absent/blank.
fn arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        args.get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    })
}

/// A non-negative integer argument. Wrong types are errors, not defaults: a
/// model that passes `offset: -3` should be told, not silently reset.
fn arg_u64(args: &Value, key: &str) -> Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("'{key}' must be a non-negative integer, got {number}")),
        Some(other) => Err(format!(
            "'{key}' must be a non-negative integer, got {}",
            other
        )),
    }
}

/// A boolean argument.
fn arg_bool(args: &Value, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(other) => Err(format!("'{key}' must be true or false, got {}", other)),
    }
}

/// `(limit, offset)` from the call, with `limit` clamped to `1..=max`.
fn page_args(
    args: &Value,
    default_limit: usize,
    max_limit: usize,
) -> Result<(usize, usize), String> {
    let limit = arg_u64(args, "limit")?
        .map(|value| value as usize)
        .unwrap_or(default_limit)
        .clamp(1, max_limit);
    let offset = arg_u64(args, "offset")?
        .map(|value| value as usize)
        .unwrap_or(0);
    Ok((limit, offset))
}

// ── Text helpers ────────────────────────────────────────────────────────────

/// `text` capped at `max_chars` on char boundaries, with a `truncated` flag.
fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    if text.chars().count() <= max_chars {
        return (text.to_string(), false);
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("...");
    (out, true)
}

/// A character window `[offset, offset + limit)` of `text`, never splitting a
/// UTF-8 sequence. Returns `(slice, total_chars, has_more)`.
fn page_chars(text: &str, offset: usize, limit: usize) -> (String, usize, bool) {
    let total = text.chars().count();
    if limit == 0 || offset >= total {
        return (String::new(), total, false);
    }
    let slice: String = text.chars().skip(offset).take(limit).collect();
    let returned = slice.chars().count();
    let has_more = offset + returned < total;
    (slice, total, has_more)
}

// ── Pagination ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Serialize)]
struct PageInfo {
    offset: usize,
    limit: usize,
    total: usize,
    returned: usize,
    has_more: bool,
    /// Set only while another page exists; the model's cursor for the next
    /// call. `null` on the last page means "stop".
    next_offset: Option<usize>,
}

/// Slice `items` to one page. `offset` past the end is an empty page, not an
/// error: the model may have raced a deletion.
fn paginate<T: Clone>(items: &[T], offset: usize, limit: usize) -> (Vec<T>, PageInfo) {
    let total = items.len();
    let start = offset.min(total);
    let end = start.saturating_add(limit).min(total);
    let page: Vec<T> = items[start..end].to_vec();
    let has_more = end < total;
    let info = PageInfo {
        offset,
        limit,
        total,
        returned: page.len(),
        has_more,
        next_offset: has_more.then_some(end),
    };
    (page, info)
}

fn page_info_json(info: &PageInfo) -> Value {
    json!({
        "offset": info.offset,
        "limit": info.limit,
        "total": info.total,
        "returned": info.returned,
        "has_more": info.has_more,
        "next_offset": info.next_offset,
    })
}

// ── Caller scope ────────────────────────────────────────────────────────────

/// The project/thread/run the calling tool call belongs to.
///
/// `session_id` is the id installed by `with_active_tool_session` — a harness
/// session id for the main loop and a delegate sub-agent, or whatever the
/// supervised runner inherited (possibly a thread or task id, handled below).
/// `thread_id` is the resolved conversation; the harness convention is that a
/// session without an explicit thread is its own thread key.
#[derive(Debug, Clone)]
struct RecallScope {
    session_id: Option<String>,
    thread_id: Option<String>,
    project_dir: String,
    worktree: Option<String>,
    /// The calling agent's world id (a sub-agent id inside a worker run).
    agent_id: Option<String>,
}

impl RecallScope {
    fn project_key(&self) -> String {
        let trimmed = self.project_dir.trim().trim_end_matches(['/', '\\']);
        crate::db::project_pool_key(if trimmed.is_empty() {
            self.project_dir.as_str()
        } else {
            trimmed
        })
    }

    /// Whether `dir` (a session meta's or supervision task's recorded project)
    /// belongs to this scope's project. A missing dir is trusted: the row came
    /// from this project's own DB. Trailing separators are trimmed because
    /// `project_pool_key` hashes the raw string.
    fn in_project(&self, dir: Option<&str>) -> bool {
        match dir
            .map(str::trim)
            .map(|dir| dir.trim_end_matches(['/', '\\']))
            .filter(|dir| !dir.is_empty())
        {
            Some(dir) => crate::db::project_pool_key(dir) == self.project_key(),
            None => true,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "project_dir": self.project_dir,
            "thread_id": self.thread_id,
            "session_id": self.session_id,
        })
    }
}

/// Resolve the caller's scope.
///
/// Live session state wins: it carries the real project dir, thread id and
/// worktree. Otherwise the active id is resolved through durable records so a
/// supervised worker whose parent already ended, or a caller whose active id
/// is a thread/task id (legacy supervised parents), still lands on the right
/// project and thread. A sub-agent with no session of its own follows its
/// durable `parent_session_id`.
fn resolve_scope(app: &AppHandle, sandbox_root: &str) -> RecallScope {
    let session_id = crate::swarm::tools::active_tool_session()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty());
    let agent_id = crate::swarm::tools::active_agent_id()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty());
    // Never the raw sandbox root first: a worktree checkout is a different
    // SQLite file, and history/memory belong to the project.
    let fallback_dir = crate::swarm::tools::active_project_root()
        .map(|dir| dir.trim().to_string())
        .filter(|dir| !dir.is_empty())
        .unwrap_or_else(|| sandbox_root.to_string());

    if let Some(state) = session_id
        .as_deref()
        .and_then(|id| crate::agent::harness::SESSIONS.lock().get(id).cloned())
    {
        let project_dir = if state.dir.trim().is_empty() {
            fallback_dir
        } else {
            state.dir.clone()
        };
        let thread_id = state
            .thread_id
            .clone()
            .map(|thread| thread.trim().to_string())
            .filter(|thread| !thread.is_empty())
            .unwrap_or_else(|| state.session_id.clone());
        return RecallScope {
            session_id: Some(state.session_id),
            thread_id: Some(thread_id),
            project_dir,
            worktree: state.worktree,
            agent_id,
        };
    }

    let project_conn = crate::db::get_db_connection(app, &fallback_dir).ok();
    let supervision_conn = crate::supervision::db_conn(app).ok();

    let mut thread_id = session_id.as_deref().and_then(|id| {
        resolve_thread_id(project_conn.as_deref(), supervision_conn.as_deref(), id, 0)
    });
    if thread_id.is_none() {
        // A sub-agent caller (delegate or supervised worker) has no session of
        // its own in the registry; its durable parent link is the scope.
        if let (Some(sub_id), Some(conn)) = (agent_id.as_deref(), project_conn.as_deref()) {
            if let Ok(Some(task)) = load_sub_agent_task_conn(conn, sub_id) {
                thread_id = resolve_thread_id(
                    project_conn.as_deref(),
                    supervision_conn.as_deref(),
                    &task.parent_session_id,
                    0,
                );
            }
        }
    }
    RecallScope {
        session_id,
        thread_id,
        project_dir: fallback_dir,
        worktree: None,
        agent_id,
    }
}

/// Resolve an id to a thread key, following legacy supervised lineage.
///
/// Accepted shapes, in order: a run/session id (its durable meta carries the
/// thread), a plain thread id, a supervision task id (its parent_thread_id /
/// parent_run_id lead to the thread), and finally the harness fallback that an
/// unknown id is its own thread key. Depth-capped: a cyclic lineage cannot
/// spin.
fn resolve_thread_id(
    project_conn: Option<&Connection>,
    supervision_conn: Option<&Connection>,
    id: &str,
    depth: u8,
) -> Option<String> {
    let id = id.trim();
    if id.is_empty() || depth > 4 {
        return None;
    }
    if let Some(conn) = project_conn {
        if let Some(meta) = read_session_meta_by_session(conn, id) {
            return Some(meta.thread_id);
        }
        if thread_exists(conn, id) {
            return Some(id.to_string());
        }
    }
    if let Some(conn) = supervision_conn {
        if let Some((parent_thread, parent_run)) = supervision_task_parent(conn, id) {
            if let Some(thread) = parent_thread.as_deref().and_then(|parent| {
                resolve_thread_id(project_conn, supervision_conn, parent, depth + 1)
            }) {
                return Some(thread);
            }
            if let Some(thread) = parent_run.as_deref().and_then(|parent| {
                resolve_thread_id(project_conn, supervision_conn, parent, depth + 1)
            }) {
                return Some(thread);
            }
            return parent_thread.or(parent_run);
        }
    }
    // Harness convention: a session with no explicit thread is its own thread
    // key, so an unrecognized id is still a usable (narrow) thread scope.
    Some(id.to_string())
}

// ── Project DB reads (sessions, runs, turns) ────────────────────────────────

/// One durable session (run) as recorded in the latest `session.meta` row.
#[derive(Debug, Clone)]
struct SessionMeta {
    session_id: String,
    thread_id: String,
    dir: Option<String>,
    worktree: Option<String>,
    worktree_branch: Option<String>,
    status: String,
    prompt: String,
    started_at_ms: u64,
    ended_at_ms: Option<u64>,
    turns_used: u64,
    summary: Option<String>,
    error: Option<String>,
    task_seq: u64,
}

fn parse_session_meta(session_id: &str, payload: &str) -> Option<SessionMeta> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let thread_id = value
        .get("thread_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|thread| !thread.is_empty())
        .unwrap_or(session_id)
        .to_string();
    Some(SessionMeta {
        session_id: session_id.to_string(),
        thread_id,
        dir: value.get("dir").and_then(Value::as_str).map(str::to_string),
        worktree: value
            .get("worktree")
            .and_then(Value::as_str)
            .map(str::to_string),
        worktree_branch: value
            .get("worktree_branch")
            .and_then(Value::as_str)
            .map(str::to_string),
        status: value
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        prompt: value
            .get("prompt")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        started_at_ms: value
            .get("started_at_ms")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        ended_at_ms: value.get("ended_at_ms").and_then(Value::as_u64),
        turns_used: value.get("turns_used").and_then(Value::as_u64).unwrap_or(0),
        summary: value
            .get("last_summary")
            .and_then(Value::as_str)
            .filter(|summary| !summary.trim().is_empty())
            .map(str::to_string),
        error: value
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string),
        task_seq: value.get("task_seq").and_then(Value::as_u64).unwrap_or(0),
    })
}

/// Latest `session.meta` per session, oldest row first. An absent
/// `agent_events` table (a fresh project DB) is an empty history, not an error.
fn read_all_session_metas(conn: &Connection) -> Vec<SessionMeta> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT session_id, payload FROM agent_events
         WHERE kind = 'session.meta'
           AND id IN (
                SELECT MAX(id) FROM agent_events WHERE kind = 'session.meta' GROUP BY session_id
           )
         ORDER BY id ASC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return Vec::new();
    };
    rows.flatten()
        .filter_map(|(session_id, payload)| parse_session_meta(&session_id, &payload))
        .collect()
}

/// The latest meta row for one session, when the session is recorded here.
fn read_session_meta_by_session(conn: &Connection, session_id: &str) -> Option<SessionMeta> {
    let payload: Option<String> = conn
        .query_row(
            "SELECT payload FROM agent_events
             WHERE session_id = ?1 AND kind = 'session.meta'
             ORDER BY id DESC LIMIT 1",
            params![session_id],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    payload
        .as_deref()
        .and_then(|payload| parse_session_meta(session_id, payload))
}

/// Whether any recorded session belongs to `thread_id` in this project DB.
fn thread_exists(conn: &Connection, thread_id: &str) -> bool {
    read_all_session_metas(conn)
        .iter()
        .any(|meta| meta.thread_id == thread_id)
}

/// One `chat.turn` row with the compact tool trace the model needs.
#[derive(Debug, Clone)]
struct ToolTrace {
    name: String,
    status: Option<String>,
    arguments: Option<String>,
    output_excerpt: Option<String>,
}

#[derive(Debug, Clone)]
struct TurnRecord {
    seq: i64,
    role: String,
    content: String,
    ts: Option<i64>,
    tools: Vec<ToolTrace>,
}

fn parse_turn(seq: i64, payload: &str) -> Option<TurnRecord> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let tools: Vec<ToolTrace> = value
        .get("parts")
        .and_then(|parts| parts.get("tools"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let name = item.get("name").and_then(Value::as_str)?.to_string();
                    let status = item
                        .get("status")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let arguments = item.get("arguments").map(|value| match value {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    });
                    let output_excerpt = item
                        .get("output")
                        .and_then(Value::as_str)
                        .map(|output| truncate_chars(output, MAX_TOOL_OUTPUT_CHARS).0);
                    Some(ToolTrace {
                        name,
                        status,
                        arguments,
                        output_excerpt,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(TurnRecord {
        seq,
        role: value
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        content: value
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        ts: value.get("ts").and_then(Value::as_i64),
        tools,
    })
}

/// `chat.turn` rows for one session, oldest first, with `seq` from the row.
fn read_chat_turns(conn: &Connection, session_id: &str) -> Vec<TurnRecord> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT seq, payload FROM agent_events
         WHERE session_id = ?1 AND kind = 'chat.turn'
         ORDER BY seq ASC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![session_id], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    }) else {
        return Vec::new();
    };
    rows.flatten()
        .filter_map(|(seq, payload)| parse_turn(seq, &payload))
        .collect()
}

fn count_chat_turns(conn: &Connection, session_id: &str) -> usize {
    conn.query_row(
        "SELECT COUNT(*) FROM agent_events WHERE session_id = ?1 AND kind = 'chat.turn'",
        params![session_id],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count.max(0) as usize)
    .unwrap_or(0)
}

// ── thread_history ──────────────────────────────────────────────────────────

fn run_card(conn: &Connection, scope: &RecallScope, meta: &SessionMeta) -> Value {
    let goal_text = if meta.prompt.trim().is_empty() {
        "(no prompt recorded)"
    } else {
        meta.prompt.trim()
    };
    let (goal, _) = truncate_chars(goal_text, MAX_GOAL_CHARS);
    let summary = meta
        .summary
        .as_deref()
        .map(|summary| truncate_chars(summary, MAX_SUMMARY_CHARS).0);
    json!({
        "run_id": meta.session_id,
        "session_id": meta.session_id,
        "thread_id": meta.thread_id,
        "task_seq": meta.task_seq,
        "goal": goal,
        "status": meta.status,
        "started_at_ms": meta.started_at_ms,
        "ended_at_ms": meta.ended_at_ms,
        "turns_used": meta.turns_used,
        "summary": summary,
        "error": meta.error,
        "worktree": meta.worktree,
        "worktree_branch": meta.worktree_branch,
        "message_count": count_chat_turns(conn, &meta.session_id),
        "current": scope.session_id.as_deref() == Some(meta.session_id.as_str()),
    })
}

fn thread_history_response(
    conn: &Connection,
    scope: &RecallScope,
    thread_id: &str,
    limit: usize,
    offset: usize,
) -> Result<String, String> {
    // Scope: this project's DB only, and each meta's own dir must agree —
    // a thread id from another project has no rows here, and a copied row is
    // filtered by the dir check instead of widening the read.
    let mut runs: Vec<SessionMeta> = read_all_session_metas(conn)
        .into_iter()
        .filter(|meta| meta.thread_id == thread_id && scope.in_project(meta.dir.as_deref()))
        .collect();
    runs.sort_by(|a, b| {
        a.task_seq
            .cmp(&b.task_seq)
            .then(a.started_at_ms.cmp(&b.started_at_ms))
            .then(a.session_id.cmp(&b.session_id))
    });
    let (page, info) = paginate(&runs, offset, limit);
    let cards: Vec<Value> = page
        .iter()
        .map(|meta| run_card(conn, scope, meta))
        .collect();
    let body = json!({
        "tool": "thread_history",
        "thread_id": thread_id,
        "scope": scope.to_json(),
        "page": page_info_json(&info),
        "runs": cards,
        "note": if runs.is_empty() {
            "No runs recorded for this thread in this project. Check the thread id, or use thread_search to find the right run."
        } else {
            "Pass a run_id to run_inspect to page through that run's transcript."
        },
    });
    serde_json::to_string_pretty(&body).map_err(|e| e.to_string())
}

// ── thread_search ───────────────────────────────────────────────────────────

/// Lowercased, de-duplicated search terms. Quotes are stripped so a model that
/// passes `"flaky test"` as one quoted argument still searches two terms.
fn search_terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = query
        .split_whitespace()
        .map(|term| {
            term.trim_matches(|c: char| c == '"' || c == '\'')
                .to_lowercase()
        })
        .filter(|term| !term.is_empty())
        .collect();
    terms.sort();
    terms.dedup();
    terms.truncate(MAX_SEARCH_TERMS);
    terms
}

/// Everything in one `chat.turn` payload a search should see: the content,
/// tool names, tool argument previews and tool outputs. JSON keys never match
/// on their own because only these fields are extracted.
fn turn_searchable_text(payload: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(content) = payload.get("content").and_then(Value::as_str) {
        parts.push(content.to_string());
    }
    if let Some(tools) = payload
        .get("parts")
        .and_then(|parts| parts.get("tools"))
        .and_then(Value::as_array)
    {
        for tool in tools {
            if let Some(name) = tool.get("name").and_then(Value::as_str) {
                parts.push(name.to_string());
            }
            if let Some(arguments) = tool.get("arguments") {
                parts.push(match arguments {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                });
            }
            if let Some(output) = tool.get("output").and_then(Value::as_str) {
                parts.push(output.to_string());
            }
        }
    }
    parts.join("\n")
}

/// Chat-turn rows whose payload contains every term. SQLite `instr` over
/// `lower(payload)` is only the prefilter; each hit is re-verified against the
/// extracted fields so a match on a JSON key alone cannot report a false hit.
fn message_matches(conn: &Connection, terms: &[String]) -> Vec<(String, String)> {
    if terms.is_empty() {
        return Vec::new();
    }
    let mut sql =
        String::from("SELECT session_id, payload FROM agent_events WHERE kind = 'chat.turn'");
    for index in 0..terms.len() {
        sql.push_str(&format!(" AND instr(lower(payload), ?{}) > 0", index + 1));
    }
    sql.push_str(" ORDER BY session_id ASC, seq ASC");
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params_from_iter(terms.iter().map(String::as_str)), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return Vec::new();
    };
    rows.flatten()
        .filter_map(|(session_id, payload)| {
            let value: Value = serde_json::from_str(&payload).ok()?;
            let text = turn_searchable_text(&value);
            let lower = text.to_lowercase();
            if terms.iter().all(|term| lower.contains(term.as_str())) {
                Some((session_id, text))
            } else {
                None
            }
        })
        .collect()
}

/// A short window around the first term occurrence, whitespace-collapsed.
fn snippet_around(text: &str, terms: &[String], max_chars: usize) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = collapsed.to_lowercase();
    let first = terms
        .iter()
        .filter_map(|term| lower.find(term.as_str()))
        .min();
    let Some(match_byte) = first else {
        return truncate_chars(&collapsed, max_chars).0;
    };
    // `match_byte` is a byte offset in the lowercased copy; count chars before
    // it instead of slicing the original, which may differ in length.
    let match_char = lower[..match_byte].chars().count();
    let total_chars = collapsed.chars().count();
    let start = match_char.saturating_sub(60);
    let end = (start + max_chars).min(total_chars);
    let mut snippet: String = collapsed
        .chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect();
    if start > 0 {
        snippet.insert_str(0, "...");
    }
    if end < total_chars {
        snippet.push_str("...");
    }
    snippet
}

#[allow(clippy::type_complexity)]
fn search_threads_response(
    conn: &Connection,
    scope: &RecallScope,
    query: &str,
    limit: usize,
    offset: usize,
) -> Result<String, String> {
    let terms = search_terms(query);
    if terms.is_empty() {
        return Err("thread_search needs a non-empty 'query'.".to_string());
    }
    let metas: Vec<SessionMeta> = read_all_session_metas(conn)
        .into_iter()
        .filter(|meta| scope.in_project(meta.dir.as_deref()))
        .collect();
    // session_id -> (matched source text, matched_in flag)
    let mut message_hits: std::collections::HashMap<String, (String, &str)> =
        std::collections::HashMap::new();
    for (session_id, text) in message_matches(conn, &terms) {
        message_hits
            .entry(session_id)
            .or_insert_with(|| (text.clone(), "message"));
    }

    #[derive(Clone)]
    struct Hit {
        meta: SessionMeta,
        matched_in: Vec<&'static str>,
        score: usize,
        snippet: String,
    }
    let mut hits: Vec<Hit> = Vec::new();
    for meta in &metas {
        let goal_lower = meta.prompt.to_lowercase();
        let summary_lower = meta.summary.clone().unwrap_or_default().to_lowercase();
        let mut matched_in: Vec<&'static str> = Vec::new();
        if terms.iter().all(|term| goal_lower.contains(term.as_str())) {
            matched_in.push("goal");
        }
        if terms
            .iter()
            .all(|term| summary_lower.contains(term.as_str()))
        {
            matched_in.push("summary");
        }
        let message = message_hits.get(&meta.session_id);
        if message.is_some() {
            matched_in.push("message");
        }
        if matched_in.is_empty() {
            continue;
        }
        let snippet = match message {
            Some((text, _)) => snippet_around(text, &terms, MAX_SNIPPET_CHARS),
            None => {
                let source = if goal_lower.contains(terms[0].as_str()) {
                    meta.prompt.as_str()
                } else {
                    meta.summary.as_deref().unwrap_or_default()
                };
                snippet_around(source, &terms, MAX_SNIPPET_CHARS)
            }
        };
        // Best match first, then most recent.
        let score = matched_in.len() * 10;
        hits.push(Hit {
            meta: meta.clone(),
            matched_in,
            score,
            snippet,
        });
    }
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(b.meta.started_at_ms.cmp(&a.meta.started_at_ms))
            .then(b.meta.session_id.cmp(&a.meta.session_id))
    });

    let total = hits.len();
    let (page, info) = paginate(&hits, offset, limit);
    let cards: Vec<Value> = page
        .iter()
        .map(|hit| {
            let (goal, _) = truncate_chars(
                if hit.meta.prompt.trim().is_empty() {
                    "(no prompt recorded)"
                } else {
                    hit.meta.prompt.trim()
                },
                MAX_GOAL_CHARS,
            );
            json!({
                "run_id": hit.meta.session_id,
                "session_id": hit.meta.session_id,
                "thread_id": hit.meta.thread_id,
                "goal": goal,
                "status": hit.meta.status,
                "started_at_ms": hit.meta.started_at_ms,
                "ended_at_ms": hit.meta.ended_at_ms,
                "matched_in": hit.matched_in,
                "snippet": hit.snippet,
                "message_count": count_chat_turns(conn, &hit.meta.session_id),
            })
        })
        .collect();
    let body = json!({
        "tool": "thread_search",
        "query": query,
        "terms": terms,
        "scope": scope.to_json(),
        "page": page_info_json(&info),
        "hits": cards,
        "note": if total == 0 {
            "No run in this project matched every term. Try fewer or different terms; thread_search only covers this project."
        } else {
            "Pass a run_id to run_inspect, or a thread_id to thread_history, to read the matching work."
        },
    });
    serde_json::to_string_pretty(&body).map_err(|e| e.to_string())
}

// ── run_inspect ─────────────────────────────────────────────────────────────

fn turn_to_json(turn: &TurnRecord) -> Value {
    let (content, truncated) = truncate_chars(&turn.content, MAX_TURN_CONTENT_CHARS);
    let tools: Vec<Value> = turn
        .tools
        .iter()
        .map(|tool| {
            let arguments = tool
                .arguments
                .as_deref()
                .map(|value| truncate_chars(value, MAX_TOOL_ARGUMENT_CHARS).0);
            json!({
                "name": tool.name,
                "status": tool.status,
                "arguments": arguments,
                "output_excerpt": tool.output_excerpt,
            })
        })
        .collect();
    let mut value = json!({
        "seq": turn.seq,
        "role": turn.role,
        "ts": turn.ts,
        "content": content,
        "truncated": truncated,
    });
    if !tools.is_empty() {
        value["tools"] = Value::Array(tools);
    }
    value
}

fn inspect_run_response(
    conn: &Connection,
    scope: &RecallScope,
    run_id: &str,
    role_filter: Option<&str>,
    limit: usize,
    offset: usize,
) -> Result<String, String> {
    if !matches!(role_filter, None | Some("user" | "assistant")) {
        return Err("run_inspect 'role' must be 'user' or 'assistant'.".to_string());
    }
    // Scope: the run must be recorded in this project's DB, and its own dir
    // must agree. Out-of-scope ids read as "not found", never as data.
    let not_found = || format!("Run '{}' was not found in this project's history.", run_id);
    let Some(meta) = read_session_meta_by_session(conn, run_id) else {
        return Err(not_found());
    };
    if !scope.in_project(meta.dir.as_deref()) {
        return Err(not_found());
    }
    let turns = read_chat_turns(conn, run_id);
    let total_items = turns.len();
    let filtered: Vec<TurnRecord> = turns
        .into_iter()
        .filter(|turn| role_filter.is_none_or(|role| turn.role == role))
        .collect();
    let (page, info) = paginate(&filtered, offset, limit);
    let items: Vec<Value> = page.iter().map(turn_to_json).collect();
    let body = json!({
        "tool": "run_inspect",
        "run": run_card(conn, scope, &meta),
        "scope": scope.to_json(),
        "role_filter": role_filter,
        "total_items": total_items,
        "page": page_info_json(&info),
        "items": items,
        "note": if info.has_more {
            "More turns exist; call again with next_offset."
        } else {
            "End of the run's transcript."
        },
    });
    serde_json::to_string_pretty(&body).map_err(|e| e.to_string())
}

// ── Supervision reads (global DB) ───────────────────────────────────────────

fn row_to_supervision_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        id: row.get(0)?,
        project_dir: row.get(1)?,
        parent_thread_id: row.get(2)?,
        parent_run_id: row.get(3)?,
        title: row.get(4)?,
        description: row.get(5)?,
        kind: row.get(6)?,
        status: row.get(7)?,
        worktree: row.get(8)?,
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
    })
}

fn row_to_supervision_dispatch(row: &rusqlite::Row<'_>) -> rusqlite::Result<Dispatch> {
    let files: String = row.get(9)?;
    Ok(Dispatch {
        id: row.get(0)?,
        task_id: row.get(1)?,
        sub_agent_id: row.get(2)?,
        worktree: row.get(3)?,
        status: row.get(4)?,
        started_at_ms: row.get(5)?,
        ended_at_ms: row.get(6)?,
        summary: row.get(7)?,
        error: row.get(8)?,
        changed_files: serde_json::from_str(&files).unwrap_or_default(),
    })
}

const SUPERVISION_TASK_COLUMNS: &str =
    "id, project_dir, parent_thread_id, parent_run_id, title, description, kind, status, worktree, created_at_ms, updated_at_ms";
const SUPERVISION_DISPATCH_COLUMNS: &str =
    "id, task_id, sub_agent_id, worktree, status, started_at_ms, ended_at_ms, summary, error, changed_files_json";

fn supervision_task(conn: &Connection, id: &str) -> Option<Task> {
    conn.query_row(
        &format!("SELECT {SUPERVISION_TASK_COLUMNS} FROM supervision_tasks WHERE id = ?1"),
        params![id],
        row_to_supervision_task,
    )
    .optional()
    .ok()
    .flatten()
}

/// `(parent_thread_id, parent_run_id)` of a supervision task, when the row
/// exists. Missing tables read as "no such task".
fn supervision_task_parent(
    conn: &Connection,
    id: &str,
) -> Option<(Option<String>, Option<String>)> {
    conn.query_row(
        "SELECT parent_thread_id, parent_run_id FROM supervision_tasks WHERE id = ?1",
        params![id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .ok()
    .flatten()
}

fn supervision_dispatch(conn: &Connection, id: &str) -> Option<Dispatch> {
    conn.query_row(
        &format!("SELECT {SUPERVISION_DISPATCH_COLUMNS} FROM supervision_dispatches WHERE id = ?1"),
        params![id],
        row_to_supervision_dispatch,
    )
    .optional()
    .ok()
    .flatten()
}

fn supervision_messages(conn: &Connection, task_id: &str, limit: usize) -> Vec<Message> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, task_id, dispatch_id, kind, body, read, created_at_ms
         FROM supervision_messages WHERE task_id = ?1
         ORDER BY created_at_ms DESC, rowid DESC LIMIT ?2",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![task_id, limit as i64], |row| {
        Ok(Message {
            id: row.get(0)?,
            task_id: row.get(1)?,
            dispatch_id: row.get(2)?,
            kind: row.get(3)?,
            body: row.get(4)?,
            read: row.get::<_, i64>(5)? != 0,
            created_at_ms: row.get(6)?,
        })
    }) else {
        return Vec::new();
    };
    let mut messages: Vec<Message> = rows.flatten().collect();
    messages.reverse();
    messages
}

// ── Sub-agent reads (project DB) ────────────────────────────────────────────

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![table],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

fn row_to_sub_agent_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<SubAgentTask> {
    let status_str: String = row.get(4)?;
    let error: Option<String> = row.get(8)?;
    let target_files: String = row.get(6)?;
    let result_json: Option<String> = row.get(7)?;
    Ok(SubAgentTask {
        sub_agent_id: row.get(0)?,
        parent_session_id: row.get(1)?,
        goal_description: row.get(2)?,
        kind: row.get(3)?,
        status: SubAgentStatus::from_str(&status_str, error.as_deref()),
        context_bundle: None,
        target_files: serde_json::from_str(&target_files).unwrap_or_default(),
        result: result_json
            .as_deref()
            .and_then(|json| serde_json::from_str::<SubAgentResult>(json).ok()),
        turns_used: row.get::<_, i64>(9)?.max(0) as u64,
        max_turns: row.get::<_, i64>(10)?.max(0) as u64,
        depth: row.get::<_, i64>(11)?.max(0) as u32,
        created_at_ms: row.get::<_, i64>(12)?.max(0) as u64,
        completed_at_ms: row
            .get::<_, Option<i64>>(13)?
            .map(|value| value.max(0) as u64),
    })
}

const SUB_AGENT_TASK_COLUMNS: &str = "sub_agent_id, parent_session_id, goal_description, kind, status, context_bundle_json, target_files, result_json, error, turns_used, max_turns, depth, created_at_ms, completed_at_ms";

/// A durable sub-agent row from this project's DB. The project DB *is* the
/// scope: a worker that ran in another project has no row here.
fn load_sub_agent_task_conn(
    conn: &Connection,
    sub_agent_id: &str,
) -> Result<Option<SubAgentTask>, String> {
    if !table_exists(conn, "sub_agent_tasks") {
        return Ok(None);
    }
    conn.query_row(
        &format!("SELECT {SUB_AGENT_TASK_COLUMNS} FROM sub_agent_tasks WHERE sub_agent_id = ?1"),
        params![sub_agent_id],
        row_to_sub_agent_task,
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// Durable sub-agent rows whose `parent_session_id` is any of `parents`
/// (the calling run, its thread, or a legacy parent shape), newest first.
fn list_sub_agent_tasks_conn(
    conn: &Connection,
    parents: &[String],
    limit: usize,
) -> Result<Vec<SubAgentTask>, String> {
    if parents.is_empty() || !table_exists(conn, "sub_agent_tasks") {
        return Ok(Vec::new());
    }
    let placeholders = std::iter::repeat("?")
        .take(parents.len())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT {SUB_AGENT_TASK_COLUMNS} FROM sub_agent_tasks
         WHERE parent_session_id IN ({placeholders})
         ORDER BY created_at_ms DESC LIMIT ?"
    );
    let mut values: Vec<rusqlite::types::Value> = parents
        .iter()
        .map(|parent| rusqlite::types::Value::Text(parent.clone()))
        .collect();
    values.push(rusqlite::types::Value::Integer(limit as i64));
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params_from_iter(values), row_to_sub_agent_task)
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

// ── worker_result ───────────────────────────────────────────────────────────

/// One worker, resolved from whatever records exist for it.
#[derive(Debug, Clone)]
struct WorkerRef {
    sub_agent_id: String,
    task: Option<Task>,
    dispatch: Option<Dispatch>,
    sub_task: Option<SubAgentTask>,
}

impl WorkerRef {
    fn result(&self) -> Option<&SubAgentResult> {
        self.sub_task.as_ref().and_then(|task| task.result.as_ref())
    }

    fn status(&self) -> String {
        if let Some(dispatch) = self.dispatch.as_ref() {
            return dispatch.status.clone();
        }
        if let Some(task) = self.sub_task.as_ref() {
            return match &task.status {
                SubAgentStatus::Pending => "pending".to_string(),
                SubAgentStatus::Running => "running".to_string(),
                SubAgentStatus::Completed { .. } => "completed".to_string(),
                SubAgentStatus::Failed { .. } => "failed".to_string(),
            };
        }
        self.task
            .as_ref()
            .map(|task| task.status.clone())
            .unwrap_or_else(|| "unknown".to_string())
    }

    fn started_at_ms(&self) -> Option<i64> {
        self.dispatch
            .as_ref()
            .map(|dispatch| dispatch.started_at_ms)
            .or_else(|| self.task.as_ref().map(|task| task.created_at_ms))
            .or_else(|| self.sub_task.as_ref().map(|task| task.created_at_ms as i64))
    }

    fn ended_at_ms(&self) -> Option<i64> {
        self.dispatch
            .as_ref()
            .and_then(|dispatch| dispatch.ended_at_ms)
            .or_else(|| {
                self.sub_task
                    .as_ref()
                    .and_then(|task| task.completed_at_ms.map(|v| v as i64))
            })
    }

    fn sort_key(&self) -> i64 {
        self.started_at_ms().unwrap_or(0)
    }
}

/// All workers delegated from the calling thread/run, handling the legacy
/// supervised parent shapes:
///
/// * the current schema keys tasks by `parent_thread_id` + `parent_run_id`;
/// * pre-lineage rows stored the delegating session/run id in
///   `parent_thread_id` — matched by querying that id as a thread too;
/// * a supervised worker's `sub_agent_tasks.parent_session_id` can be the
///   run id, the thread id or (when a task had no parent) the task id — the
///   task-id case arrives through the supervision dispatch's `sub_agent_id`,
///   the other two through the parent list.
fn collect_scope_workers(
    project_conn: &Connection,
    supervision_conn: Option<&Connection>,
    scope: &RecallScope,
) -> Vec<WorkerRef> {
    let mut by_worker: std::collections::HashMap<String, WorkerRef> =
        std::collections::HashMap::new();
    let thread = scope.thread_id.as_deref();
    let session = scope.session_id.as_deref();

    if let Some(conn) = supervision_conn {
        let mut scoped: Vec<crate::supervision::ScopedWorker> = Vec::new();
        if let Some(thread) = thread {
            scoped.extend(
                crate::supervision::workers_for_parent_thread_conn(conn, thread)
                    .unwrap_or_default(),
            );
        }
        if let Some(session) = session {
            scoped.extend(
                crate::supervision::workers_for_parent_run_conn(conn, session).unwrap_or_default(),
            );
            // Legacy: the delegating run id was written into parent_thread_id.
            if thread != Some(session) {
                scoped.extend(
                    crate::supervision::workers_for_parent_thread_conn(conn, session)
                        .unwrap_or_default(),
                );
            }
        }
        for worker in scoped {
            if !scope.in_project(Some(&worker.task.project_dir)) {
                continue;
            }
            by_worker.insert(
                worker.dispatch.sub_agent_id.clone(),
                WorkerRef {
                    sub_agent_id: worker.dispatch.sub_agent_id.clone(),
                    task: Some(worker.task),
                    dispatch: Some(worker.dispatch),
                    sub_task: None,
                },
            );
        }
    }

    // Delegate sub-agents (and supervised workers whose dispatch row is gone)
    // live only in this project's `sub_agent_tasks`, keyed by the parent.
    let mut parents: Vec<String> = Vec::new();
    if let Some(thread) = thread {
        parents.push(thread.to_string());
    }
    if let Some(session) = session.filter(|session| thread != Some(*session)) {
        parents.push(session.to_string());
    }
    if let Ok(tasks) = list_sub_agent_tasks_conn(project_conn, &parents, 200) {
        for task in tasks {
            let entry = by_worker
                .entry(task.sub_agent_id.clone())
                .or_insert_with(|| WorkerRef {
                    sub_agent_id: task.sub_agent_id.clone(),
                    task: None,
                    dispatch: None,
                    sub_task: None,
                });
            if entry.sub_task.is_none() {
                entry.sub_task = Some(task);
            }
        }
    }

    // A supervised worker's durable row can be keyed by the supervision task
    // id (the no-parent fallback in `dispatch_task`), so the parent query
    // above cannot see it. Attach it by the dispatch's sub-agent id instead.
    let missing: Vec<String> = by_worker
        .values()
        .filter(|worker| worker.sub_task.is_none() && !worker.sub_agent_id.is_empty())
        .map(|worker| worker.sub_agent_id.clone())
        .collect();
    for sub_agent_id in missing {
        if let Ok(Some(task)) = load_sub_agent_task_conn(project_conn, &sub_agent_id) {
            if let Some(worker) = by_worker.get_mut(&sub_agent_id) {
                worker.sub_task = Some(task);
            }
        }
    }

    let mut workers: Vec<WorkerRef> = by_worker.into_values().collect();
    workers.sort_by(|a, b| {
        b.sort_key()
            .cmp(&a.sort_key())
            .then(b.sub_agent_id.cmp(&a.sub_agent_id))
    });
    workers
}

const WORKER_NOT_FOUND: &str =
    "No worker matching that id was found in this project. Check the worker_id, task_id or dispatch_id (a worker_result call with no id lists this thread's workers).";

fn resolve_worker(
    project_conn: &Connection,
    supervision_conn: Option<&Connection>,
    scope: &RecallScope,
    worker_id: Option<&str>,
    task_id: Option<&str>,
    dispatch_id: Option<&str>,
) -> Result<WorkerRef, String> {
    if let Some(dispatch_id) = dispatch_id {
        return resolve_worker_by_dispatch(project_conn, supervision_conn, scope, dispatch_id);
    }
    if let Some(task_id) = task_id {
        return resolve_worker_by_task(project_conn, supervision_conn, scope, task_id);
    }
    let Some(worker_id) = worker_id else {
        return Err("worker_result needs a worker_id, task_id or dispatch_id.".to_string());
    };
    // A sub-agent id may belong to a supervised dispatch (global DB) or to a
    // plain delegate (project DB only).
    if let Some(conn) = supervision_conn {
        if let Some(worker) = crate::supervision::worker_for_sub_agent_conn(conn, worker_id)
            .ok()
            .flatten()
        {
            if !scope.in_project(Some(&worker.task.project_dir)) {
                return Err(WORKER_NOT_FOUND.to_string());
            }
            let sub_task = load_sub_agent_task_conn(project_conn, &worker.dispatch.sub_agent_id)?;
            return Ok(WorkerRef {
                sub_agent_id: worker.dispatch.sub_agent_id.clone(),
                task: Some(worker.task),
                dispatch: Some(worker.dispatch),
                sub_task,
            });
        }
    }
    if let Some(sub_task) = load_sub_agent_task_conn(project_conn, worker_id)? {
        return Ok(WorkerRef {
            sub_agent_id: worker_id.to_string(),
            task: None,
            dispatch: None,
            sub_task: Some(sub_task),
        });
    }
    // Be forgiving about id-kind confusion: the notices carry three ids and
    // the model may pass the wrong one in the wrong field.
    if worker_id.starts_with("task-") {
        return resolve_worker_by_task(project_conn, supervision_conn, scope, worker_id);
    }
    if worker_id.starts_with("dispatch-") {
        return resolve_worker_by_dispatch(project_conn, supervision_conn, scope, worker_id);
    }
    Err(WORKER_NOT_FOUND.to_string())
}

fn resolve_worker_by_task(
    project_conn: &Connection,
    supervision_conn: Option<&Connection>,
    scope: &RecallScope,
    task_id: &str,
) -> Result<WorkerRef, String> {
    let Some(conn) = supervision_conn else {
        return Err(WORKER_NOT_FOUND.to_string());
    };
    let Some(task) = supervision_task(conn, task_id) else {
        return Err(WORKER_NOT_FOUND.to_string());
    };
    // Scope: the supervision board is global; a task from another project is
    // reported as not found, never as data.
    if !scope.in_project(Some(&task.project_dir)) {
        return Err(WORKER_NOT_FOUND.to_string());
    }
    let dispatch = crate::supervision::task_dispatches_conn(conn, task_id)
        .unwrap_or_default()
        .into_iter()
        .next();
    let sub_agent_id = dispatch
        .as_ref()
        .map(|dispatch| dispatch.sub_agent_id.clone())
        .unwrap_or_default();
    let sub_task = if sub_agent_id.is_empty() {
        None
    } else {
        load_sub_agent_task_conn(project_conn, &sub_agent_id)?
    };
    Ok(WorkerRef {
        sub_agent_id,
        task: Some(task),
        dispatch,
        sub_task,
    })
}

fn resolve_worker_by_dispatch(
    project_conn: &Connection,
    supervision_conn: Option<&Connection>,
    scope: &RecallScope,
    dispatch_id: &str,
) -> Result<WorkerRef, String> {
    let Some(conn) = supervision_conn else {
        return Err(WORKER_NOT_FOUND.to_string());
    };
    let Some(dispatch) = supervision_dispatch(conn, dispatch_id) else {
        return Err(WORKER_NOT_FOUND.to_string());
    };
    let task = supervision_task(conn, &dispatch.task_id);
    if let Some(task) = task.as_ref() {
        if !scope.in_project(Some(&task.project_dir)) {
            return Err(WORKER_NOT_FOUND.to_string());
        }
    }
    let sub_task = load_sub_agent_task_conn(project_conn, &dispatch.sub_agent_id)?;
    Ok(WorkerRef {
        sub_agent_id: dispatch.sub_agent_id.clone(),
        task,
        dispatch: Some(dispatch),
        sub_task,
    })
}

fn worker_card(worker: &WorkerRef) -> Value {
    let result = worker.result();
    let goal = worker
        .sub_task
        .as_ref()
        .map(|task| task.goal_description.as_str())
        .or_else(|| worker.task.as_ref().map(|task| task.description.as_str()))
        .unwrap_or("");
    let summary = worker
        .dispatch
        .as_ref()
        .and_then(|dispatch| dispatch.summary.as_deref())
        .or_else(|| result.map(|result| result.summary.as_str()))
        .or_else(|| {
            worker
                .sub_task
                .as_ref()
                .and_then(|task| match &task.status {
                    SubAgentStatus::Completed { summary } => Some(summary.as_str()),
                    _ => None,
                })
        });
    let error = worker
        .dispatch
        .as_ref()
        .and_then(|dispatch| dispatch.error.as_deref())
        .or_else(|| result.and_then(|result| result.error.as_deref()))
        .or_else(|| {
            worker
                .sub_task
                .as_ref()
                .and_then(|task| match &task.status {
                    SubAgentStatus::Failed { error } => Some(error.as_str()),
                    _ => None,
                })
        });
    let changed_files = worker
        .dispatch
        .as_ref()
        .map(|dispatch| dispatch.changed_files.clone())
        .filter(|files| !files.is_empty())
        .or_else(|| result.map(|result| result.modified_files.clone()))
        .unwrap_or_default();
    json!({
        "worker_id": worker.sub_agent_id,
        "sub_agent_id": worker.sub_agent_id,
        "task_id": worker
            .task
            .as_ref()
            .map(|task| task.id.clone())
            .or_else(|| worker.dispatch.as_ref().map(|dispatch| dispatch.task_id.clone())),
        "dispatch_id": worker.dispatch.as_ref().map(|dispatch| dispatch.id.clone()),
        "title": worker.task.as_ref().map(|task| task.title.clone()),
        "kind": worker
            .task
            .as_ref()
            .map(|task| task.kind.clone())
            .or_else(|| worker.sub_task.as_ref().map(|task| task.kind.clone())),
        "status": worker.status(),
        "success": result.map(|result| result.success),
        "goal": truncate_chars(goal, MAX_GOAL_CHARS).0,
        "summary": summary.map(|summary| truncate_chars(summary, MAX_SUMMARY_CHARS).0),
        "error": error.map(|error| truncate_chars(error, MAX_SUMMARY_CHARS).0),
        "changed_files": changed_files,
        "has_result": result.is_some(),
        "started_at_ms": worker.started_at_ms(),
        "ended_at_ms": worker.ended_at_ms(),
    })
}

fn worker_detail(worker: &WorkerRef) -> Value {
    let result = worker.result();
    let findings: Vec<Value> = result
        .map(|result| {
            result
                .findings
                .iter()
                .map(|finding| {
                    json!({
                        "type": finding.finding_type,
                        "description": finding.description,
                        "file": finding.file,
                        "details": finding.details,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut detail = worker_card(worker);
    let object = detail.as_object_mut().expect("worker_card is an object");
    object.insert(
        "parent_thread_id".to_string(),
        json!(worker
            .task
            .as_ref()
            .and_then(|task| task.parent_thread_id.clone())),
    );
    object.insert(
        "parent_run_id".to_string(),
        json!(worker
            .task
            .as_ref()
            .and_then(|task| task.parent_run_id.clone())),
    );
    // A delegate worker (no supervision row) carries its raw parent link.
    if worker.task.is_none() {
        object.insert(
            "parent_session_id".to_string(),
            json!(worker
                .sub_task
                .as_ref()
                .map(|task| task.parent_session_id.clone())),
        );
    }
    object.insert(
        "turns_used".to_string(),
        json!(worker
            .sub_task
            .as_ref()
            .map(|task| task.turns_used)
            .or_else(|| result.map(|result| result.turns_used))),
    );
    object.insert(
        "max_turns".to_string(),
        json!(worker.sub_task.as_ref().map(|task| task.max_turns)),
    );
    object.insert(
        "time_ms".to_string(),
        json!(result.map(|result| result.time_ms)),
    );
    object.insert(
        "tokens_used".to_string(),
        json!(result.map(|result| result.tokens_used)),
    );
    object.insert(
        "worktree".to_string(),
        json!(worker
            .dispatch
            .as_ref()
            .and_then(|dispatch| dispatch.worktree.clone())
            .or_else(|| worker.task.as_ref().and_then(|task| task.worktree.clone()))),
    );
    object.insert("findings".to_string(), Value::Array(findings));
    detail
}

fn worker_result_response(
    supervision_conn: Option<&Connection>,
    scope: &RecallScope,
    worker: &WorkerRef,
    output_limit: usize,
    output_offset: usize,
) -> Result<String, String> {
    let result = worker.result();
    // The full output, or the summary when the output is empty (a summary-only
    // completion is still the worker's report).
    let full_output = result
        .map(|result| result.output.as_str())
        .filter(|output| !output.trim().is_empty())
        .or_else(|| result.map(|result| result.summary.as_str()))
        .unwrap_or("");
    let (text, total_chars, has_more) = page_chars(full_output, output_offset, output_limit);
    let next_offset = has_more.then_some(output_offset + text.chars().count());

    let messages: Vec<Value> = worker
        .task
        .as_ref()
        .and_then(|task| supervision_conn.map(|conn| (task, conn)))
        .map(|(task, conn)| {
            supervision_messages(conn, &task.id, 5)
                .into_iter()
                .map(|message| {
                    json!({
                        "kind": message.kind,
                        "dispatch_id": message.dispatch_id,
                        "body": truncate_chars(&message.body, MAX_MESSAGE_BODY_CHARS).0,
                        "created_at_ms": message.created_at_ms,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let note = if result.is_none() {
        match worker.status().as_str() {
            "running" | "paused" => "The worker is still running; no result yet. Keep working and call worker_result again after the worker_done notice.",
            "queued" => "The worker is queued and has not started; no result yet.",
            _ => "No durable result was recorded for this worker (it may have been interrupted before settling).",
        }
    } else if has_more {
        "More output exists; call worker_result again with output_offset=next_offset."
    } else {
        "End of the worker's output."
    };

    let body = json!({
        "tool": "worker_result",
        "worker": worker_detail(worker),
        "output": {
            "offset": output_offset,
            "limit": output_limit,
            "total_chars": total_chars,
            "returned_chars": text.chars().count(),
            "has_more": has_more,
            "next_offset": next_offset,
            "text": text,
        },
        "messages": messages,
        "scope": scope.to_json(),
        "note": note,
    });
    serde_json::to_string_pretty(&body).map_err(|e| e.to_string())
}

fn worker_list_response(
    project_conn: &Connection,
    supervision_conn: Option<&Connection>,
    scope: &RecallScope,
    limit: usize,
    offset: usize,
) -> Result<String, String> {
    let workers = collect_scope_workers(project_conn, supervision_conn, scope);
    let (page, info) = paginate(&workers, offset, limit);
    let cards: Vec<Value> = page.iter().map(worker_card).collect();
    let body = json!({
        "tool": "worker_result",
        "mode": "list",
        "scope": scope.to_json(),
        "page": page_info_json(&info),
        "workers": cards,
        "note": if workers.is_empty() {
            "No workers have been delegated from this thread/run in this project. delegate_task starts one."
        } else {
            "Call worker_result with a worker_id, task_id or dispatch_id to read that worker's result and page its output."
        },
    });
    serde_json::to_string_pretty(&body).map_err(|e| e.to_string())
}

// ── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn project_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE agent_events (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               session_id TEXT NOT NULL,
               seq INTEGER NOT NULL,
               kind TEXT NOT NULL,
               payload TEXT NOT NULL,
               created_at TEXT NOT NULL
             );
             CREATE TABLE sub_agent_tasks (
               sub_agent_id TEXT PRIMARY KEY,
               parent_session_id TEXT NOT NULL,
               goal_description TEXT NOT NULL,
               kind TEXT NOT NULL DEFAULT 'research',
               status TEXT NOT NULL DEFAULT 'Pending',
               context_bundle_json TEXT,
               target_files TEXT NOT NULL DEFAULT '[]',
               result_json TEXT,
               error TEXT,
               turns_used INTEGER NOT NULL DEFAULT 0,
               max_turns INTEGER NOT NULL DEFAULT 20,
               depth INTEGER NOT NULL DEFAULT 0,
               created_at_ms INTEGER NOT NULL,
               completed_at_ms INTEGER
             );",
        )
        .unwrap();
        conn
    }

    fn supervision_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::supervision::ensure_schema_conn(&conn).unwrap();
        conn
    }

    fn insert_meta(
        conn: &Connection,
        session_id: &str,
        dir: &str,
        thread_id: Option<&str>,
        prompt: &str,
        started_at_ms: u64,
        status: &str,
    ) {
        let payload = json!({
            "session_id": session_id,
            "dir": dir,
            "thread_id": thread_id,
            "status": status,
            "prompt": prompt,
            "started_at_ms": started_at_ms,
            "turns_used": 1,
            "task_seq": started_at_ms,
        });
        conn.execute(
            "INSERT INTO agent_events (session_id, seq, kind, payload, created_at)
             VALUES (?1, 0, 'session.meta', ?2, '2026-01-01T00:00:00')",
            params![session_id, payload.to_string()],
        )
        .unwrap();
    }

    fn insert_turn(
        conn: &Connection,
        session_id: &str,
        seq: i64,
        role: &str,
        content: &str,
        tools: Value,
    ) {
        let payload = json!({
            "role": role,
            "content": content,
            "parts": { "tools": tools },
            "ts": seq * 1000,
        });
        conn.execute(
            "INSERT INTO agent_events (session_id, seq, kind, payload, created_at)
             VALUES (?1, ?2, 'chat.turn', ?3, '2026-01-01T00:00:00')",
            params![session_id, seq, payload.to_string()],
        )
        .unwrap();
    }

    fn insert_sub_agent_task(
        conn: &Connection,
        sub_agent_id: &str,
        parent: &str,
        status: &str,
        status_payload: Option<&str>,
        result: Option<Value>,
        created_at_ms: u64,
    ) {
        conn.execute(
            "INSERT INTO sub_agent_tasks
               (sub_agent_id, parent_session_id, goal_description, kind, status, result_json,
                error, turns_used, max_turns, depth, created_at_ms, completed_at_ms)
             VALUES (?1, ?2, 'worker goal', 'edit', ?3, ?4, ?5, 3, 24, 0, ?6, ?7)",
            params![
                sub_agent_id,
                parent,
                status,
                result.map(|result| result.to_string()),
                status_payload,
                created_at_ms as i64,
                if status == "Pending" || status == "Running" {
                    None
                } else {
                    Some((created_at_ms + 5) as i64)
                },
            ],
        )
        .unwrap();
    }

    fn insert_supervision_task(
        conn: &Connection,
        task_id: &str,
        project_dir: &str,
        parent_thread_id: Option<&str>,
        parent_run_id: Option<&str>,
        status: &str,
    ) {
        conn.execute(
            "INSERT INTO supervision_tasks
               (id, project_dir, parent_thread_id, parent_run_id, title, description, kind,
                status, worktree, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'title', 'description', 'edit', ?5, NULL, 1000, 1000)",
            params![
                task_id,
                project_dir,
                parent_thread_id,
                parent_run_id,
                status
            ],
        )
        .unwrap();
    }

    fn insert_supervision_dispatch(
        conn: &Connection,
        dispatch_id: &str,
        task_id: &str,
        sub_agent_id: &str,
        status: &str,
        summary: Option<&str>,
    ) {
        conn.execute(
            "INSERT INTO supervision_dispatches
               (id, task_id, sub_agent_id, worktree, status, started_at_ms, ended_at_ms,
                summary, error, changed_files_json)
             VALUES (?1, ?2, ?3, NULL, ?4, 1200, 1300, ?5, NULL, '[\"src/a.rs\"]')",
            params![dispatch_id, task_id, sub_agent_id, status, summary],
        )
        .unwrap();
    }

    fn insert_supervision_message(
        conn: &Connection,
        task_id: &str,
        dispatch_id: &str,
        kind: &str,
        body: &str,
    ) {
        conn.execute(
            "INSERT INTO supervision_messages
               (id, task_id, dispatch_id, kind, body, read, created_at_ms)
             VALUES ('msg-1', ?1, ?2, ?3, ?4, 0, 1300)",
            params![task_id, dispatch_id, kind, body],
        )
        .unwrap();
    }

    fn scope(project: &str, thread: Option<&str>, session: Option<&str>) -> RecallScope {
        RecallScope {
            session_id: session.map(str::to_string),
            thread_id: thread.map(str::to_string),
            project_dir: project.to_string(),
            worktree: None,
            agent_id: None,
        }
    }

    fn parse_body(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    // -- Schemas and dispatch -------------------------------------------------

    #[test]
    fn handles_only_the_four_recall_tools() {
        for name in TOOL_NAMES {
            assert!(handles(name), "{name}");
        }
        assert!(!handles("view_file"));
        assert!(!handles("thread_historyx"));
        assert!(!handles(""));
    }

    #[test]
    fn tool_schemas_declare_every_recall_tool_with_object_input() {
        let schemas = tool_schemas();
        let names: Vec<&str> = schemas
            .iter()
            .filter_map(|schema| schema.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(names, TOOL_NAMES.to_vec());
        for schema in &schemas {
            let description = schema
                .get("description")
                .and_then(Value::as_str)
                .expect("description");
            assert!(description.len() > 40, "{}", schema["name"]);
            assert_eq!(
                schema["input_schema"]["type"], "object",
                "{} input_schema must be an object",
                schema["name"]
            );
        }
        // The two tools whose missing argument is unrecoverable require it.
        assert_eq!(
            tool_schemas()[1]["input_schema"]["required"][0],
            "query",
            "thread_search must require query"
        );
        assert_eq!(
            tool_schemas()[2]["input_schema"]["required"][0],
            "run_id",
            "run_inspect must require run_id"
        );
    }

    #[test]
    fn arg_helpers_reject_wrong_types_instead_of_defaulting() {
        let args = json!({
            "limit": "ten",
            "offset": -3,
            "list": "yes",
        });
        assert!(arg_u64(&args, "limit").is_err());
        assert!(arg_u64(&args, "offset").is_err());
        assert!(arg_bool(&args, "list").is_err());
        assert_eq!(arg_u64(&args, "missing").unwrap(), None);
        assert_eq!(arg_u64(&json!({ "offset": 2 }), "offset").unwrap(), Some(2));
        assert_eq!(arg_str(&args, &["limit"]), Some("ten"));
        // Blank strings read as absent so a model's `""` is not a lookup key.
        assert_eq!(arg_str(&json!({ "run_id": "  " }), &["run_id"]), None);
    }

    #[test]
    fn page_args_clamps_limit_and_defaults_offset() {
        let (limit, offset) = page_args(&json!({}), 10, 50).unwrap();
        assert_eq!((limit, offset), (10, 0));
        let (limit, offset) = page_args(&json!({ "limit": 500, "offset": 7 }), 10, 50).unwrap();
        assert_eq!((limit, offset), (50, 7));
        let (limit, _) = page_args(&json!({ "limit": 0 }), 10, 50).unwrap();
        assert_eq!(limit, 1);
    }

    // -- Text helpers ---------------------------------------------------------

    #[test]
    fn truncate_chars_is_char_safe() {
        let (text, truncated) = truncate_chars("héllo wörld", 5);
        assert_eq!(text, "héllo...");
        assert!(truncated);
        let (text, truncated) = truncate_chars("abc", 5);
        assert_eq!((text.as_str(), truncated), ("abc", false));
        // Multi-byte characters never split mid-sequence.
        let (text, _) = truncate_chars("世界世界世界", 2);
        assert_eq!(text, "世界...");
    }

    #[test]
    fn page_chars_walks_utf8_output_without_splitting_sequences() {
        let text = "aé世界b".to_string();
        let (first, total, has_more) = page_chars(&text, 0, 3);
        assert_eq!(first, "aé世");
        assert_eq!(total, 5);
        assert!(has_more);
        let (second, _, has_more) = page_chars(&text, 3, 3);
        assert_eq!(second, "界b");
        assert!(!has_more);
        // Out-of-range offsets are empty pages, not errors.
        let (empty, _, _) = page_chars(&text, 99, 3);
        assert_eq!(empty, "");
    }

    #[test]
    fn paginate_reports_next_offset_and_stops_on_the_last_page() {
        let items: Vec<i32> = vec![1, 2, 3, 4, 5];
        let (page, info) = paginate(&items, 0, 2);
        assert_eq!(page, vec![1, 2]);
        assert_eq!(
            (info.total, info.returned, info.has_more, info.next_offset),
            (5, 2, true, Some(2))
        );
        let (page, info) = paginate(&items, 4, 2);
        assert_eq!(page, vec![5]);
        assert_eq!(
            (info.returned, info.has_more, info.next_offset),
            (1, false, None)
        );
        // A page past the end is empty and terminal.
        let (page, info) = paginate(&items, 50, 2);
        assert!(page.is_empty());
        assert!(!info.has_more);
        assert_eq!(info.next_offset, None);
    }

    // -- Scope ----------------------------------------------------------------

    #[test]
    fn in_project_compares_normalized_paths_case_and_separator_insensitive() {
        let s = scope("C:/Proj/HARU", None, None);
        assert!(s.in_project(Some("C:\\proj\\haru")));
        assert!(s.in_project(Some("C:\\PROJ\\HARU\\")));
        assert!(s.in_project(None));
        assert!(!s.in_project(Some("C:\\proj\\other")));
    }

    // -- thread_history -------------------------------------------------------

    #[test]
    fn thread_history_lists_runs_oldest_first_and_paginates() {
        let conn = project_conn();
        insert_meta(
            &conn,
            "run-1",
            "/proj",
            Some("thread-1"),
            "first task",
            100,
            "done",
        );
        insert_meta(
            &conn,
            "run-2",
            "/proj",
            Some("thread-1"),
            "second task",
            200,
            "done",
        );
        insert_meta(
            &conn,
            "run-3",
            "/proj",
            Some("thread-1"),
            "third task",
            300,
            "running",
        );
        insert_meta(
            &conn,
            "run-4",
            "/proj",
            Some("thread-2"),
            "other thread",
            400,
            "done",
        );
        insert_turn(&conn, "run-1", 1, "user", "do the first task", json!([]));

        let scope = scope("/proj", Some("thread-1"), Some("run-3"));
        let body = parse_body(&thread_history_response(&conn, &scope, "thread-1", 2, 0).unwrap());
        assert_eq!(body["thread_id"], "thread-1");
        assert_eq!(body["page"]["total"], 3);
        assert_eq!(body["page"]["returned"], 2);
        assert_eq!(body["page"]["has_more"], true);
        assert_eq!(body["page"]["next_offset"], 2);
        let run_ids: Vec<&str> = body["runs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|run| run["run_id"].as_str().unwrap())
            .collect();
        assert_eq!(run_ids, vec!["run-1", "run-2"]);
        // The card carries what the model needs to follow up.
        assert_eq!(body["runs"][0]["goal"], "first task");
        assert_eq!(body["runs"][0]["message_count"], 1);
        assert_eq!(body["runs"][0]["current"], false);
        assert_eq!(body["runs"][1]["current"], false);

        let body = parse_body(&thread_history_response(&conn, &scope, "thread-1", 2, 2).unwrap());
        let runs = body["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["run_id"], "run-3");
        assert_eq!(runs[0]["current"], true);
        assert_eq!(body["page"]["has_more"], false);
    }

    #[test]
    fn thread_history_is_scoped_to_the_calling_project() {
        let conn = project_conn();
        // The same thread id recorded in another project's rows (a copied DB):
        // the meta's own dir must exclude it.
        insert_meta(
            &conn,
            "run-mine",
            "/proj",
            Some("thread-x"),
            "my run",
            100,
            "done",
        );
        insert_meta(
            &conn,
            "run-copied",
            "/other",
            Some("thread-x"),
            "other project",
            200,
            "done",
        );

        let scope = scope("/proj", Some("thread-x"), None);
        let body = parse_body(&thread_history_response(&conn, &scope, "thread-x", 10, 0).unwrap());
        let runs = body["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0]["run_id"], "run-mine");

        // A thread that simply does not exist here is an honest empty page.
        let body =
            parse_body(&thread_history_response(&conn, &scope, "thread-elsewhere", 10, 0).unwrap());
        assert_eq!(body["page"]["total"], 0);
        assert!(body["runs"].as_array().unwrap().is_empty());
    }

    // -- thread_search --------------------------------------------------------

    #[test]
    fn thread_search_matches_goal_summary_and_messages_with_and_semantics() {
        let conn = project_conn();
        insert_meta(
            &conn,
            "run-1",
            "/proj",
            Some("thread-1"),
            "fix the flaky login test",
            100,
            "done",
        );
        insert_meta(
            &conn,
            "run-2",
            "/proj",
            Some("thread-2"),
            "unrelated work",
            200,
            "done",
        );
        insert_meta(
            &conn,
            "run-3",
            "/proj",
            Some("thread-3"),
            "another area",
            300,
            "done",
        );
        // Summary lives on the meta payload as last_summary.
        conn.execute(
            "UPDATE agent_events SET payload = json_set(payload, '$.last_summary', 'flaky pipeline summary')
             WHERE session_id = 'run-3' AND kind = 'session.meta'",
            [],
        )
        .unwrap();
        insert_turn(
            &conn,
            "run-2",
            1,
            "user",
            "the login page rerenders",
            json!([]),
        );
        insert_turn(
            &conn,
            "run-2",
            2,
            "assistant",
            "",
            json!([
                { "name": "edit_file", "status": "ok", "arguments": "{\"path\": \"src/login.tsx\"}" }
            ]),
        );
        insert_meta(
            &conn,
            "run-out",
            "/other",
            Some("thread-9"),
            "flaky login elsewhere",
            400,
            "done",
        );

        let scope = scope("/proj", None, None);
        let body =
            parse_body(&search_threads_response(&conn, &scope, "flaky login", 10, 0).unwrap());
        let hits = body["hits"].as_array().unwrap();
        // run-1 matches both terms in the goal; run-2 matches "login" in a
        // message and "flaky" nowhere -> AND excludes it; run-3's summary has
        // "flaky" but not "login" -> excluded; the other project is excluded.
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["run_id"], "run-1");
        assert_eq!(hits[0]["thread_id"], "thread-1");
        assert!(hits[0]["snippet"].as_str().unwrap().contains("flaky"));

        // Single term now matches run-2's message and run-3's summary too.
        let body = parse_body(&search_threads_response(&conn, &scope, "flaky", 10, 0).unwrap());
        let hits = body["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 2);
        let matched: Vec<(&str, &str)> = hits
            .iter()
            .map(|hit| {
                (
                    hit["run_id"].as_str().unwrap(),
                    hit["matched_in"][0].as_str().unwrap(),
                )
            })
            .collect();
        assert!(matched.contains(&("run-1", "goal")));
        assert!(matched.contains(&("run-3", "summary")));

        // A term that only appears inside a JSON key is not a hit.
        let body = parse_body(&search_threads_response(&conn, &scope, "role", 10, 0).unwrap());
        assert_eq!(body["page"]["total"], 0);
    }

    #[test]
    fn thread_search_paginates_hits() {
        let conn = project_conn();
        for index in 0..3 {
            insert_meta(
                &conn,
                &format!("run-{index}"),
                "/proj",
                Some("thread-1"),
                &format!("flaky test number {index}"),
                100 + index,
                "done",
            );
        }
        let scope = scope("/proj", None, None);
        let body = parse_body(&search_threads_response(&conn, &scope, "flaky test", 2, 0).unwrap());
        assert_eq!(body["page"]["total"], 3);
        assert_eq!(body["page"]["returned"], 2);
        assert_eq!(body["page"]["next_offset"], 2);
        let body = parse_body(&search_threads_response(&conn, &scope, "flaky test", 2, 2).unwrap());
        assert_eq!(body["page"]["returned"], 1);
        assert_eq!(body["page"]["has_more"], false);
    }

    #[test]
    fn thread_search_rejects_blank_queries() {
        let conn = project_conn();
        let scope = scope("/proj", None, None);
        assert!(search_threads_response(&conn, &scope, "   ", 10, 0).is_err());
    }

    // -- run_inspect ----------------------------------------------------------

    #[test]
    fn run_inspect_pages_turns_with_tool_traces() {
        let conn = project_conn();
        insert_meta(
            &conn,
            "run-1",
            "/proj",
            Some("thread-1"),
            "the goal",
            100,
            "done",
        );
        insert_turn(&conn, "run-1", 1, "user", "fix the login bug", json!([]));
        insert_turn(
            &conn,
            "run-1",
            2,
            "assistant",
            "",
            json!([{ "name": "edit_file", "status": "ok", "arguments": "{ \"path\": \"src/a.rs\" }", "output": "File written successfully: src/a.rs" }]),
        );
        insert_turn(&conn, "run-1", 3, "assistant", "done, fixed it", json!([]));

        let scope = scope("/proj", Some("thread-1"), Some("run-1"));
        let body = parse_body(&inspect_run_response(&conn, &scope, "run-1", None, 2, 0).unwrap());
        assert_eq!(body["run"]["run_id"], "run-1");
        assert_eq!(body["total_items"], 3);
        assert_eq!(body["page"]["total"], 3);
        assert_eq!(body["page"]["returned"], 2);
        assert_eq!(body["page"]["next_offset"], 2);
        let items = body["items"].as_array().unwrap();
        assert_eq!(items[0]["role"], "user");
        assert_eq!(items[0]["content"], "fix the login bug");
        let tools = items[1]["tools"].as_array().unwrap();
        assert_eq!(tools[0]["name"], "edit_file");
        assert_eq!(tools[0]["status"], "ok");

        // role filter applies before pagination.
        let body = parse_body(
            &inspect_run_response(&conn, &scope, "run-1", Some("assistant"), 10, 0).unwrap(),
        );
        assert_eq!(body["page"]["total"], 2);
        assert_eq!(body["total_items"], 3);

        // Long content is truncated with a flag, never silently.
        insert_turn(
            &conn,
            "run-1",
            4,
            "user",
            &"x".repeat(MAX_TURN_CONTENT_CHARS + 50),
            json!([]),
        );
        let body =
            parse_body(&inspect_run_response(&conn, &scope, "run-1", Some("user"), 10, 1).unwrap());
        let items = body["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["seq"], 4);
        assert_eq!(items[0]["truncated"], true);
    }

    #[test]
    fn run_inspect_refuses_runs_outside_the_project() {
        let conn = project_conn();
        insert_meta(
            &conn,
            "run-1",
            "/other",
            Some("thread-1"),
            "other project's run",
            100,
            "done",
        );
        let scope = scope("/proj", None, None);
        let error = inspect_run_response(&conn, &scope, "run-1", None, 10, 0).unwrap_err();
        assert!(error.contains("was not found"), "{error}");
        // Same wording for a run that does not exist at all: no existence leak.
        let error = inspect_run_response(&conn, &scope, "run-404", None, 10, 0).unwrap_err();
        assert!(error.contains("was not found"), "{error}");
    }

    #[test]
    fn run_inspect_rejects_unknown_role_filters() {
        let conn = project_conn();
        let scope = scope("/proj", None, None);
        let error =
            inspect_run_response(&conn, &scope, "run-1", Some("system"), 10, 0).unwrap_err();
        assert!(error.contains("role"), "{error}");
    }

    // ── resolve_thread_id (legacy supervised parents) ────────────────────────

    #[test]
    fn resolve_thread_id_resolves_runs_threads_and_supervision_task_ids() {
        let project = project_conn();
        insert_meta(
            &project,
            "run-1",
            "/proj",
            Some("thread-9"),
            "goal",
            100,
            "done",
        );
        let supervision = supervision_conn();

        // A run id resolves to its thread.
        assert_eq!(
            resolve_thread_id(Some(&project), Some(&supervision), "run-1", 0),
            Some("thread-9".to_string())
        );
        // A thread id resolves to itself.
        assert_eq!(
            resolve_thread_id(Some(&project), Some(&supervision), "thread-9", 0),
            Some("thread-9".to_string())
        );
        // A supervision task id follows parent_run_id (preferred) to its
        // thread: legacy rows wrote the run id into parent_thread_id.
        insert_supervision_task(
            &supervision,
            "task-legacy",
            "/proj",
            Some("run-1"),
            None,
            "done",
        );
        assert_eq!(
            resolve_thread_id(Some(&project), Some(&supervision), "task-legacy", 0),
            Some("thread-9".to_string())
        );
        // The current schema prefers an explicit parent_thread_id.
        insert_supervision_task(
            &supervision,
            "task-modern",
            "/proj",
            Some("thread-2"),
            Some("run-1"),
            "done",
        );
        assert_eq!(
            resolve_thread_id(Some(&project), Some(&supervision), "task-modern", 0),
            Some("thread-2".to_string())
        );
        // An unknown id falls back to the harness convention (its own thread).
        assert_eq!(
            resolve_thread_id(Some(&project), Some(&supervision), "mystery", 0),
            Some("mystery".to_string())
        );
        // Cyclic lineage cannot spin.
        insert_supervision_task(
            &supervision,
            "task-a",
            "/proj",
            Some("task-b"),
            None,
            "done",
        );
        insert_supervision_task(
            &supervision,
            "task-b",
            "/proj",
            Some("task-a"),
            None,
            "done",
        );
        assert!(resolve_thread_id(Some(&project), Some(&supervision), "task-a", 0).is_some());
    }

    // ── worker_result: listing ───────────────────────────────────────────────

    #[test]
    fn worker_list_covers_modern_legacy_and_delegate_parents() {
        let project = project_conn();
        let supervision = supervision_conn();
        let scope = scope("/proj", Some("thread-1"), Some("run-1"));

        // Modern lineage: task keyed by thread + run.
        insert_supervision_task(
            &supervision,
            "task-a",
            "/proj",
            Some("thread-1"),
            Some("run-1"),
            "done",
        );
        insert_supervision_dispatch(
            &supervision,
            "dispatch-a",
            "task-a",
            "sub-agent-a",
            "completed",
            Some("did a"),
        );
        insert_sub_agent_task(
            &project,
            "sub-agent-a",
            "run-1",
            "Completed",
            Some("did a"),
            None,
            1_000,
        );

        // Legacy lineage: the delegating run id was written into
        // parent_thread_id (no parent_run_id), and the worker's durable row
        // kept that same id as parent_session_id.
        insert_supervision_task(&supervision, "task-b", "/proj", Some("run-1"), None, "done");
        insert_supervision_dispatch(
            &supervision,
            "dispatch-b",
            "task-b",
            "sub-agent-b",
            "completed",
            Some("did b"),
        );
        insert_sub_agent_task(
            &project,
            "sub-agent-b",
            "run-1",
            "Completed",
            Some("did b"),
            None,
            2_000,
        );

        // Legacy shape without any supervision dispatch: the sub-agent's
        // parent is the thread id.
        insert_sub_agent_task(
            &project,
            "sub-agent-c",
            "thread-1",
            "Completed",
            Some("did c"),
            None,
            3_000,
        );

        // A plain delegate keyed by the calling run.
        insert_sub_agent_task(
            &project,
            "sub-agent-d",
            "run-1",
            "Completed",
            Some("did d"),
            None,
            4_000,
        );

        // Out of scope: another project's supervision task and worker.
        insert_supervision_task(
            &supervision,
            "task-other",
            "/other",
            Some("thread-1"),
            Some("run-1"),
            "done",
        );
        insert_supervision_dispatch(
            &supervision,
            "dispatch-other",
            "task-other",
            "sub-agent-other",
            "completed",
            Some("elsewhere"),
        );
        // A worker for a different thread of this project.
        insert_supervision_task(
            &supervision,
            "task-thread2",
            "/proj",
            Some("thread-2"),
            None,
            "done",
        );
        insert_supervision_dispatch(
            &supervision,
            "dispatch-thread2",
            "task-thread2",
            "sub-agent-t2",
            "completed",
            Some("other thread"),
        );

        let workers = collect_scope_workers(&project, Some(&supervision), &scope);
        let ids: Vec<&str> = workers.iter().map(|w| w.sub_agent_id.as_str()).collect();
        assert!(ids.contains(&"sub-agent-a"), "{ids:?}");
        assert!(ids.contains(&"sub-agent-b"), "{ids:?}");
        assert!(ids.contains(&"sub-agent-c"), "{ids:?}");
        assert!(ids.contains(&"sub-agent-d"), "{ids:?}");
        assert!(!ids.contains(&"sub-agent-other"), "{ids:?}");
        assert!(!ids.contains(&"sub-agent-t2"), "{ids:?}");
        // Newest first.
        assert_eq!(ids.first().copied(), Some("sub-agent-d"));

        // The paginated response shape.
        let body =
            parse_body(&worker_list_response(&project, Some(&supervision), &scope, 2, 0).unwrap());
        assert_eq!(body["mode"], "list");
        assert_eq!(body["page"]["total"], 4);
        assert_eq!(body["page"]["returned"], 2);
        assert_eq!(body["page"]["next_offset"], 2);
        assert_eq!(body["workers"][0]["worker_id"], "sub-agent-d");
        assert_eq!(body["workers"][0]["task_id"], Value::Null);
        assert_eq!(body["workers"][1]["worker_id"], "sub-agent-c");
        assert_eq!(body["workers"][1]["dispatch_id"], Value::Null);
    }

    #[test]
    fn worker_list_handles_a_legacy_thread_parent_when_no_session_is_live() {
        let project = project_conn();
        let supervision = supervision_conn();
        // A supervised worker whose parent is only known as the thread, and
        // whose durable row kept the supervision task id as parent (the
        // no-parent fallback in dispatch).
        insert_supervision_task(
            &supervision,
            "task-x",
            "/proj",
            Some("thread-9"),
            None,
            "done",
        );
        insert_supervision_dispatch(
            &supervision,
            "dispatch-x",
            "task-x",
            "sub-agent-x",
            "completed",
            Some("did x"),
        );
        insert_sub_agent_task(
            &project,
            "sub-agent-x",
            "task-x",
            "Completed",
            Some("did x"),
            None,
            1_000,
        );

        let scope = scope("/proj", Some("thread-9"), None);
        let workers = collect_scope_workers(&project, Some(&supervision), &scope);
        let ids: Vec<&str> = workers.iter().map(|w| w.sub_agent_id.as_str()).collect();
        assert_eq!(ids, vec!["sub-agent-x"]);
        assert!(
            workers[0].sub_task.is_some(),
            "dispatch resolution must attach the durable result row"
        );
    }

    // ── worker_result: retrieval ─────────────────────────────────────────────

    fn sample_result(output: &str) -> Value {
        json!({
            "success": true,
            "output": output,
            "summary": "worker summary",
            "findings": [
                { "finding_type": "finding", "description": "found the entry point", "file": "src/main.rs", "details": null }
            ],
            "modified_files": ["src/main.rs"],
            "turns_used": 3,
            "time_ms": 1_234,
            "tokens_used": 456,
            "error": null,
        })
    }

    fn completed_worker(
        project: &Connection,
        supervision: &Connection,
        output: &str,
    ) -> (String, String, String) {
        insert_supervision_task(
            supervision,
            "task-w",
            "/proj",
            Some("thread-1"),
            Some("run-1"),
            "done",
        );
        insert_supervision_dispatch(
            supervision,
            "dispatch-w",
            "task-w",
            "sub-agent-w",
            "completed",
            Some("worker summary"),
        );
        insert_sub_agent_task(
            project,
            "sub-agent-w",
            "run-1",
            "Completed",
            Some("worker summary"),
            Some(sample_result(output)),
            1_000,
        );
        insert_supervision_message(
            supervision,
            "task-w",
            "dispatch-w",
            "worker_done",
            "worker_done task=task-w dispatch=dispatch-w\nworker summary",
        );
        (
            "sub-agent-w".to_string(),
            "task-w".to_string(),
            "dispatch-w".to_string(),
        )
    }

    #[test]
    fn worker_result_resolves_by_worker_task_and_dispatch_ids() {
        let project = project_conn();
        let supervision = supervision_conn();
        let scope = scope("/proj", Some("thread-1"), Some("run-1"));
        let output = "line one\nline two\nline three";
        let (worker_id, task_id, dispatch_id) = completed_worker(&project, &supervision, output);

        for (worker_arg, task_arg, dispatch_arg) in [
            (Some(worker_id.as_str()), None, None),
            (None, Some(task_id.as_str()), None),
            (None, None, Some(dispatch_id.as_str())),
        ] {
            let worker = resolve_worker(
                &project,
                Some(&supervision),
                &scope,
                worker_arg,
                task_arg,
                dispatch_arg,
            )
            .unwrap_or_else(|error| panic!("{error}"));
            assert_eq!(worker.sub_agent_id, "sub-agent-w");
            assert_eq!(worker.status(), "completed");
            assert!(worker.result().is_some());
        }

        // id-kind confusion: a task id passed as worker_id still resolves.
        let worker = resolve_worker(
            &project,
            Some(&supervision),
            &scope,
            Some("task-w"),
            None,
            None,
        )
        .unwrap();
        assert_eq!(worker.sub_agent_id, "sub-agent-w");
    }

    #[test]
    fn worker_result_pages_output_by_characters() {
        let project = project_conn();
        let supervision = supervision_conn();
        let scope = scope("/proj", Some("thread-1"), Some("run-1"));
        let output = "αβγδεζηθικ".to_string(); // 10 chars, 20 bytes
        let (worker_id, _, _) = completed_worker(&project, &supervision, &output);
        let worker = resolve_worker(
            &project,
            Some(&supervision),
            &scope,
            Some(worker_id.as_str()),
            None,
            None,
        )
        .unwrap();

        let body =
            parse_body(&worker_result_response(Some(&supervision), &scope, &worker, 4, 0).unwrap());
        let out = &body["output"];
        assert_eq!(out["text"], "αβγδ");
        assert_eq!(out["total_chars"], 10);
        assert_eq!(out["returned_chars"], 4);
        assert_eq!(out["has_more"], true);
        assert_eq!(out["next_offset"], 4);

        let body =
            parse_body(&worker_result_response(Some(&supervision), &scope, &worker, 4, 8).unwrap());
        let out = &body["output"];
        assert_eq!(out["text"], "ικ");
        assert_eq!(out["has_more"], false);
        assert_eq!(out["next_offset"], Value::Null);
        assert_eq!(body["note"], "End of the worker's output.");

        // The detail card carries lineage, findings and the completion notice.
        assert_eq!(body["worker"]["parent_thread_id"], "thread-1");
        assert_eq!(body["worker"]["parent_run_id"], "run-1");
        assert_eq!(
            body["worker"]["findings"][0]["description"],
            "found the entry point"
        );
        // The supervised dispatch takes precedence over self-reported modified_files.
        assert_eq!(body["worker"]["changed_files"], json!(["src/a.rs"]));
        assert_eq!(body["messages"][0]["kind"], "worker_done");
        assert!(body["messages"][0]["body"]
            .as_str()
            .unwrap()
            .contains("worker summary"));
    }

    #[test]
    fn worker_result_reads_delegate_workers_without_supervision() {
        let project = project_conn();
        let scope = scope("/proj", Some("thread-1"), Some("run-1"));
        insert_sub_agent_task(
            &project,
            "sub-agent-plain",
            "run-1",
            "Completed",
            Some("plain summary"),
            Some(sample_result("delegate output")),
            1_000,
        );
        let worker =
            resolve_worker(&project, None, &scope, Some("sub-agent-plain"), None, None).unwrap();
        assert_eq!(worker.status(), "completed");
        assert_eq!(
            worker.result().map(|result| result.summary.as_str()),
            Some("worker summary")
        );
        let body = parse_body(&worker_result_response(None, &scope, &worker, 4_000, 0).unwrap());
        assert_eq!(body["output"]["text"], "delegate output");
        // A delegate worker reports its raw parent link.
        assert_eq!(body["worker"]["parent_session_id"], "run-1");
        assert_eq!(body["worker"]["task_id"], Value::Null);
    }

    #[test]
    fn worker_result_reports_unfinished_workers_honestly() {
        let project = project_conn();
        let supervision = supervision_conn();
        let scope = scope("/proj", Some("thread-1"), Some("run-1"));
        insert_supervision_task(
            &supervision,
            "task-live",
            "/proj",
            Some("thread-1"),
            Some("run-1"),
            "running",
        );
        insert_supervision_dispatch(
            &supervision,
            "dispatch-live",
            "task-live",
            "sub-agent-live",
            "running",
            None,
        );
        insert_sub_agent_task(
            &project,
            "sub-agent-live",
            "run-1",
            "Running",
            None,
            None,
            1_000,
        );

        let worker = resolve_worker(
            &project,
            Some(&supervision),
            &scope,
            None,
            Some("task-live"),
            None,
        )
        .unwrap();
        assert_eq!(worker.status(), "running");
        let body = parse_body(
            &worker_result_response(Some(&supervision), &scope, &worker, 4_000, 0).unwrap(),
        );
        assert_eq!(body["worker"]["has_result"], false);
        assert_eq!(body["output"]["text"], "");
        assert!(body["note"].as_str().unwrap().contains("still running"));
    }

    #[test]
    fn worker_result_refuses_workers_from_other_projects() {
        let project = project_conn();
        let supervision = supervision_conn();
        let scope = scope("/proj", Some("thread-1"), Some("run-1"));
        insert_supervision_task(
            &supervision,
            "task-foreign",
            "/other",
            Some("thread-1"),
            Some("run-1"),
            "done",
        );
        insert_supervision_dispatch(
            &supervision,
            "dispatch-foreign",
            "task-foreign",
            "sub-agent-foreign",
            "completed",
            Some("elsewhere"),
        );

        for (worker_arg, task_arg, dispatch_arg) in [
            (Some("sub-agent-foreign"), None, None),
            (None, Some("task-foreign"), None),
            (None, None, Some("dispatch-foreign")),
        ] {
            let error = resolve_worker(
                &project,
                Some(&supervision),
                &scope,
                worker_arg,
                task_arg,
                dispatch_arg,
            )
            .unwrap_err();
            assert!(error.contains("No worker matching that id"), "{error}");
        }
        // And an id that exists nowhere is the same honest wording.
        let error = resolve_worker(
            &project,
            Some(&supervision),
            &scope,
            Some("sub-agent-404"),
            None,
            None,
        )
        .unwrap_err();
        assert!(error.contains("No worker matching that id"), "{error}");
    }

    #[test]
    fn worker_result_resolves_a_queued_task_with_no_dispatch() {
        let project = project_conn();
        let supervision = supervision_conn();
        let scope = scope("/proj", Some("thread-1"), Some("run-1"));
        insert_supervision_task(
            &supervision,
            "task-queued",
            "/proj",
            Some("thread-1"),
            None,
            "queued",
        );
        let worker = resolve_worker(
            &project,
            Some(&supervision),
            &scope,
            None,
            Some("task-queued"),
            None,
        )
        .unwrap();
        assert_eq!(worker.status(), "queued");
        assert_eq!(worker.sub_agent_id, "");
        let body = parse_body(
            &worker_result_response(Some(&supervision), &scope, &worker, 4_000, 0).unwrap(),
        );
        assert_eq!(body["worker"]["status"], "queued");
        assert_eq!(body["worker"]["task_id"], "task-queued");
    }
}
