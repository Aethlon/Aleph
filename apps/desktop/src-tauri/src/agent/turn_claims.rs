//! Durable write-ahead claims for harness turns.
//!
//! A harness run is a multi-minute process that edits the workspace. If the
//! app dies mid-run, the project DB knows the session existed (`session.meta`,
//! `harness_runs`) but nothing knows *where* the run was: had it called tools
//! yet, and what history would a safe continuation need? This module owns one
//! row per active turn, written before the provider call and updated at each
//! stage, so a restart can answer that question.
//!
//! Semantics:
//!   * `running` — the run is active; its owner process is the authority.
//!   * `recovering` — a recovery start is reserved by an owner, either for an
//!     orphaned `running` claim or a user-confirmed `interrupted` one.
//!   * `provider` stage — no tool has executed. Safe to resume with the stored
//!     history once the previous owner is provably gone.
//!   * `tools` stage — at least one tool may have mutated the workspace. The
//!     claim is settled as `review` and surfaced for explicit review; it is
//!     never auto-resumed.
//!   * `review` — proven resumable by the current recovery/error path;
//!     surfaced on every launch until resumed or pruned.
//!   * `interrupted` — legacy value from releases that could not distinguish an
//!     explicit Stop from a resumable error. Kept for viewing and pruned on the
//!     normal schedule, but never offered for auto or manual resume.
//!   * `stopped` — the user cancelled explicitly. Never auto-resumed and not
//!     offered as a resumable interruption.
//!
//! Beyond the per-turn row this module owns the two durable records that make
//! suspension and side effects safe:
//!
//!   * `harness_thread_ownership` - a hibernated run's logical ownership of a
//!     thread. The worker is gone, but the thread still belongs to the
//!     continuation: a follow-up is admitted to its mailbox instead of starting
//!     a second primary run, and exactly one resume can restore it.
//!   * `harness_operations` - the operation journal. An intent is persisted
//!     before a state-changing side effect (file write, shell command, patch,
//!     remote op), carries the turn claim's fencing token, and is reconciled
//!     after a restart by inspecting the workspace/result. An uncertain
//!     operation is never replayed blindly: it is reconciled, retried within a
//!     bound, then suspended for review.
//!
//! Everything here takes a plain `&rusqlite::Connection`, so the unit tests run
//! against an in-memory database instead of a live app handle.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::OnceLock;

/// A claim's stored history is a full transcript. Four MiB is generous for a
/// long agent run and still small enough that a synchronous best-effort write
/// cannot stall a turn. Larger histories simply skip the claim.
pub const MAX_HISTORY_BYTES: usize = 4 * 1024 * 1024;

/// A claim with no trustworthy owner (a legacy row, or one written by this very
/// process before it registered its `SESSIONS` entry) is only recovered after
/// this long without an update. It keeps recovery from stealing a session that
/// is still starting up (the row is written just before the session registers
/// itself in `SESSIONS`).
///
/// A claim with a recorded owner does not use this grace: the owner's process
/// identity is checked directly, so a quick restart recovers immediately while
/// a second live instance is never treated as stale.
pub const STALE_CLAIM_MS: i64 = 10_000;

pub const STAGE_PROVIDER: &str = "provider";
pub const STAGE_TOOLS: &str = "tools";

pub const STATUS_RUNNING: &str = "running";
/// A recovery start has been reserved by a process. It behaves like `running`
/// for ownership/liveness, but is kept distinct so a failed start can be
/// restored to `review` without racing the run's own claim write.
pub const STATUS_RECOVERING: &str = "recovering";
pub const STATUS_SETTLED: &str = "settled";
/// Explicitly proven resumable: written only by the current recovery/error
/// paths. This — not `interrupted` — is what recovery offers for review.
pub const STATUS_REVIEW: &str = "review";
/// Legacy ambiguous value written by earlier releases where an explicit Stop
/// and a resumable interruption looked identical. Retained and viewable, but
/// never auto-offered or manually resumed.
pub const STATUS_INTERRUPTED: &str = "interrupted";
/// The user explicitly stopped this run. Terminal for recovery: it is never
/// auto-resumed and a manual resume refuses it.
pub const STATUS_STOPPED: &str = "stopped";
/// The run released its worker but still owns the thread through a durable
/// continuation (`harness_thread_ownership`). Not an active claim: recovery
/// and queue promotion must not start a second primary run for it; only the
/// hibernation resume path may revive it. Never pruned by `prune_settled`.
pub const STATUS_HIBERNATED: &str = "hibernated";

/// Statuses that mean a process is (or is about to be) working the claim.
pub fn is_active_status(status: &str) -> bool {
    status == STATUS_RUNNING || status == STATUS_RECOVERING
}

/// Whether the claim is parked in a hibernation continuation.
pub fn is_hibernated_status(status: &str) -> bool {
    status == STATUS_HIBERNATED
}

/// Prompt used when a provider-stage claim is resumed after a restart. It is
/// deliberately explicit that the workspace may be half-changed: the model
/// must verify state before writing, because no tool ran only according to the
/// claim — a process that died between recording a tool and running it is
/// indistinguishable at this level.
pub const RECOVERY_PROMPT: &str = "The previous run was interrupted by a process restart. Verify the workspace state before changing anything, then continue the original task.";

/// Canonical DDL. `db::schema::initialize_all_tables` calls `ensure_schema`,
/// and the tests use the same SQL, so the table under test is the table the
/// app creates.
pub const CREATE_SCHEMA_SQL: &str = "\
CREATE TABLE IF NOT EXISTS harness_turn_claims (\n\
    session_id     TEXT PRIMARY KEY,\n\
    thread_id      TEXT,\n\
    dir            TEXT NOT NULL,\n\
    prompt         TEXT NOT NULL,\n\
    history_json   TEXT NOT NULL,\n\
    provider       TEXT,\n\
    model          TEXT,\n\
    mode           TEXT,\n\
    worktree       TEXT,\n\
    remote_server_id TEXT,\n\
    owner_pid      INTEGER,\n\
    owner_started_s INTEGER NOT NULL DEFAULT 0,\n\
    turns_used     INTEGER NOT NULL DEFAULT 0,\n\
    total_tokens   INTEGER NOT NULL DEFAULT 0,\n\
    stage          TEXT NOT NULL,\n\
    status         TEXT NOT NULL,\n\
    fencing_token  INTEGER NOT NULL DEFAULT 0,\n\
    hibernated_at_ms INTEGER,\n\
    hibernation_json TEXT,\n\
    started_at_ms  INTEGER NOT NULL,\n\
    updated_at_ms  INTEGER NOT NULL\n\
);\n\
CREATE INDEX IF NOT EXISTS idx_harness_turn_claims_status\n\
    ON harness_turn_claims(status, updated_at_ms);\n";

/// Durable execution records beside the per-turn claim: hibernated thread
/// ownership and the operation journal. Executed by the same `ensure_schema`,
/// so the unit tests create exactly the tables the app creates.
pub const CREATE_DURABLE_EXECUTION_SQL: &str = "\
CREATE TABLE IF NOT EXISTS harness_thread_ownership (\n\
    project_dir        TEXT NOT NULL,\n\
    thread_id          TEXT NOT NULL,\n\
    session_id         TEXT NOT NULL,\n\
    state              TEXT NOT NULL,\n\
    reason             TEXT,\n\
    continuation_json  TEXT NOT NULL DEFAULT '{}',\n\
    fencing_token      INTEGER NOT NULL DEFAULT 0,\n\
    owner_pid          INTEGER,\n\
    owner_started_s    INTEGER NOT NULL DEFAULT 0,\n\
    checkpoint_id      TEXT,\n\
    hibernated_at_ms   INTEGER,\n\
    updated_at_ms      INTEGER NOT NULL,\n\
    PRIMARY KEY (project_dir, thread_id)\n\
);\n\
CREATE INDEX IF NOT EXISTS idx_harness_thread_ownership_state\n\
    ON harness_thread_ownership(state, updated_at_ms);\n\
CREATE TABLE IF NOT EXISTS harness_operations (\n\
    operation_id        TEXT PRIMARY KEY,\n\
    project_dir         TEXT NOT NULL,\n\
    session_id          TEXT NOT NULL,\n\
    thread_id           TEXT,\n\
    kind                TEXT NOT NULL,\n\
    target              TEXT,\n\
    intent_json         TEXT NOT NULL DEFAULT '{}',\n\
    preconditions_json  TEXT NOT NULL DEFAULT '{}',\n\
    status              TEXT NOT NULL,\n\
    fencing_token       INTEGER NOT NULL DEFAULT 0,\n\
    owner_pid           INTEGER,\n\
    owner_started_s     INTEGER NOT NULL DEFAULT 0,\n\
    attempts            INTEGER NOT NULL DEFAULT 0,\n\
    max_attempts        INTEGER NOT NULL DEFAULT 5,\n\
    reconcile_attempts  INTEGER NOT NULL DEFAULT 0,\n\
    checkpoint_id       TEXT,\n\
    reconciliation_json TEXT,\n\
    result_json         TEXT,\n\
    last_error          TEXT,\n\
    created_at_ms       INTEGER NOT NULL,\n\
    updated_at_ms       INTEGER NOT NULL,\n\
    settled_at_ms       INTEGER\n\
);\n\
CREATE INDEX IF NOT EXISTS idx_harness_operations_session\n\
    ON harness_operations(session_id, status);\n\
CREATE INDEX IF NOT EXISTS idx_harness_operations_status\n\
    ON harness_operations(project_dir, status, updated_at_ms);\n\
CREATE INDEX IF NOT EXISTS idx_harness_operations_checkpoint\n\
    ON harness_operations(checkpoint_id);\n";

/// One write-ahead row. `history_json` is the transcript the run would send,
/// including its opening user message (see `serialize_history`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnClaim {
    pub session_id: String,
    pub thread_id: Option<String>,
    pub dir: String,
    pub prompt: String,
    pub history_json: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub worktree: Option<String>,
    /// Explicit saved SSH server id this turn ran against. `Some("")` means
    /// the run was local, `Some(id)` is a saved profile, and `None` is a legacy
    /// row that recovery must resolve from `session.meta`. Recovery must keep
    /// an explicit id: a removed/missing profile fails the resume instead of
    /// silently becoming a local run.
    pub remote_server_id: Option<String>,
    /// Process that wrote this claim, so recovery can tell a dead process from
    /// a second live instance without relying on a wall-clock grace window.
    /// `None` for rows written before ownership was recorded.
    pub owner_pid: Option<u32>,
    /// That process's OS start time in seconds since the epoch. Combined with
    /// `owner_pid` it survives quick restarts where the OS reuses a PID.
    pub owner_started_s: u64,
    pub turns_used: u32,
    pub total_tokens: u64,
    pub stage: String,
    pub status: String,
    /// Monotonic owner generation for this session row. A recovery/resume
    /// increments it, so a worker holding an older value can never commit a
    /// side effect (operation journal) against the new owner.
    pub fencing_token: u64,
    /// When the run was parked in a hibernation continuation, if it is.
    pub hibernated_at_ms: Option<i64>,
    /// Serialized continuation summary kept on the claim for audit/UI. The
    /// authoritative continuation is `harness_thread_ownership`.
    pub hibernation_json: Option<String>,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
}

/// What recovery should do with one claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecoveryAction {
    Resume,
    Interrupt,
    /// The claim belongs to a process that is still alive (or one that may
    /// still be starting). Leave it alone and let the caller retry later.
    Defer,
}

/// Relation between a claim's recorded owner and the process doing recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerState {
    /// Written by this process; `SESSIONS` may not have registered it yet.
    SelfProcess,
    /// Another process with that pid and start time is still running.
    OtherAlive,
    /// The recorded owner is gone (a crash or a completed restart).
    Dead,
    /// A legacy row with no owner recorded.
    Unknown,
}

/// One recovery decision, with the reason shown to the user/UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveryDecision {
    pub claim: TurnClaim,
    pub action: RecoveryAction,
    pub reason: String,
}

const COLUMNS: &str = "session_id, thread_id, dir, prompt, history_json, provider, model, \
                       mode, worktree, remote_server_id, owner_pid, owner_started_s, turns_used, \
                       total_tokens, stage, status, fencing_token, hibernated_at_ms, \
                       hibernation_json, started_at_ms, updated_at_ms";

fn row_to_claim(row: &rusqlite::Row<'_>) -> rusqlite::Result<TurnClaim> {
    Ok(TurnClaim {
        session_id: row.get(0)?,
        thread_id: row.get(1)?,
        dir: row.get(2)?,
        prompt: row.get(3)?,
        history_json: row.get(4)?,
        provider: row.get(5)?,
        model: row.get(6)?,
        mode: row.get(7)?,
        worktree: row.get(8)?,
        remote_server_id: row.get(9)?,
        owner_pid: row.get::<_, Option<i64>>(10)?.map(|pid| pid as u32),
        owner_started_s: row.get::<_, i64>(11)? as u64,
        turns_used: row.get::<_, i64>(12)? as u32,
        total_tokens: row.get::<_, i64>(13)? as u64,
        stage: row.get(14)?,
        status: row.get(15)?,
        fencing_token: row.get::<_, i64>(16)? as u64,
        hibernated_at_ms: row.get(17)?,
        hibernation_json: row.get(18)?,
        started_at_ms: row.get(19)?,
        updated_at_ms: row.get(20)?,
    })
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// This process's `(pid, start time in epoch seconds)`, resolved once. The
/// start time disambiguates a reused PID after a fast restart.
pub fn current_owner() -> (u32, u64) {
    static OWNER: OnceLock<(u32, u64)> = OnceLock::new();
    *OWNER.get_or_init(|| {
        let pid = std::process::id();
        let started_s = sysinfo::System::new_all()
            .process(sysinfo::Pid::from(pid as usize))
            .map(|process| process.start_time())
            .unwrap_or(0);
        (pid, started_s)
    })
}

/// Whether `pid` is alive *and* is the same generation as `started_s`.
///
/// A `started_s` of 0 means the writer could not read its own start time; in
/// that case a live pid is trusted, which errs toward leaving a claim alone.
pub fn process_is_alive(pid: u32, started_s: u64) -> bool {
    process_is_alive_in(&sysinfo::System::new_all(), pid, started_s)
}

/// Same check against an existing process snapshot. Recovery scans several
/// claims, and building one `System` per claim is needlessly expensive on
/// Windows.
pub fn process_is_alive_in(system: &sysinfo::System, pid: u32, started_s: u64) -> bool {
    system
        .process(sysinfo::Pid::from(pid as usize))
        .map(|process| started_s == 0 || process.start_time() == started_s)
        .unwrap_or(false)
}

/// Classify who owns a claim relative to the process doing recovery.
pub fn owner_state(
    claim: &TurnClaim,
    current_pid: u32,
    current_started_s: u64,
    is_alive: impl Fn(u32, u64) -> bool,
) -> OwnerState {
    let Some(owner_pid) = claim.owner_pid else {
        return OwnerState::Unknown;
    };
    if owner_pid == current_pid
        && (current_started_s == 0 || claim.owner_started_s == current_started_s)
    {
        return OwnerState::SelfProcess;
    }
    if is_alive(owner_pid, claim.owner_started_s) {
        OwnerState::OtherAlive
    } else {
        OwnerState::Dead
    }
}

/// Create the table/index and apply additive column migrations for databases
/// created by an earlier build. Safe on every connection checkout: the CREATE
/// is IF NOT EXISTS and the ALTERs are guarded by `PRAGMA table_info`.
pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(CREATE_SCHEMA_SQL)
        .map_err(|e| format!("create harness_turn_claims: {e}"))?;

    // Columns that were added after the first version of the table. Missing
    // ones get a constant default so existing rows stay readable.
    const EXPECTED: &[(&str, &str)] = &[
        ("thread_id", "TEXT"),
        ("dir", "TEXT NOT NULL DEFAULT ''"),
        ("prompt", "TEXT NOT NULL DEFAULT ''"),
        ("history_json", "TEXT NOT NULL DEFAULT '[]'"),
        ("provider", "TEXT"),
        ("model", "TEXT"),
        ("mode", "TEXT"),
        ("worktree", "TEXT"),
        ("remote_server_id", "TEXT"),
        ("owner_pid", "INTEGER"),
        ("owner_started_s", "INTEGER NOT NULL DEFAULT 0"),
        ("turns_used", "INTEGER NOT NULL DEFAULT 0"),
        ("total_tokens", "INTEGER NOT NULL DEFAULT 0"),
        ("stage", "TEXT NOT NULL DEFAULT 'provider'"),
        ("status", "TEXT NOT NULL DEFAULT 'running'"),
        ("fencing_token", "INTEGER NOT NULL DEFAULT 0"),
        ("hibernated_at_ms", "INTEGER"),
        ("hibernation_json", "TEXT"),
        ("started_at_ms", "INTEGER NOT NULL DEFAULT 0"),
        ("updated_at_ms", "INTEGER NOT NULL DEFAULT 0"),
    ];
    let mut present: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn
            .prepare("PRAGMA table_info(harness_turn_claims)")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            present.insert(row.get::<_, String>(1).map_err(|e| e.to_string())?);
        }
    }
    for (name, decl) in EXPECTED {
        if !present.contains(*name) {
            // `ALTER TABLE ... ADD COLUMN` cannot add a non-constant default,
            // and every default above is constant, so this is always legal.
            let _ = conn.execute(
                &format!("ALTER TABLE harness_turn_claims ADD COLUMN {name} {decl}"),
                [],
            );
        }
    }
    conn.execute_batch(CREATE_DURABLE_EXECUTION_SQL)
        .map_err(|e| format!("create durable execution tables: {e}"))?;
    Ok(())
}

/// Reject a history payload over `MAX_HISTORY_BYTES` with a message that names
/// the limit. Callers treat this as "run without a claim", not as a failure.
pub fn check_history_size(history_json: &str) -> Result<(), String> {
    if history_json.len() > MAX_HISTORY_BYTES {
        return Err(format!(
            "turn claim history is {} bytes, over the {} byte (4 MiB) limit; skipping the claim",
            history_json.len(),
            MAX_HISTORY_BYTES
        ));
    }
    Ok(())
}

/// Serialize the history a run would send, appending the opening user prompt
/// only when the transcript does not already contain it. Storing the prompt
/// inside the history (rather than beside it) is what lets recovery resume with
/// `HarnessOptions.history` alone and still continue the original task.
///
/// The check is "any user message with this content", not just the last one: a
/// later stage write sees a history that ends with tool output, and appending
/// the original prompt again there would corrupt the resumed transcript.
pub fn serialize_history(history: &[serde_json::Value], prompt: &str) -> Result<String, String> {
    // An empty prompt is not a message. Appending `{role:user, content:""}` to
    // every claim made the resumed transcript start with a blank user turn and
    // wasted bytes on each write. Recovery has the stored prompt separately.
    let append_prompt = !prompt.trim().is_empty()
        && !history.iter().any(|m| {
            m.get("role").and_then(|v| v.as_str()) == Some("user")
                && m.get("content").and_then(|v| v.as_str()) == Some(prompt)
        });
    let mut messages = history.to_vec();
    if append_prompt {
        messages.push(serde_json::json!({ "role": "user", "content": prompt }));
    }
    let json = serde_json::to_string(&messages)
        .map_err(|e| format!("serialize turn claim history: {e}"))?;
    check_history_size(&json)?;
    Ok(json)
}

/// Write-ahead insert. Always records `stage = "provider"` / `running`: this is
/// called *before* the first provider call, so no tool has run yet. An existing
/// row for the same session is replaced (a fresh run of the same id).
pub fn begin_claim(conn: &Connection, claim: &TurnClaim) -> Result<(), String> {
    let mut fresh = claim.clone();
    fresh.stage = STAGE_PROVIDER.to_string();
    fresh.status = STATUS_RUNNING.to_string();
    write_claim(conn, &fresh)
}

/// Insert or replace an existing claim while preserving the caller's stage.
/// Used for progress writes where the run is already past the opening
/// provider call (the harness `record_turn_claim` wrapper).
pub fn upsert_claim(conn: &Connection, claim: &TurnClaim) -> Result<(), String> {
    let mut next = claim.clone();
    next.status = STATUS_RUNNING.to_string();
    if next.stage.trim().is_empty() {
        next.stage = STAGE_PROVIDER.to_string();
    }
    write_claim(conn, &next)
}

/// Refresh a running claim's metadata without touching its stored history.
///
/// A turn calls the write-ahead helper before every provider call. Rewriting
/// the whole (multi-megabyte) transcript each turn is pure write amplification:
/// the resume point is the history captured when the claim began, and once a
/// tool has run the stage is `tools` and the claim is never auto-resumed. This
/// keeps the first snapshot and updates the mutable fields.
///
/// The stage never regresses (`tools` stays `tools`). Returns whether a running
/// row was refreshed; `false` means the caller must write a full claim.
pub fn refresh_claim(conn: &Connection, claim: &TurnClaim) -> Result<bool, String> {
    let (owner_pid, owner_started_s) = current_owner();
    let stage = if claim.stage == STAGE_PROVIDER {
        format!("CASE WHEN stage = '{STAGE_TOOLS}' THEN '{STAGE_TOOLS}' ELSE ?11 END")
    } else {
        "?11".to_string()
    };
    let sql = format!(
        "UPDATE harness_turn_claims
            SET thread_id = ?2, dir = ?3, provider = ?4, model = ?5, mode = ?6,
                worktree = ?7, remote_server_id = ?8, turns_used = ?9,
                total_tokens = ?10, stage = {stage}, updated_at_ms = ?12,
                owner_pid = ?13, owner_started_s = ?14
          WHERE session_id = ?1 AND status = ?15 AND fencing_token = ?16
            AND (owner_pid IS NULL OR (owner_pid = ?13 AND owner_started_s = ?14))"
    );
    let changed = conn
        .execute(
            &sql,
            params![
                claim.session_id,
                claim.thread_id,
                claim.dir,
                claim.provider,
                claim.model,
                claim.mode,
                claim.worktree,
                claim.remote_server_id,
                claim.turns_used as i64,
                claim.total_tokens as i64,
                claim.stage,
                claim.updated_at_ms,
                owner_pid as i64,
                owner_started_s as i64,
                STATUS_RUNNING,
                claim.fencing_token as i64,
            ],
        )
        .map_err(|e| format!("refresh turn claim {}: {e}", claim.session_id))?;
    Ok(changed > 0)
}

/// Rewrite a running claim's stored history at a safe provider-stage boundary
/// (no tool in flight, nothing streamed yet), without touching its stage or
/// fence generation.
///
/// The compare-and-set is on the fence the caller read plus the writing
/// process, so a recovery that reserved or resumed the turn can never have its
/// row overwritten by the previous worker. The existing 4 MiB
/// [`MAX_HISTORY_BYTES`] check applies: an oversized snapshot is refused, and
/// callers fail closed instead of leaving the old resume point in place.
/// Returns whether the row changed.
pub fn update_claim_history(
    conn: &Connection,
    session_id: &str,
    fencing_token: u64,
    history_json: &str,
    now_ms: i64,
) -> Result<bool, String> {
    check_history_size(history_json)?;
    let (owner_pid, owner_started_s) = current_owner();
    conn.execute(
        "UPDATE harness_turn_claims
            SET history_json = ?2, updated_at_ms = ?3
          WHERE session_id = ?1 AND status = ?4 AND fencing_token = ?5
            AND (owner_pid IS NULL OR (owner_pid = ?6 AND owner_started_s = ?7))",
        params![
            session_id,
            history_json,
            now_ms,
            STATUS_RUNNING,
            fencing_token as i64,
            owner_pid as i64,
            owner_started_s as i64,
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("update turn claim {session_id} history: {e}"))
}

/// Update a running claim's history and acknowledge the steers it contains in
/// one transaction.
///
/// `steer_ids` are the exact ids found in `metadata.steer_id` entries of the
/// snapshot. They are settled only when the history compare-and-set wins, so a
/// stale worker can never acknowledge steers against a newer owner. Returns
/// whether the history row changed.
pub fn update_claim_history_and_deliver_steers(
    conn: &mut Connection,
    project_dir: &str,
    session_id: &str,
    fencing_token: u64,
    history_json: &str,
    steer_ids: &[&str],
    now_ms: i64,
) -> Result<bool, String> {
    check_history_size(history_json)?;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("begin turn claim history update: {e}"))?;
    let changed = update_claim_history(&tx, session_id, fencing_token, history_json, now_ms)?;
    if changed && !steer_ids.is_empty() {
        super::mailbox::steer::mark_delivered(&tx, project_dir, session_id, steer_ids, now_ms)?;
    }
    tx.commit()
        .map_err(|e| format!("commit turn claim history update: {e}"))?;
    Ok(changed)
}

/// Full claim write plus steer acknowledgement in one transaction.
///
/// Used when the write-ahead snapshot replaces the claim row (the first write
/// of a run, or a recovery reservation): the steers the snapshot contains are
/// settled exactly when the row is stored, so a crash cannot leave a delivered
/// steer pending.
pub fn upsert_claim_and_deliver_steers(
    conn: &mut Connection,
    claim: &TurnClaim,
    project_dir: &str,
    steer_ids: &[&str],
    now_ms: i64,
) -> Result<(), String> {
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("begin turn claim write: {e}"))?;
    upsert_claim(&tx, claim)?;
    if !steer_ids.is_empty() {
        super::mailbox::steer::mark_delivered(
            &tx,
            project_dir,
            &claim.session_id,
            steer_ids,
            now_ms,
        )?;
    }
    tx.commit()
        .map_err(|e| format!("commit turn claim write: {e}"))
}

/// Latch a running claim as non-resumable when its write-ahead history could
/// not be refreshed (an oversized or unserializable snapshot).
///
/// `stage` moves to `tools`, the existing "never auto-resume, surface for
/// review" marker: recovery will report the turn instead of resuming it with a
/// transcript older than what the run would have sent. The stage never
/// regresses afterwards. Owner-scoped like every other claim write; returns
/// whether the row changed.
pub fn latch_non_resumable(
    conn: &Connection,
    session_id: &str,
    now_ms: i64,
) -> Result<bool, String> {
    let (owner_pid, owner_started_s) = current_owner();
    conn.execute(
        "UPDATE harness_turn_claims
            SET stage = ?2, updated_at_ms = ?3
          WHERE session_id = ?1 AND status = ?4
            AND (owner_pid IS NULL OR (owner_pid = ?5 AND owner_started_s = ?6))",
        params![
            session_id,
            STAGE_TOOLS,
            now_ms,
            STATUS_RUNNING,
            owner_pid as i64,
            owner_started_s as i64,
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("latch turn claim {session_id} non-resumable: {e}"))
}

fn write_claim(conn: &Connection, claim: &TurnClaim) -> Result<(), String> {
    if claim.session_id.trim().is_empty() {
        return Err("turn claim is missing its session id".to_string());
    }
    check_history_size(&claim.history_json)?;
    // The writer always owns the row: a stage update reconstructs a claim from
    // values it read, not from an owner it may have inherited.
    let (owner_pid, owner_started_s) = current_owner();
    // A full write starts a new owner generation. Never overwrite a row that a
    // different process generation still owns, and never take over a
    // hibernated row: that continuation is resumed through
    // `harness_thread_ownership` so a follow-up cannot become a second
    // primary run.
    let existing: Option<(Option<i64>, i64, String, i64)> = conn
        .query_row(
            "SELECT owner_pid, owner_started_s, status, fencing_token
               FROM harness_turn_claims WHERE session_id = ?1",
            [&claim.session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|e| format!("read turn claim {}: {e}", claim.session_id))?;
    if let Some((Some(existing_pid), existing_started_s, status, _)) = existing.as_ref() {
        let different_generation = *existing_pid as u32 != owner_pid
            || (*existing_started_s != 0 && *existing_started_s as u64 != owner_started_s);
        if different_generation && (is_active_status(status) || is_hibernated_status(status)) {
            return Err(format!(
                "turn claim {} is owned by another process generation (status '{status}'); refusing to overwrite it",
                claim.session_id
            ));
        }
    }
    if existing
        .as_ref()
        .is_some_and(|(_, _, status, _)| is_hibernated_status(status))
    {
        return Err(format!(
            "turn claim {} is hibernated; resume the hibernation instead of starting a second run",
            claim.session_id
        ));
    }
    let fencing_token = existing
        .as_ref()
        .map(|(_, _, _, fence)| (*fence as u64).saturating_add(1))
        .unwrap_or(1);
    conn.execute(
        &format!(
            "INSERT OR REPLACE INTO harness_turn_claims ({COLUMNS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)"
        ),
        params![
            claim.session_id,
            claim.thread_id,
            claim.dir,
            claim.prompt,
            claim.history_json,
            claim.provider,
            claim.model,
            claim.mode,
            claim.worktree,
            claim.remote_server_id,
            owner_pid as i64,
            owner_started_s as i64,
            claim.turns_used as i64,
            claim.total_tokens as i64,
            claim.stage,
            claim.status,
            fencing_token as i64,
            claim.hibernated_at_ms,
            claim.hibernation_json,
            claim.started_at_ms,
            claim.updated_at_ms,
        ],
    )
    .map_err(|e| format!("write turn claim {}: {e}", claim.session_id))?;
    Ok(())
}

/// Advance the stage/token counters of a running claim and refresh its
/// timestamp. Settled or interrupted rows are never resurrected.
/// Returns whether a row was updated.
pub fn mark_stage(
    conn: &Connection,
    session_id: &str,
    stage: &str,
    turns_used: u32,
    total_tokens: u64,
) -> Result<bool, String> {
    let (owner_pid, owner_started_s) = current_owner();
    let changed = conn
        .execute(
            "UPDATE harness_turn_claims
                SET stage = ?2, turns_used = ?3, total_tokens = ?4, updated_at_ms = ?5
              WHERE session_id = ?1 AND status = ?6
                AND (owner_pid IS NULL OR (owner_pid = ?7 AND owner_started_s = ?8))",
            params![
                session_id,
                stage,
                turns_used as i64,
                total_tokens as i64,
                now_ms(),
                STATUS_RUNNING,
                owner_pid as i64,
                owner_started_s as i64,
            ],
        )
        .map_err(|e| format!("mark turn claim stage {session_id}: {e}"))?;
    Ok(changed > 0)
}

/// Refresh the heartbeat of a running claim without changing its stage.
pub fn touch(conn: &Connection, session_id: &str) -> Result<bool, String> {
    let changed = conn
        .execute(
            "UPDATE harness_turn_claims SET updated_at_ms = ?2
              WHERE session_id = ?1 AND status = ?3",
            params![session_id, now_ms(), STATUS_RUNNING],
        )
        .map_err(|e| format!("touch turn claim {session_id}: {e}"))?;
    Ok(changed > 0)
}

/// Settle a running claim. `status` must be `settled`, `review` or `stopped`;
/// the update is a compare-and-set on `status = 'running'`, so two callers (a
/// normal exit and a recovery scan) cannot both claim the settlement.
///
/// A `recovering` row is a reservation owned by the process that made it and
/// is never settled here: a late exit of the previous run must not stomp a
/// recovery start. The reservation holder settles it through
/// [`settle_reservation`].
pub fn settle(conn: &Connection, session_id: &str, status: &str) -> Result<bool, String> {
    if status != STATUS_SETTLED && status != STATUS_REVIEW && status != STATUS_STOPPED {
        return Err(format!(
            "turn claim status must be '{STATUS_SETTLED}', '{STATUS_REVIEW}' or '{STATUS_STOPPED}', got '{status}'"
        ));
    }
    let changed = conn
        .execute(
            "UPDATE harness_turn_claims SET status = ?2, updated_at_ms = ?3
              WHERE session_id = ?1 AND status = ?4",
            params![session_id, status, now_ms(), STATUS_RUNNING],
        )
        .map_err(|e| format!("settle turn claim {session_id}: {e}"))?;
    Ok(changed > 0)
}

/// Settle a `recovering` reservation that a recovery scan still owns.
///
/// `fencing_token` is the generation the caller read: a re-reservation by
/// another process, or a resumed run, advanced it, so the update is then a
/// no-op instead of overwriting newer work.
pub fn settle_reservation(
    conn: &Connection,
    session_id: &str,
    fencing_token: u64,
    status: &str,
) -> Result<bool, String> {
    if status != STATUS_SETTLED && status != STATUS_REVIEW && status != STATUS_STOPPED {
        return Err(format!(
            "turn claim status must be '{STATUS_SETTLED}', '{STATUS_REVIEW}' or '{STATUS_STOPPED}', got '{status}'"
        ));
    }
    conn.execute(
        "UPDATE harness_turn_claims SET status = ?2, updated_at_ms = ?3
          WHERE session_id = ?1 AND status = ?4 AND fencing_token = ?5",
        params![
            session_id,
            status,
            now_ms(),
            STATUS_RECOVERING,
            fencing_token as i64
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("settle turn claim {session_id} reservation: {e}"))
}

/// Atomically reserve an active or interrupted claim for a recovery start.
///
/// The update is a compare-and-set on both the status and the version we read
/// (`updated_at_ms`). Two recovery scans, two windows, or two manual clicks can
/// all read the same row, but exactly one transitions it to `recovering`; the
/// rest get `false` and must not start a second run.
pub fn try_reserve(
    conn: &Connection,
    session_id: &str,
    expected_status: &str,
    expected_updated_at_ms: i64,
) -> Result<bool, String> {
    if !is_active_status(expected_status) && expected_status != STATUS_REVIEW {
        return Err(format!(
            "turn claim {session_id} cannot be reserved from status '{expected_status}'"
        ));
    }
    let (owner_pid, owner_started_s) = current_owner();
    // Always move the version forward, even within the same millisecond, so a
    // second CAS built from the same read can never win twice.
    let next_ms = now_ms().max(expected_updated_at_ms.saturating_add(1));
    let changed = conn
        .execute(
            "UPDATE harness_turn_claims
                SET status = ?2, owner_pid = ?3, owner_started_s = ?4, updated_at_ms = ?5,
                    fencing_token = fencing_token + 1
              WHERE session_id = ?1 AND status = ?6 AND updated_at_ms = ?7",
            params![
                session_id,
                STATUS_RECOVERING,
                owner_pid as i64,
                owner_started_s as i64,
                next_ms,
                expected_status,
                expected_updated_at_ms,
            ],
        )
        .map_err(|e| format!("reserve turn claim {session_id}: {e}"))?;
    Ok(changed > 0)
}

/// Release this process's recovery reservation back to `review`.
///
/// If the run already started and replaced the row with `running`, the CAS
/// fails and the run is left alone. If another process stole a stale
/// reservation, the owner check prevents this process from overwriting it.
pub fn release_reservation(conn: &Connection, session_id: &str) -> Result<bool, String> {
    let (owner_pid, owner_started_s) = current_owner();
    let changed = conn
        .execute(
            "UPDATE harness_turn_claims
                SET status = ?2, updated_at_ms = ?3
              WHERE session_id = ?1 AND status = ?4
                AND owner_pid = ?5 AND owner_started_s = ?6",
            params![
                session_id,
                STATUS_REVIEW,
                now_ms(),
                STATUS_RECOVERING,
                owner_pid as i64,
                owner_started_s as i64,
            ],
        )
        .map_err(|e| format!("release turn claim {session_id}: {e}"))?;
    Ok(changed > 0)
}

/// Every claim still marked running, oldest heartbeat first.
pub fn running_claims(conn: &Connection) -> Result<Vec<TurnClaim>, String> {
    let sql = format!(
        "SELECT {COLUMNS} FROM harness_turn_claims
          WHERE status = ?1 ORDER BY updated_at_ms ASC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("prepare running turn claims: {e}"))?;
    let rows = stmt
        .query_map(params![STATUS_RUNNING], row_to_claim)
        .map_err(|e| format!("query running turn claims: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("read running turn claim: {e}"))?);
    }
    Ok(out)
}

/// Every claim still marked `running` or `recovering`, oldest heartbeat first.
pub fn active_claims(conn: &Connection) -> Result<Vec<TurnClaim>, String> {
    let sql = format!(
        "SELECT {COLUMNS} FROM harness_turn_claims
          WHERE status IN (?1, ?2) ORDER BY updated_at_ms ASC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("prepare active turn claims: {e}"))?;
    let rows = stmt
        .query_map(params![STATUS_RUNNING, STATUS_RECOVERING], row_to_claim)
        .map_err(|e| format!("query active turn claims: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("read active turn claim: {e}"))?);
    }
    Ok(out)
}

/// Proven-review claims that can still be resumed after a restart.
///
/// Only the current `review` marker is returned. Legacy `interrupted` rows are
/// deliberately excluded: they may be explicit Stops from an older release and
/// remain view-only. Explicitly stopped claims are excluded too. Newest first,
/// bounded so one corrupt project cannot flood the recovery surface.
pub fn resumable_review_claims(conn: &Connection, limit: usize) -> Result<Vec<TurnClaim>, String> {
    let sql = format!(
        "SELECT {COLUMNS} FROM harness_turn_claims
          WHERE status = ?1 ORDER BY updated_at_ms DESC LIMIT ?2"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("prepare resumable turn claims: {e}"))?;
    let rows = stmt
        .query_map(params![STATUS_REVIEW, limit as i64], row_to_claim)
        .map_err(|e| format!("query resumable turn claims: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("read resumable turn claim: {e}"))?);
    }
    Ok(out)
}

/// One claim by session id, whatever its status.
pub fn load_claim(conn: &Connection, session_id: &str) -> Result<Option<TurnClaim>, String> {
    let sql = format!("SELECT {COLUMNS} FROM harness_turn_claims WHERE session_id = ?1");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("prepare turn claim {session_id}: {e}"))?;
    let mut rows = stmt
        .query_map(params![session_id], row_to_claim)
        .map_err(|e| format!("query turn claim {session_id}: {e}"))?;
    match rows.next() {
        Some(row) => {
            Ok(Some(row.map_err(|e| {
                format!("read turn claim {session_id}: {e}")
            })?))
        }
        None => Ok(None),
    }
}

/// The claim's stored history as messages. `None` when there is no claim; a
/// stored-but-unparsable payload is an error the recovery path turns into an
/// interrupted claim.
pub fn history(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<Vec<serde_json::Value>>, String> {
    let Some(claim) = load_claim(conn, session_id)? else {
        return Ok(None);
    };
    serde_json::from_str::<Vec<serde_json::Value>>(&claim.history_json)
        .map(Some)
        .map_err(|e| format!("turn claim {session_id} history is not a message array: {e}"))
}

/// Delete settled/interrupted claims older than `before_ms` so the table (which
/// can hold up to 4 MiB of history per row) does not grow forever.
pub fn prune_settled(conn: &Connection, before_ms: i64) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM harness_turn_claims
          WHERE status IN (?1, ?2, ?3, ?4) AND updated_at_ms < ?5",
        params![
            STATUS_SETTLED,
            STATUS_STOPPED,
            STATUS_REVIEW,
            STATUS_INTERRUPTED,
            before_ms
        ],
    )
    .map_err(|e| format!("prune turn claims: {e}"))
}

/// The recovery rule, kept pure so it can be tested without spawning a run.
///
/// Only `running` and `recovering` claims are considered; `review` is surfaced
/// separately, legacy `interrupted` is view-only, and `stopped` is terminal.
///
/// * A claim with a live `SESSIONS` entry is owned by this process — never
///   touched.
/// * A claim whose recorded owner process is gone is orphaned: recovery may act
///   immediately, so a quick restart resumes without waiting out a stale grace.
/// * A claim owned by a different, still-alive process is that process's work;
///   defer it so two simultaneous launches cannot run the same turn twice.
/// * A `recovering` claim reserved by this process is a start already in
///   flight; never re-reserve it, however slow it is.
/// * A claim written by this process (but not yet in `SESSIONS`) or one with no
///   recorded owner must also be older than `stale_after_ms`: the row is written
///   just before the session registers, and recovery must not steal that start.
/// * `stage = "provider"` resumes; every other stage (tools ran, unknown stage)
///   is interrupted and reported.
pub fn plan_recovery(
    claims: &[TurnClaim],
    now: i64,
    live_sessions: &HashSet<String>,
    stale_after_ms: i64,
    current_pid: u32,
    current_started_s: u64,
    is_alive: impl Fn(u32, u64) -> bool,
) -> Vec<RecoveryDecision> {
    let mut decisions = Vec::new();
    for claim in claims {
        if !is_active_status(&claim.status) {
            continue;
        }
        if live_sessions.contains(&claim.session_id) {
            continue;
        }
        match owner_state(claim, current_pid, current_started_s, &is_alive) {
            OwnerState::OtherAlive => {
                decisions.push(RecoveryDecision {
                    claim: claim.clone(),
                    action: RecoveryAction::Defer,
                    reason: format!(
                        "owned by live process {} (started {}); leaving it to that instance",
                        claim.owner_pid.unwrap_or_default(),
                        claim.owner_started_s
                    ),
                });
                continue;
            }
            OwnerState::Dead => {}
            OwnerState::SelfProcess => {
                // A reservation made by this process is a start already in
                // flight. Never re-reserve it, even if the start is slow; a
                // second start would be a duplicate. It becomes retryable once
                // this process exits (owner dead) or the run replaces it.
                if claim.status == STATUS_RECOVERING {
                    decisions.push(RecoveryDecision {
                        claim: claim.clone(),
                        action: RecoveryAction::Defer,
                        reason:
                            "recovery start is already reserved by this process; waiting for it"
                                .to_string(),
                    });
                    continue;
                }
                let age = now.saturating_sub(claim.updated_at_ms);
                if age < stale_after_ms {
                    decisions.push(RecoveryDecision {
                        claim: claim.clone(),
                        action: RecoveryAction::Defer,
                        reason: format!(
                            "recently written claim from this process ({age}ms old); waiting for its session to register"
                        ),
                    });
                    continue;
                }
            }
            OwnerState::Unknown => {
                let age = now.saturating_sub(claim.updated_at_ms);
                if age < stale_after_ms {
                    decisions.push(RecoveryDecision {
                        claim: claim.clone(),
                        action: RecoveryAction::Defer,
                        reason: format!(
                            "recently written legacy claim ({age}ms old); waiting out the start grace"
                        ),
                    });
                    continue;
                }
            }
        }
        if claim.stage == STAGE_PROVIDER {
            decisions.push(RecoveryDecision {
                claim: claim.clone(),
                action: RecoveryAction::Resume,
                reason: "provider stage: no tool had run, safe to resume from stored history"
                    .to_string(),
            });
        } else {
            decisions.push(RecoveryDecision {
                claim: claim.clone(),
                action: RecoveryAction::Interrupt,
                reason: format!(
                    "stage '{}' may have executed tools; leaving the workspace as-is for review",
                    claim.stage
                ),
            });
        }
    }
    decisions
}

// ── Hibernation: durable thread ownership ───────────────────────────────────
//
// A hibernated run released its worker but still owns its thread. The ownership
// row is the single authority for "may a follow-up start a second primary run?"
// and for the exactly-once resume. Follow-ups are admitted atomically together
// with their mailbox row, so a crash cannot lose or duplicate one.

pub const HIBERNATION_SUSPENDED: &str = "suspended";
pub const HIBERNATION_RESUMING: &str = "resuming";
pub const HIBERNATION_RESUMED: &str = "resumed";
pub const HIBERNATION_CANCELLED: &str = "cancelled";
pub const HIBERNATION_FAILED: &str = "failed";

/// Where the run was in its agent mailbox when it suspended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxPosition {
    pub agent_id: String,
    pub mailbox_id: String,
    pub fencing_token: u64,
}

/// Budget counters carried across hibernation. Runtime limits are optional so a
/// run without an explicit cap keeps working.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BudgetSnapshot {
    pub turns_used: u32,
    pub max_turns: Option<u32>,
    pub total_tokens: u64,
    pub token_budget: Option<u64>,
}

/// One follow-up admitted while the thread was hibernated. The mailbox id links
/// it to the durable inbox row written in the same transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HibernatedFollowup {
    pub id: String,
    pub idempotency_key: String,
    pub prompt: String,
    pub mailbox_id: Option<String>,
    pub admitted_at_ms: i64,
}

/// Everything a resume needs besides the session transcript (which stays in the
/// turn claim / chat history): mailbox position, context revision, budget,
/// pending operation refs and a reference to an existing workspace checkpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct HibernationContinuation {
    pub mailbox_position: Option<MailboxPosition>,
    pub context_revision: Option<String>,
    pub budget: BudgetSnapshot,
    pub pending_operation_ids: Vec<String>,
    /// Reference to a row in `harness_thread_checkpoints`. Never a copy of the
    /// snapshot itself.
    pub checkpoint_id: Option<String>,
    /// Opaque harness payload needed to restore the run (serialized options,
    /// pending plan, ...). Kept generic so this module stays independent of
    /// `harness.rs`.
    pub resume: serde_json::Value,
    pub followups: Vec<HibernatedFollowup>,
}

/// One logical thread-ownership row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HibernationRecord {
    pub project_dir: String,
    pub thread_id: String,
    pub session_id: String,
    pub state: String,
    pub reason: Option<String>,
    pub continuation: HibernationContinuation,
    pub fencing_token: u64,
    pub owner_pid: Option<u32>,
    pub owner_started_s: u64,
    pub checkpoint_id: Option<String>,
    pub hibernated_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

impl HibernationRecord {
    /// True while the thread still belongs to the hibernated continuation:
    /// a follow-up must not start a second primary run.
    pub fn blocks_new_primary_run(&self) -> bool {
        self.state == HIBERNATION_SUSPENDED || self.state == HIBERNATION_RESUMING
    }
}

const HIBERNATION_COLUMNS: &str = "project_dir, thread_id, session_id, state, reason, \
                                    continuation_json, fencing_token, owner_pid, \
                                    owner_started_s, checkpoint_id, hibernated_at_ms, \
                                    updated_at_ms";

fn row_to_hibernation(row: &rusqlite::Row<'_>) -> rusqlite::Result<HibernationRecord> {
    let continuation_json: String = row.get(5)?;
    let continuation = serde_json::from_str::<HibernationContinuation>(&continuation_json)
        .unwrap_or_else(|e| {
            tracing::warn!(
                "hibernation continuation is not valid JSON ({e}); treating it as empty"
            );
            HibernationContinuation::default()
        });
    Ok(HibernationRecord {
        project_dir: row.get(0)?,
        thread_id: row.get(1)?,
        session_id: row.get(2)?,
        state: row.get(3)?,
        reason: row.get(4)?,
        continuation,
        fencing_token: row.get::<_, i64>(6)? as u64,
        owner_pid: row.get::<_, Option<i64>>(7)?.map(|pid| pid as u32),
        owner_started_s: row.get::<_, i64>(8)? as u64,
        checkpoint_id: row.get(9)?,
        hibernated_at_ms: row.get(10)?,
        updated_at_ms: row.get(11)?,
    })
}

/// One ownership row by project + thread.
pub fn load_hibernation(
    conn: &Connection,
    project_dir: &str,
    thread_id: &str,
) -> Result<Option<HibernationRecord>, String> {
    conn.query_row(
        &format!(
            "SELECT {HIBERNATION_COLUMNS} FROM harness_thread_ownership
              WHERE project_dir = ?1 AND thread_id = ?2"
        ),
        params![project_dir, thread_id],
        row_to_hibernation,
    )
    .optional()
    .map_err(|e| format!("read hibernation for thread {thread_id}: {e}"))
}

/// The ownership row only if it still blocks a new primary run.
pub fn hibernated_thread_owner(
    conn: &Connection,
    project_dir: &str,
    thread_id: &str,
) -> Result<Option<HibernationRecord>, String> {
    Ok(load_hibernation(conn, project_dir, thread_id)?
        .filter(HibernationRecord::blocks_new_primary_run))
}

/// Whether any thread in this project is hibernated (queue promotion must hold).
pub fn has_hibernated_threads(conn: &Connection, project_dir: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM harness_thread_ownership
             WHERE project_dir = ?1 AND state IN (?2, ?3)
         )",
        params![project_dir, HIBERNATION_SUSPENDED, HIBERNATION_RESUMING],
        |row| row.get::<_, i64>(0),
    )
    .map(|exists| exists == 1)
    .map_err(|e| format!("read hibernated threads: {e}"))
}

/// Thread ids that are hibernated right now. Recovery skips their claims.
pub fn hibernated_thread_ids(
    conn: &Connection,
    project_dir: &str,
) -> Result<HashSet<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT thread_id FROM harness_thread_ownership
              WHERE project_dir = ?1 AND state IN (?2, ?3)",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            params![project_dir, HIBERNATION_SUSPENDED, HIBERNATION_RESUMING],
            |row| row.get::<_, String>(0),
        )
        .map_err(|e| e.to_string())?;
    let mut out = HashSet::new();
    for row in rows {
        out.insert(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// Rows shown in the UI (newest first), bounded.
pub fn list_hibernations(
    conn: &Connection,
    project_dir: Option<&str>,
    limit: usize,
) -> Result<Vec<HibernationRecord>, String> {
    let sql = format!(
        "SELECT {HIBERNATION_COLUMNS} FROM harness_thread_ownership
          WHERE (?1 IS NULL OR project_dir = ?1)
          ORDER BY updated_at_ms DESC LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![project_dir, limit as i64], row_to_hibernation)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Request to park a run.
#[derive(Debug, Clone)]
pub struct HibernateRequest<'a> {
    pub project_dir: &'a str,
    pub thread_id: &'a str,
    pub session_id: &'a str,
    pub reason: Option<&'a str>,
    pub continuation: HibernationContinuation,
}

/// Park a run: write (or refresh) the durable continuation and keep logical
/// ownership of the thread. A second suspension of the same thread updates the
/// continuation and bumps the fence; it is refused while a resume is in flight.
pub fn hibernate_thread(
    conn: &Connection,
    request: &HibernateRequest<'_>,
    now_ms: i64,
) -> Result<HibernationRecord, String> {
    if request.project_dir.trim().is_empty()
        || request.thread_id.trim().is_empty()
        || request.session_id.trim().is_empty()
    {
        return Err("hibernation needs a project directory, thread id and session id".to_string());
    }
    let existing = load_hibernation(conn, request.project_dir, request.thread_id)?;
    if existing
        .as_ref()
        .is_some_and(|record| record.state == HIBERNATION_RESUMING)
    {
        return Err(format!(
            "thread {} is already being resumed; wait for that start",
            request.thread_id
        ));
    }
    let continuation_json = serde_json::to_string(&request.continuation)
        .map_err(|e| format!("serialize hibernation continuation: {e}"))?;
    let checkpoint_id = request.continuation.checkpoint_id.clone();
    let (owner_pid, owner_started_s) = current_owner();
    let fencing_token = existing
        .as_ref()
        .map(|record| record.fencing_token.saturating_add(1))
        .unwrap_or(1);
    let hibernated_at_ms = existing
        .as_ref()
        .and_then(|record| record.hibernated_at_ms)
        .unwrap_or(now_ms);
    let changed = conn
        .execute(
            "INSERT INTO harness_thread_ownership
               (project_dir, thread_id, session_id, state, reason, continuation_json,
                fencing_token, owner_pid, owner_started_s, checkpoint_id,
                hibernated_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(project_dir, thread_id) DO UPDATE SET
                session_id = excluded.session_id,
                state = excluded.state,
                reason = excluded.reason,
                continuation_json = excluded.continuation_json,
                fencing_token = excluded.fencing_token,
                owner_pid = excluded.owner_pid,
                owner_started_s = excluded.owner_started_s,
                checkpoint_id = excluded.checkpoint_id,
                hibernated_at_ms = excluded.hibernated_at_ms,
                updated_at_ms = excluded.updated_at_ms
              WHERE harness_thread_ownership.state != ?13",
            params![
                request.project_dir,
                request.thread_id,
                request.session_id,
                HIBERNATION_SUSPENDED,
                request.reason,
                continuation_json,
                fencing_token as i64,
                owner_pid as i64,
                owner_started_s as i64,
                checkpoint_id,
                hibernated_at_ms,
                now_ms,
                HIBERNATION_RESUMING,
            ],
        )
        .map_err(|e| format!("hibernate thread {}: {e}", request.thread_id))?;
    if changed == 0 {
        return Err(format!(
            "thread {} is already being resumed; wait for that start",
            request.thread_id
        ));
    }
    load_hibernation(conn, request.project_dir, request.thread_id)?
        .ok_or_else(|| "hibernation row vanished after write".to_string())
}

/// Outcome of a cancellation request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HibernationCancelOutcome {
    Cancelled,
    ResumeInProgress,
    NotFound,
    AlreadyTerminal,
}

/// Cancel a suspended continuation. A resume that is already in flight is not
/// silently killed: the caller must stop that run, then cancel after it
/// releases the reservation back to `suspended`.
pub fn cancel_hibernation(
    conn: &Connection,
    project_dir: &str,
    thread_id: &str,
    now_ms: i64,
) -> Result<HibernationCancelOutcome, String> {
    let Some(record) = load_hibernation(conn, project_dir, thread_id)? else {
        return Ok(HibernationCancelOutcome::NotFound);
    };
    match record.state.as_str() {
        HIBERNATION_RESUMING => return Ok(HibernationCancelOutcome::ResumeInProgress),
        HIBERNATION_SUSPENDED => {}
        _ => return Ok(HibernationCancelOutcome::AlreadyTerminal),
    }
    let changed = conn
        .execute(
            "UPDATE harness_thread_ownership
                SET state = ?3, reason = COALESCE(reason, 'cancelled'), updated_at_ms = ?4
              WHERE project_dir = ?1 AND thread_id = ?2 AND state = ?5",
            params![
                project_dir,
                thread_id,
                HIBERNATION_CANCELLED,
                now_ms,
                HIBERNATION_SUSPENDED
            ],
        )
        .map_err(|e| format!("cancel hibernation for thread {thread_id}: {e}"))?;
    Ok(if changed > 0 {
        HibernationCancelOutcome::Cancelled
    } else {
        HibernationCancelOutcome::AlreadyTerminal
    })
}

/// Atomically reserve the suspended continuation for exactly one resume.
///
/// The compare-and-set is on the state and the version read by the caller, and
/// the fence is incremented, so two windows, a UI retry and a restart scan can
/// all read the same row but only one can start the run.
pub fn reserve_hibernation_resume(
    conn: &Connection,
    project_dir: &str,
    thread_id: &str,
    expected_updated_at_ms: i64,
    now_ms: i64,
) -> Result<Option<HibernationRecord>, String> {
    let (owner_pid, owner_started_s) = current_owner();
    let next_ms = now_ms.max(expected_updated_at_ms.saturating_add(1));
    let changed = conn
        .execute(
            "UPDATE harness_thread_ownership
                SET state = ?3, fencing_token = fencing_token + 1,
                    owner_pid = ?4, owner_started_s = ?5, updated_at_ms = ?6
              WHERE project_dir = ?1 AND thread_id = ?2
                AND state = ?7 AND updated_at_ms = ?8",
            params![
                project_dir,
                thread_id,
                HIBERNATION_RESUMING,
                owner_pid as i64,
                owner_started_s as i64,
                next_ms,
                HIBERNATION_SUSPENDED,
                expected_updated_at_ms
            ],
        )
        .map_err(|e| format!("reserve hibernation resume for thread {thread_id}: {e}"))?;
    if changed == 0 {
        return Ok(None);
    }
    load_hibernation(conn, project_dir, thread_id)
}

/// Mark a reserved resume as successfully restored. The fence and owner must
/// still be ours, so a takeover cannot be completed by the old process.
pub fn complete_hibernation_resume(
    conn: &Connection,
    project_dir: &str,
    thread_id: &str,
    fencing_token: u64,
    now_ms: i64,
) -> Result<bool, String> {
    let (owner_pid, owner_started_s) = current_owner();
    conn.execute(
        "UPDATE harness_thread_ownership
            SET state = ?4, updated_at_ms = ?5
          WHERE project_dir = ?1 AND thread_id = ?2 AND state = ?6
            AND fencing_token = ?3 AND owner_pid = ?7 AND owner_started_s = ?8",
        params![
            project_dir,
            thread_id,
            fencing_token as i64,
            HIBERNATION_RESUMED,
            now_ms,
            HIBERNATION_RESUMING,
            owner_pid as i64,
            owner_started_s as i64
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("complete hibernation resume for thread {thread_id}: {e}"))
}

/// A resume that failed before the run started goes back to `suspended` so it is
/// retryable. It is not a terminal failure and never starts a duplicate.
pub fn release_hibernation_resume(
    conn: &Connection,
    project_dir: &str,
    thread_id: &str,
    fencing_token: u64,
    reason: &str,
    now_ms: i64,
) -> Result<bool, String> {
    let (owner_pid, owner_started_s) = current_owner();
    conn.execute(
        "UPDATE harness_thread_ownership
            SET state = ?4, reason = ?5, updated_at_ms = ?6
          WHERE project_dir = ?1 AND thread_id = ?2 AND state = ?7
            AND fencing_token = ?3 AND owner_pid = ?8 AND owner_started_s = ?9",
        params![
            project_dir,
            thread_id,
            fencing_token as i64,
            HIBERNATION_SUSPENDED,
            reason,
            now_ms,
            HIBERNATION_RESUMING,
            owner_pid as i64,
            owner_started_s as i64
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("release hibernation resume for thread {thread_id}: {e}"))
}

/// Terminal failure (unreadable continuation, missing checkpoint, ...). Unlike a
/// release this is not retried automatically; the UI shows it for review.
pub fn fail_hibernation_resume(
    conn: &Connection,
    project_dir: &str,
    thread_id: &str,
    fencing_token: u64,
    reason: &str,
    now_ms: i64,
) -> Result<bool, String> {
    let (owner_pid, owner_started_s) = current_owner();
    conn.execute(
        "UPDATE harness_thread_ownership
            SET state = ?4, reason = ?5, updated_at_ms = ?6
          WHERE project_dir = ?1 AND thread_id = ?2 AND state = ?7
            AND fencing_token = ?3 AND owner_pid = ?8 AND owner_started_s = ?9",
        params![
            project_dir,
            thread_id,
            fencing_token as i64,
            HIBERNATION_FAILED,
            reason,
            now_ms,
            HIBERNATION_RESUMING,
            owner_pid as i64,
            owner_started_s as i64
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("fail hibernation resume for thread {thread_id}: {e}"))
}

/// What a restart scan repaired.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HibernationRecovery {
    /// Reservations whose run never started; now retryable.
    pub released: usize,
    /// Reservations whose run did start; ownership is now released.
    pub completed: usize,
}

/// Repair reservations left behind by a dead process.
///
/// A resume reserves the row, then starts the run. If the process dies in
/// between, the continuation must not be stranded as `resuming` forever:
///   * if the session's claim is active, the run did start - mark it resumed;
///   * otherwise nothing started - release it back to `suspended`.
pub fn recover_hibernations(
    conn: &Connection,
    project_dir: &str,
    now_ms: i64,
    is_alive: impl Fn(u32, u64) -> bool,
) -> Result<HibernationRecovery, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {HIBERNATION_COLUMNS} FROM harness_thread_ownership
              WHERE project_dir = ?1 AND state = ?2"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            params![project_dir, HIBERNATION_RESUMING],
            row_to_hibernation,
        )
        .map_err(|e| e.to_string())?;
    let mut reserved: Vec<HibernationRecord> = Vec::new();
    for row in rows {
        reserved.push(row.map_err(|e| e.to_string())?);
    }
    drop(stmt);
    let mut report = HibernationRecovery::default();
    for record in reserved {
        if record
            .owner_pid
            .is_some_and(|pid| is_alive(pid, record.owner_started_s))
        {
            continue;
        }
        let claim_is_active = load_claim(conn, &record.session_id)?
            .is_some_and(|claim| is_active_status(&claim.status));
        let changed = if claim_is_active {
            conn.execute(
                "UPDATE harness_thread_ownership
                    SET state = ?3, updated_at_ms = ?4
                  WHERE project_dir = ?1 AND thread_id = ?2
                    AND state = ?5 AND fencing_token = ?6",
                params![
                    project_dir,
                    record.thread_id,
                    HIBERNATION_RESUMED,
                    now_ms,
                    HIBERNATION_RESUMING,
                    record.fencing_token as i64
                ],
            )
            .map_err(|e| e.to_string())?
        } else {
            conn.execute(
                "UPDATE harness_thread_ownership
                    SET state = ?3, reason = 'resume owner died before the run started',
                        updated_at_ms = ?4
                  WHERE project_dir = ?1 AND thread_id = ?2
                    AND state = ?5 AND fencing_token = ?6",
                params![
                    project_dir,
                    record.thread_id,
                    HIBERNATION_SUSPENDED,
                    now_ms,
                    HIBERNATION_RESUMING,
                    record.fencing_token as i64
                ],
            )
            .map_err(|e| e.to_string())?
        };
        if changed > 0 {
            if claim_is_active {
                report.completed += 1;
            } else {
                report.released += 1;
            }
        }
    }
    Ok(report)
}

/// Keep ownership rows bounded: only terminal rows are pruned.
pub fn prune_hibernations(conn: &Connection, before_ms: i64) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM harness_thread_ownership
          WHERE state IN (?1, ?2, ?3) AND updated_at_ms < ?4",
        params![
            HIBERNATION_RESUMED,
            HIBERNATION_CANCELLED,
            HIBERNATION_FAILED,
            before_ms
        ],
    )
    .map_err(|e| format!("prune hibernations: {e}"))
}

/// One follow-up waiting to be admitted to a hibernated thread.
pub struct FollowupInput<'a> {
    pub prompt: &'a str,
    pub idempotency_key: &'a str,
    pub mailbox_kind: &'a str,
    pub payload: serde_json::Value,
}

/// What `admit_followup` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowupAdmission {
    /// No suspended continuation owns this thread; the caller may start normally.
    NotHibernated,
    /// A continuation exists but no longer accepts work (resumed/cancelled/...).
    Refused { state: String },
    Admitted {
        followup_id: String,
        mailbox_id: String,
        was_new: bool,
    },
}

/// Admit a follow-up into a hibernated thread.
///
/// The mailbox row and the continuation entry are written in one transaction:
/// a crash either keeps both or neither, so the follow-up is never lost and
/// never delivered twice. The idempotency key makes a retried call a no-op.
pub fn admit_followup(
    conn: &mut Connection,
    project_dir: &str,
    thread_id: &str,
    input: &FollowupInput<'_>,
    now_ms: i64,
) -> Result<FollowupAdmission, String> {
    if input.idempotency_key.trim().is_empty() {
        return Err("a hibernated follow-up needs an idempotency key".to_string());
    }
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("begin hibernated follow-up admission: {e}"))?;
    let Some(mut record) = load_hibernation(&tx, project_dir, thread_id)? else {
        return Ok(FollowupAdmission::NotHibernated);
    };
    if !record.blocks_new_primary_run() {
        return Ok(FollowupAdmission::Refused {
            state: record.state,
        });
    }
    if let Some(existing) = record
        .continuation
        .followups
        .iter()
        .find(|followup| followup.idempotency_key == input.idempotency_key)
    {
        return Ok(FollowupAdmission::Admitted {
            followup_id: existing.id.clone(),
            mailbox_id: existing.mailbox_id.clone().unwrap_or_default(),
            was_new: false,
        });
    }
    let mut message = super::mailbox::NewMailboxMessage::new(
        project_dir.to_string(),
        format!("thread:{thread_id}"),
        input.mailbox_kind,
        input.payload.clone(),
        input.idempotency_key,
    );
    message.thread_id = Some(thread_id.to_string());
    message.run_id = Some(record.session_id.clone());
    message.max_attempts = 3;
    let enqueued = super::mailbox::enqueue(&tx, &message, now_ms)?;
    let followup = HibernatedFollowup {
        id: format!("followup-{}", uuid::Uuid::new_v4()),
        idempotency_key: input.idempotency_key.to_string(),
        prompt: input.prompt.to_string(),
        mailbox_id: Some(enqueued.entry.mailbox_id.clone()),
        admitted_at_ms: now_ms,
    };
    record.continuation.followups.push(followup.clone());
    let continuation_json = serde_json::to_string(&record.continuation)
        .map_err(|e| format!("serialize hibernation continuation: {e}"))?;
    let changed = tx
        .execute(
            "UPDATE harness_thread_ownership
                SET continuation_json = ?3, updated_at_ms = ?4
              WHERE project_dir = ?1 AND thread_id = ?2 AND state IN (?5, ?6)",
            params![
                project_dir,
                thread_id,
                continuation_json,
                now_ms,
                HIBERNATION_SUSPENDED,
                HIBERNATION_RESUMING
            ],
        )
        .map_err(|e| format!("attach follow-up to hibernation: {e}"))?;
    if changed == 0 {
        return Err("the hibernation changed while the follow-up was admitted".to_string());
    }
    tx.commit()
        .map_err(|e| format!("commit hibernated follow-up: {e}"))?;
    Ok(FollowupAdmission::Admitted {
        followup_id: followup.id,
        mailbox_id: enqueued.entry.mailbox_id,
        was_new: enqueued.inserted,
    })
}

// ── Claim lifecycle for hibernation ─────────────────────────────────────────

/// Park the claim of a hibernated run. Only the owning process may do it, and a
/// second call is a no-op: `hibernated` is not an active status.
pub fn hibernate_claim(
    conn: &Connection,
    session_id: &str,
    hibernation_json: Option<&str>,
    now_ms: i64,
) -> Result<bool, String> {
    let (owner_pid, owner_started_s) = current_owner();
    conn.execute(
        "UPDATE harness_turn_claims
            SET status = ?2, hibernated_at_ms = ?3, hibernation_json = ?4,
                updated_at_ms = ?3
          WHERE session_id = ?1
            AND (
                (status IN (?5, ?6)
                    AND (owner_pid IS NULL OR (owner_pid = ?7 AND owner_started_s = ?8)))
                OR status = ?9
            )",
        params![
            session_id,
            STATUS_HIBERNATED,
            now_ms,
            hibernation_json,
            STATUS_RUNNING,
            STATUS_RECOVERING,
            owner_pid as i64,
            owner_started_s as i64,
            STATUS_REVIEW
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("hibernate turn claim {session_id}: {e}"))
}

/// Revive a hibernated claim for its one allowed resume. The fence advances, so
/// every operation begun by the suspended worker is stale from here on.
pub fn resume_hibernated_claim(
    conn: &Connection,
    session_id: &str,
    now_ms: i64,
) -> Result<bool, String> {
    let (owner_pid, owner_started_s) = current_owner();
    let next_ms = now_ms.max(
        conn.query_row(
            "SELECT updated_at_ms FROM harness_turn_claims WHERE session_id = ?1",
            [session_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or(now_ms)
        .saturating_add(1),
    );
    conn.execute(
        "UPDATE harness_turn_claims
            SET status = ?2, fencing_token = fencing_token + 1,
                owner_pid = ?3, owner_started_s = ?4, updated_at_ms = ?5,
                hibernated_at_ms = NULL, hibernation_json = NULL
          WHERE session_id = ?1 AND status = ?6",
        params![
            session_id,
            STATUS_RUNNING,
            owner_pid as i64,
            owner_started_s as i64,
            next_ms,
            STATUS_HIBERNATED
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("resume hibernated claim {session_id}: {e}"))
}

/// A failed resume restores the parked claim instead of leaving a zombie running
/// row. Only this process's freshly resumed row is eligible.
pub fn rehibernate_claim(
    conn: &Connection,
    session_id: &str,
    reason: &str,
    now_ms: i64,
) -> Result<bool, String> {
    let (owner_pid, owner_started_s) = current_owner();
    conn.execute(
        "UPDATE harness_turn_claims
            SET status = ?2, hibernated_at_ms = ?3, hibernation_json = ?4,
                updated_at_ms = ?3
          WHERE session_id = ?1 AND status = ?5
            AND owner_pid = ?6 AND owner_started_s = ?7",
        params![
            session_id,
            STATUS_HIBERNATED,
            now_ms,
            serde_json::json!({ "resume_failed": reason }).to_string(),
            STATUS_RUNNING,
            owner_pid as i64,
            owner_started_s as i64
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("re-hibernate turn claim {session_id}: {e}"))
}

/// Explicit cancellation of a hibernated run: the claim becomes terminal
/// `stopped`, so recovery and resume both refuse it.
pub fn cancel_hibernated_claim(
    conn: &Connection,
    session_id: &str,
    now_ms: i64,
) -> Result<bool, String> {
    conn.execute(
        "UPDATE harness_turn_claims
            SET status = ?2, updated_at_ms = ?3
          WHERE session_id = ?1 AND status = ?4",
        params![session_id, STATUS_STOPPED, now_ms, STATUS_HIBERNATED],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("cancel hibernated claim {session_id}: {e}"))
}

// ── Operation journal ───────────────────────────────────────────────────────
//
// Before a state-changing side effect the intent is persisted with an
// OperationId, the expected preconditions, the turn claim's fencing token and
// (optionally) a reference to an existing workspace checkpoint. After a crash
// the row is reconciled by inspecting the workspace/result: applied and
// not-applied are recorded, unknown is retried within a bound and then
// suspended for review. Nothing here re-executes an effect.

pub const OP_INTENT: &str = "intent";
pub const OP_IN_FLIGHT: &str = "in_flight";
pub const OP_UNCERTAIN: &str = "uncertain";
pub const OP_APPLIED: &str = "applied";
pub const OP_NOT_APPLIED: &str = "not_applied";
pub const OP_FAILED: &str = "failed";
pub const OP_SUSPENDED: &str = "suspended";
pub const OP_CANCELLED: &str = "cancelled";

/// The side effect an operation performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    FileWrite,
    ShellCommand,
    Patch,
    Remote,
}

impl OperationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FileWrite => "file_write",
            Self::ShellCommand => "shell_command",
            Self::Patch => "patch",
            Self::Remote => "remote",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "file_write" => Some(Self::FileWrite),
            "shell_command" => Some(Self::ShellCommand),
            "patch" => Some(Self::Patch),
            "remote" => Some(Self::Remote),
            _ => None,
        }
    }
}

/// A fresh operation intent.
#[derive(Debug, Clone)]
pub struct NewOperation {
    pub operation_id: String,
    pub project_dir: String,
    pub session_id: String,
    pub thread_id: Option<String>,
    pub kind: OperationKind,
    pub target: Option<String>,
    pub intent: serde_json::Value,
    pub preconditions: serde_json::Value,
    pub max_attempts: u32,
    pub checkpoint_id: Option<String>,
}

impl NewOperation {
    pub fn new(
        project_dir: impl Into<String>,
        session_id: impl Into<String>,
        kind: OperationKind,
        target: Option<String>,
        intent: serde_json::Value,
        preconditions: serde_json::Value,
    ) -> Self {
        Self {
            operation_id: format!("op-{}", uuid::Uuid::new_v4()),
            project_dir: project_dir.into(),
            session_id: session_id.into(),
            thread_id: None,
            kind,
            target,
            intent,
            preconditions,
            max_attempts: 5,
            checkpoint_id: None,
        }
    }
}

/// One journal row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OperationRecord {
    pub operation_id: String,
    pub project_dir: String,
    pub session_id: String,
    pub thread_id: Option<String>,
    pub kind: String,
    pub target: Option<String>,
    pub intent: serde_json::Value,
    pub preconditions: serde_json::Value,
    pub status: String,
    pub fencing_token: u64,
    pub owner_pid: Option<u32>,
    pub owner_started_s: u64,
    pub attempts: u32,
    pub max_attempts: u32,
    pub reconcile_attempts: u32,
    pub checkpoint_id: Option<String>,
    pub reconciliation: Option<serde_json::Value>,
    pub result: Option<serde_json::Value>,
    pub last_error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub settled_at_ms: Option<i64>,
}

impl OperationRecord {
    /// Terminal statuses that can never execute again.
    pub fn is_terminal(&self) -> bool {
        matches!(self.status.as_str(), OP_APPLIED | OP_FAILED | OP_CANCELLED)
    }

    pub fn needs_review(&self) -> bool {
        self.status == OP_SUSPENDED
    }

    /// Statuses that still hold a checkpoint reference.
    pub fn holds_checkpoint(&self) -> bool {
        matches!(
            self.status.as_str(),
            OP_INTENT | OP_IN_FLIGHT | OP_UNCERTAIN | OP_NOT_APPLIED | OP_SUSPENDED
        )
    }
}

const OPERATION_COLUMNS: &str = "operation_id, project_dir, session_id, thread_id, kind, \
                                  target, intent_json, preconditions_json, status, \
                                  fencing_token, owner_pid, owner_started_s, attempts, \
                                  max_attempts, reconcile_attempts, checkpoint_id, \
                                  reconciliation_json, result_json, last_error, \
                                  created_at_ms, updated_at_ms, settled_at_ms";

fn json_column(value: Option<String>) -> serde_json::Value {
    value
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .unwrap_or(serde_json::Value::Null)
}

fn row_to_operation(row: &rusqlite::Row<'_>) -> rusqlite::Result<OperationRecord> {
    let intent_json: String = row.get(6)?;
    let preconditions_json: String = row.get(7)?;
    Ok(OperationRecord {
        operation_id: row.get(0)?,
        project_dir: row.get(1)?,
        session_id: row.get(2)?,
        thread_id: row.get(3)?,
        kind: row.get(4)?,
        target: row.get(5)?,
        intent: serde_json::from_str(&intent_json).unwrap_or(serde_json::Value::Null),
        preconditions: serde_json::from_str(&preconditions_json).unwrap_or(serde_json::Value::Null),
        status: row.get(8)?,
        fencing_token: row.get::<_, i64>(9)? as u64,
        owner_pid: row.get::<_, Option<i64>>(10)?.map(|pid| pid as u32),
        owner_started_s: row.get::<_, i64>(11)? as u64,
        attempts: row.get::<_, i64>(12)? as u32,
        max_attempts: row.get::<_, i64>(13)? as u32,
        reconcile_attempts: row.get::<_, i64>(14)? as u32,
        checkpoint_id: row.get(15)?,
        reconciliation: json_column(row.get(16)?).into_option(),
        result: json_column(row.get(17)?).into_option(),
        last_error: row.get(18)?,
        created_at_ms: row.get(19)?,
        updated_at_ms: row.get(20)?,
        settled_at_ms: row.get(21)?,
    })
}

trait JsonOption {
    fn into_option(self) -> Option<serde_json::Value>;
}

impl JsonOption for serde_json::Value {
    fn into_option(self) -> Option<serde_json::Value> {
        if self.is_null() {
            None
        } else {
            Some(self)
        }
    }
}

/// The fencing token of a session's claim, whatever its status.
pub fn claim_fencing_token(conn: &Connection, session_id: &str) -> Result<Option<u64>, String> {
    conn.query_row(
        "SELECT fencing_token FROM harness_turn_claims WHERE session_id = ?1",
        [session_id],
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .map(|value| value.map(|fence| fence as u64))
    .map_err(|e| format!("read claim fencing token for {session_id}: {e}"))
}

/// The fencing token only while the claim is active (running/recovering). A
/// hibernated, settled or stopped claim has no authority to commit effects.
pub fn active_claim_fencing_token(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<u64>, String> {
    conn.query_row(
        "SELECT fencing_token FROM harness_turn_claims
          WHERE session_id = ?1 AND status IN (?2, ?3)",
        params![session_id, STATUS_RUNNING, STATUS_RECOVERING],
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .map(|value| value.map(|fence| fence as u64))
    .map_err(|e| format!("read active claim fencing token for {session_id}: {e}"))
}

fn load_operation(
    conn: &Connection,
    operation_id: &str,
) -> Result<Option<OperationRecord>, String> {
    conn.query_row(
        &format!("SELECT {OPERATION_COLUMNS} FROM harness_operations WHERE operation_id = ?1"),
        [operation_id],
        row_to_operation,
    )
    .optional()
    .map_err(|e| format!("read operation {operation_id}: {e}"))
}

/// Persist an operation intent before its side effect runs.
///
/// Idempotent by `operation_id`: a second call returns the original row without
/// resetting its status, attempts or result. That is what makes a retried tool
/// call observe "already applied" instead of executing twice.
pub fn begin_operation(
    conn: &mut Connection,
    new: &NewOperation,
    now_ms: i64,
) -> Result<OperationRecord, String> {
    if new.operation_id.trim().is_empty()
        || new.project_dir.trim().is_empty()
        || new.session_id.trim().is_empty()
    {
        return Err("an operation needs an id, a project directory and a session id".to_string());
    }
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("begin operation journal: {e}"))?;
    if let Some(existing) = load_operation(&tx, &new.operation_id)? {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(existing);
    }
    let fencing_token = claim_fencing_token(&tx, &new.session_id)?.unwrap_or(0);
    let (owner_pid, owner_started_s) = current_owner();
    let intent_json = serde_json::to_string(&new.intent)
        .map_err(|e| format!("serialize operation intent: {e}"))?;
    let preconditions_json = serde_json::to_string(&new.preconditions)
        .map_err(|e| format!("serialize operation preconditions: {e}"))?;
    tx.execute(
        "INSERT INTO harness_operations
           (operation_id, project_dir, session_id, thread_id, kind, target,
            intent_json, preconditions_json, status, fencing_token, owner_pid,
            owner_started_s, attempts, max_attempts, reconcile_attempts,
            checkpoint_id, reconciliation_json, result_json, last_error,
            created_at_ms, updated_at_ms, settled_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, ?13, 0,
                 ?14, NULL, NULL, NULL, ?15, ?15, NULL)",
        params![
            new.operation_id,
            new.project_dir,
            new.session_id,
            new.thread_id,
            new.kind.as_str(),
            new.target,
            intent_json,
            preconditions_json,
            OP_INTENT,
            fencing_token as i64,
            owner_pid as i64,
            owner_started_s as i64,
            new.max_attempts.max(1) as i64,
            new.checkpoint_id,
            now_ms
        ],
    )
    .map_err(|e| format!("write operation intent {}: {e}", new.operation_id))?;
    let record = load_operation(&tx, &new.operation_id)?
        .ok_or_else(|| "operation row vanished after insert".to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(record)
}

/// The fence guard embedded in every commit: the presented token must be the
/// operation's token *and* the claim's current token, checked in the same
/// statement so a recovery cannot bump the claim between check and write.
const OPERATION_FENCE_GUARD: &str = "AND (harness_operations.fencing_token = 0 OR EXISTS(
        SELECT 1 FROM harness_turn_claims c
         WHERE c.session_id = harness_operations.session_id
           AND c.fencing_token = harness_operations.fencing_token
           AND c.status IN ('running', 'recovering')))";

/// Take an operation intent for execution. Returns false for a stale owner, an
/// already settled operation, or an operation over its retry bound.
pub fn claim_operation(
    conn: &Connection,
    operation_id: &str,
    presented_fence: u64,
    now_ms: i64,
) -> Result<bool, String> {
    let (owner_pid, owner_started_s) = current_owner();
    let sql = format!(
        "UPDATE harness_operations
            SET status = ?2, attempts = attempts + 1, owner_pid = ?3,
                owner_started_s = ?4, updated_at_ms = ?5, last_error = NULL
          WHERE operation_id = ?1 AND status IN (?6, ?7) AND fencing_token = ?8
            AND attempts < max_attempts
            {OPERATION_FENCE_GUARD}"
    );
    conn.execute(
        &sql,
        params![
            operation_id,
            OP_IN_FLIGHT,
            owner_pid as i64,
            owner_started_s as i64,
            now_ms,
            OP_INTENT,
            OP_NOT_APPLIED,
            presented_fence as i64
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("claim operation {operation_id}: {e}"))
}

/// Record that the side effect completed. Only the current owner can commit: a
/// stale worker's fence no longer matches the claim and the update is a no-op.
pub fn commit_operation(
    conn: &Connection,
    operation_id: &str,
    presented_fence: u64,
    result: Option<&serde_json::Value>,
    now_ms: i64,
) -> Result<bool, String> {
    let result_json = result
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| format!("serialize operation result: {e}"))?;
    let sql = format!(
        "UPDATE harness_operations
            SET status = ?2, result_json = ?3, updated_at_ms = ?4, settled_at_ms = ?4
          WHERE operation_id = ?1 AND status = ?5 AND fencing_token = ?6
            {OPERATION_FENCE_GUARD}"
    );
    conn.execute(
        &sql,
        params![
            operation_id,
            OP_APPLIED,
            result_json,
            now_ms,
            OP_IN_FLIGHT,
            presented_fence as i64
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("commit operation {operation_id}: {e}"))
}

/// The effect ran but its outcome is unknown (crash, timeout, ambiguous shell
/// exit, dropped remote connection). It is never retried until reconciled.
pub fn mark_operation_uncertain(
    conn: &Connection,
    operation_id: &str,
    presented_fence: u64,
    error: &str,
    now_ms: i64,
) -> Result<bool, String> {
    let sql = format!(
        "UPDATE harness_operations
            SET status = ?2, last_error = ?3, updated_at_ms = ?4
          WHERE operation_id = ?1 AND status = ?5 AND fencing_token = ?6
            {OPERATION_FENCE_GUARD}"
    );
    conn.execute(
        &sql,
        params![
            operation_id,
            OP_UNCERTAIN,
            error,
            now_ms,
            OP_IN_FLIGHT,
            presented_fence as i64
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("mark operation {operation_id} uncertain: {e}"))
}

/// Startup sweep: an `in_flight` row whose owner process is gone is uncertain by
/// definition (the process may have died between the side effect and the
/// commit). Rows owned by a live process are left alone.
pub fn mark_inflight_uncertain_after_restart(
    conn: &Connection,
    project_dir: &str,
    now_ms: i64,
    is_alive: impl Fn(u32, u64) -> bool,
) -> Result<usize, String> {
    let mut stmt = conn
        .prepare(
            "SELECT operation_id, owner_pid, owner_started_s, updated_at_ms
               FROM harness_operations
              WHERE project_dir = ?1 AND status = ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![project_dir, OP_IN_FLIGHT], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut pending: Vec<(String, Option<i64>, i64, i64)> = Vec::new();
    for row in rows {
        pending.push(row.map_err(|e| e.to_string())?);
    }
    drop(stmt);
    let mut changed_total = 0usize;
    for (operation_id, owner_pid, owner_started_s, updated_at_ms) in pending {
        if owner_pid.is_some_and(|pid| is_alive(pid as u32, owner_started_s as u64)) {
            continue;
        }
        let changed = conn
            .execute(
                "UPDATE harness_operations
                    SET status = ?2,
                        last_error = COALESCE(last_error, 'process restarted before commit'),
                        updated_at_ms = ?3
                  WHERE operation_id = ?1 AND status = ?4 AND updated_at_ms = ?5",
                params![
                    operation_id,
                    OP_UNCERTAIN,
                    now_ms,
                    OP_IN_FLIGHT,
                    updated_at_ms
                ],
            )
            .map_err(|e| format!("mark operation {operation_id} uncertain: {e}"))?;
        changed_total += changed;
    }
    Ok(changed_total)
}

/// What inspecting the workspace/result said about an uncertain operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileVerdict {
    /// The effect is present (file content/hash, command marker, remote result).
    Applied { evidence: String },
    /// The effect is provably absent.
    NotApplied { evidence: String },
    /// The inspection could not decide.
    Unknown { evidence: String },
}

/// The recorded outcome of one reconciliation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileOutcome {
    pub operation_id: String,
    pub status: String,
    pub verdict: String,
    pub attempts: u32,
    pub suspended: bool,
    pub evidence: String,
}

/// Reconcile one uncertain operation by inspecting the workspace.
///
/// The inspector runs before the write and outside any transaction. Its verdict
/// is recorded with a compare-and-set on the row version, so a concurrent
/// resume cannot overwrite a newer state. This function never executes the
/// operation: `NotApplied` only makes it retryable, and after the attempt bound
/// (or too many undecidable inspections) it is suspended for review.
pub fn reconcile_operation(
    conn: &Connection,
    operation_id: &str,
    mut inspector: impl FnMut(&OperationRecord) -> ReconcileVerdict,
    now_ms: i64,
) -> Result<ReconcileOutcome, String> {
    let record = load_operation(conn, operation_id)?
        .ok_or_else(|| format!("operation {operation_id} does not exist"))?;
    match record.status.as_str() {
        OP_APPLIED => {
            return Ok(ReconcileOutcome {
                operation_id: record.operation_id,
                status: OP_APPLIED.to_string(),
                verdict: "applied".to_string(),
                attempts: record.attempts,
                suspended: false,
                evidence: "already applied".to_string(),
            })
        }
        OP_SUSPENDED => {
            return Ok(ReconcileOutcome {
                operation_id: record.operation_id,
                status: OP_SUSPENDED.to_string(),
                verdict: "suspended".to_string(),
                attempts: record.attempts,
                suspended: true,
                evidence: "already suspended for review".to_string(),
            })
        }
        OP_UNCERTAIN => {}
        other => {
            return Err(format!(
                "operation {operation_id} is '{other}', not uncertain; refusing to reconcile it blindly"
            ))
        }
    }
    let verdict = inspector(&record);
    let (next_status, verdict_name, evidence, suspended) = match verdict {
        ReconcileVerdict::Applied { evidence } => (OP_APPLIED, "applied", evidence, false),
        ReconcileVerdict::NotApplied { evidence } => {
            if record.attempts >= record.max_attempts {
                (OP_SUSPENDED, "not_applied", evidence, true)
            } else {
                (OP_NOT_APPLIED, "not_applied", evidence, false)
            }
        }
        ReconcileVerdict::Unknown { evidence } => {
            if record.reconcile_attempts.saturating_add(1) >= record.max_attempts {
                (OP_SUSPENDED, "unknown", evidence, true)
            } else {
                (OP_UNCERTAIN, "unknown", evidence, false)
            }
        }
    };
    let reconciliation = serde_json::json!({
        "verdict": verdict_name,
        "evidence": evidence,
        "at_ms": now_ms,
    });
    let changed = conn
        .execute(
            "UPDATE harness_operations
                SET status = ?2, reconciliation_json = ?3,
                    reconcile_attempts = reconcile_attempts + 1,
                    updated_at_ms = ?4, settled_at_ms = ?5
              WHERE operation_id = ?1 AND status = ?6 AND updated_at_ms = ?7",
            params![
                operation_id,
                next_status,
                reconciliation.to_string(),
                now_ms,
                if next_status == OP_APPLIED || next_status == OP_SUSPENDED {
                    Some(now_ms)
                } else {
                    None
                },
                OP_UNCERTAIN,
                record.updated_at_ms
            ],
        )
        .map_err(|e| format!("record reconciliation for {operation_id}: {e}"))?;
    if changed == 0 {
        return Err(format!(
            "operation {operation_id} changed while it was being reconciled; re-read it"
        ));
    }
    Ok(ReconcileOutcome {
        operation_id: record.operation_id,
        status: next_status.to_string(),
        verdict: verdict_name.to_string(),
        attempts: record.attempts,
        suspended,
        evidence,
    })
}

/// Reconcile every uncertain operation of one project (bounded). Used on
/// restart. One project's rows are independent, so a single failure aborts the
/// pass with the first error instead of silently skipping.
pub fn reconcile_operations(
    conn: &Connection,
    project_dir: &str,
    limit: usize,
    mut inspector: impl FnMut(&OperationRecord) -> ReconcileVerdict,
    now_ms: i64,
) -> Result<Vec<ReconcileOutcome>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT operation_id FROM harness_operations
              WHERE project_dir = ?1 AND status = ?2
              ORDER BY updated_at_ms ASC LIMIT ?3",
        )
        .map_err(|e| e.to_string())?;
    let ids: Vec<String> = stmt
        .query_map(params![project_dir, OP_UNCERTAIN, limit as i64], |row| {
            row.get(0)
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    let mut outcomes = Vec::new();
    for id in ids {
        outcomes.push(reconcile_operation(conn, &id, &mut inspector, now_ms)?);
    }
    Ok(outcomes)
}

/// Every operation of one session, newest first (UI/review).
pub fn operations_for_session(
    conn: &Connection,
    session_id: &str,
    limit: usize,
) -> Result<Vec<OperationRecord>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {OPERATION_COLUMNS} FROM harness_operations
              WHERE session_id = ?1 ORDER BY created_at_ms DESC LIMIT ?2"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![session_id, limit as i64], row_to_operation)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Whether a checkpoint is still referenced by an active or suspended run.
///
/// Checkpoint rows are references (git refs), not copies, so deleting one that
/// a hibernated run or an unsettled operation still needs would strand the
/// recovery. Callers must refuse the delete instead of cleaning it up.
pub fn checkpoint_required_by_durable_run(
    conn: &Connection,
    checkpoint_id: &str,
) -> Result<bool, String> {
    let owned: i64 = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM harness_thread_ownership
                 WHERE checkpoint_id = ?1 AND state IN (?2, ?3)
             )",
            params![checkpoint_id, HIBERNATION_SUSPENDED, HIBERNATION_RESUMING],
            |row| row.get(0),
        )
        .map_err(|e| format!("read checkpoint ownership: {e}"))?;
    if owned == 1 {
        return Ok(true);
    }
    let operation: i64 = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM harness_operations
                 WHERE checkpoint_id = ?1
                   AND status IN (?2, ?3, ?4, ?5, ?6)
             )",
            params![
                checkpoint_id,
                OP_INTENT,
                OP_IN_FLIGHT,
                OP_UNCERTAIN,
                OP_NOT_APPLIED,
                OP_SUSPENDED
            ],
            |row| row.get(0),
        )
        .map_err(|e| format!("read checkpoint operation refs: {e}"))?;
    Ok(operation == 1)
}

/// Keep the journal bounded: terminal rows older than `before_ms` are removed.
pub fn prune_operations(conn: &Connection, before_ms: i64) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM harness_operations
          WHERE status IN (?1, ?2, ?3) AND updated_at_ms < ?4",
        params![OP_APPLIED, OP_FAILED, OP_CANCELLED, before_ms],
    )
    .map_err(|e| format!("prune operation journal: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory sqlite");
        ensure_schema(&conn).expect("create harness_turn_claims");
        conn
    }

    fn sample_claim(session_id: &str, stage: &str) -> TurnClaim {
        TurnClaim {
            session_id: session_id.to_string(),
            thread_id: Some("thread-1".to_string()),
            dir: "C:/work/project".to_string(),
            prompt: "Add a durable claim".to_string(),
            history_json: serialize_history(&[], "Add a durable claim").unwrap(),
            provider: Some("deepseek".to_string()),
            model: Some("deepseek-v4.1-flash".to_string()),
            mode: Some("build".to_string()),
            worktree: None,
            remote_server_id: None,
            owner_pid: None,
            owner_started_s: 0,
            turns_used: 0,
            total_tokens: 0,
            stage: stage.to_string(),
            status: STATUS_RUNNING.to_string(),
            fencing_token: 0,
            hibernated_at_ms: None,
            hibernation_json: None,
            started_at_ms: 1_000,
            updated_at_ms: 1_000,
        }
    }

    fn owned(mut claim: TurnClaim, pid: u32, started_s: u64) -> TurnClaim {
        claim.owner_pid = Some(pid);
        claim.owner_started_s = started_s;
        claim
    }

    #[test]
    fn begin_mark_settle_round_trip() {
        let conn = conn();
        let claim = sample_claim("s1", STAGE_TOOLS);
        begin_claim(&conn, &claim).unwrap();

        let stored = load_claim(&conn, "s1").unwrap().expect("claim exists");
        assert_eq!(stored.stage, STAGE_PROVIDER, "begin forces provider stage");
        assert_eq!(stored.status, STATUS_RUNNING);
        assert_eq!(stored.turns_used, 0);
        assert_eq!(stored.thread_id.as_deref(), Some("thread-1"));

        assert!(mark_stage(&conn, "s1", STAGE_TOOLS, 3, 1_234).unwrap());
        let stored = load_claim(&conn, "s1").unwrap().unwrap();
        assert_eq!(stored.stage, STAGE_TOOLS);
        assert_eq!(stored.turns_used, 3);
        assert_eq!(stored.total_tokens, 1_234);
        assert!(stored.updated_at_ms >= claim.updated_at_ms);

        assert!(settle(&conn, "s1", STATUS_SETTLED).unwrap());
        let stored = load_claim(&conn, "s1").unwrap().unwrap();
        assert_eq!(stored.status, STATUS_SETTLED);
        assert_eq!(
            stored.history_json, claim.history_json,
            "settling keeps the transcript for inspection"
        );

        // Settling twice is a no-op, not a second transition.
        assert!(!settle(&conn, "s1", STATUS_REVIEW).unwrap());
        assert!(settle(&conn, "missing", STATUS_SETTLED).is_ok());
        assert!(settle(&conn, "s1", "failed").is_err());
    }

    #[test]
    fn running_claims_filters_settled() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("live", STAGE_PROVIDER)).unwrap();
        begin_claim(&conn, &sample_claim("done", STAGE_PROVIDER)).unwrap();
        settle(&conn, "done", STATUS_REVIEW).unwrap();

        let running = running_claims(&conn).unwrap();
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].session_id, "live");

        assert!(history(&conn, "live").unwrap().is_some());
        assert!(history(&conn, "missing").unwrap().is_none());
    }

    #[test]
    fn stale_provider_is_resumable_tools_is_interrupted() {
        let now = 1_000_000;
        let stale = now - STALE_CLAIM_MS - 1;
        let mut provider = sample_claim("provider", STAGE_PROVIDER);
        provider.updated_at_ms = stale;
        let mut tools = sample_claim("tools", STAGE_TOOLS);
        tools.updated_at_ms = stale;
        let mut fresh = sample_claim("fresh", STAGE_PROVIDER);
        fresh.updated_at_ms = now; // just written, session may be registering
        let mut live = sample_claim("live", STAGE_PROVIDER);
        live.updated_at_ms = stale; // stale heartbeat but the process owns it
        let mut settled = sample_claim("settled", STAGE_PROVIDER);
        settled.updated_at_ms = stale;
        settled.status = STATUS_SETTLED.to_string();

        let mut live_sessions = HashSet::new();
        live_sessions.insert("live".to_string());

        let decisions = plan_recovery(
            &[provider, tools, fresh, live, settled],
            now,
            &live_sessions,
            STALE_CLAIM_MS,
            7,
            700,
            |_, _| false,
        );

        // provider + tools are eligible; fresh is deferred by the grace window
        // and the live session is never touched.
        assert_eq!(
            decisions.len(),
            3,
            "stale provider + tools + fresh deferral"
        );
        let provider_decision = decisions
            .iter()
            .find(|d| d.claim.session_id == "provider")
            .expect("provider decision");
        assert_eq!(provider_decision.action, RecoveryAction::Resume);
        let tools_decision = decisions
            .iter()
            .find(|d| d.claim.session_id == "tools")
            .expect("tools decision");
        assert_eq!(tools_decision.action, RecoveryAction::Interrupt);
        assert!(tools_decision.reason.contains("tools"));
        let fresh_decision = decisions
            .iter()
            .find(|d| d.claim.session_id == "fresh")
            .expect("fresh deferral");
        assert_eq!(fresh_decision.action, RecoveryAction::Defer);
    }

    #[test]
    fn dead_owner_is_recovered_on_quick_restart_without_waiting() {
        let now = 1_000_000;
        // Written one second before this launch: the old 10s grace would have
        // skipped it, which is exactly why a quick restart never recovered.
        let mut claim = owned(sample_claim("quick", STAGE_PROVIDER), 4242, 900);
        claim.updated_at_ms = now - 1_000;

        let decisions = plan_recovery(
            &[claim],
            now,
            &HashSet::new(),
            STALE_CLAIM_MS,
            7,
            700,
            |_, _| false, // the recorded owner process is gone
        );
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].action, RecoveryAction::Resume);
        assert!(
            decisions[0].claim.updated_at_ms >= now - 2_000,
            "the claim is recent; it must not be the grace window that allowed recovery"
        );
    }

    #[test]
    fn live_second_launch_never_steals_an_owned_claim() {
        let now = 1_000_000;
        // A long provider call has not touched the row for minutes, but the
        // owning process is alive: a second launch must leave it alone.
        let mut claim = owned(sample_claim("long", STAGE_PROVIDER), 4242, 900);
        claim.updated_at_ms = now - 600_000;

        let decisions = plan_recovery(
            &[claim],
            now,
            &HashSet::new(),
            STALE_CLAIM_MS,
            7,
            700,
            |pid, started| pid == 4242 && started == 900,
        );
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].action, RecoveryAction::Defer);
    }

    #[test]
    fn a_reused_pid_is_only_trusted_for_the_same_process_generation() {
        // Same pid as the current process but a different start time: the OS
        // reused a dead process's pid. It must not be mistaken for us.
        let claim = owned(sample_claim("reused", STAGE_PROVIDER), 7, 1);
        let state = owner_state(&claim, 7, 700, |pid, started| pid == 7 && started == 1);
        assert_eq!(state, OwnerState::OtherAlive);
        let state = owner_state(&claim, 7, 700, |_, _| false);
        assert_eq!(state, OwnerState::Dead);
    }

    #[test]
    fn begin_claim_records_the_writing_process_as_owner() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("owned", STAGE_PROVIDER)).unwrap();
        let (pid, started_s) = current_owner();
        let stored = load_claim(&conn, "owned").unwrap().unwrap();
        assert_eq!(stored.owner_pid, Some(pid));
        assert_eq!(stored.owner_started_s, started_s);
        let state = owner_state(&stored, pid, started_s, |_, _| false);
        assert_eq!(state, OwnerState::SelfProcess);
    }

    #[test]
    fn the_explicit_remote_target_survives_the_claim_round_trip() {
        let conn = conn();
        let mut claim = sample_claim("remote", STAGE_PROVIDER);
        claim.remote_server_id = Some("srv-7".to_string());
        begin_claim(&conn, &claim).unwrap();
        let stored = load_claim(&conn, "remote").unwrap().unwrap();
        assert_eq!(
            stored.remote_server_id.as_deref(),
            Some("srv-7"),
            "recovery must be able to keep an explicit SSH target"
        );
    }

    #[test]
    fn explicit_stop_is_terminal_and_never_offered_for_resume() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("stopped", STAGE_PROVIDER)).unwrap();
        assert!(settle(&conn, "stopped", STATUS_STOPPED).unwrap());

        let stored = load_claim(&conn, "stopped").unwrap().unwrap();
        assert_eq!(stored.status, STATUS_STOPPED);
        assert!(
            active_claims(&conn).unwrap().is_empty(),
            "a stopped run is not an active claim"
        );
        assert!(
            resumable_review_claims(&conn, 20).unwrap().is_empty(),
            "a stopped run is not offered as a resumable interruption"
        );
        // A stopped row is terminal: a later settle/recover CAS must not revive it.
        assert!(
            try_reserve(&conn, "stopped", STATUS_STOPPED, stored.updated_at_ms).is_err(),
            "a stopped claim cannot be reserved"
        );
        assert!(!settle(&conn, "stopped", STATUS_REVIEW).unwrap());
    }

    #[test]
    fn legacy_interrupted_is_viewable_but_never_resumed() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("legacy", STAGE_TOOLS)).unwrap();
        // Exactly what an older release wrote: status interrupted, no proof of
        // whether the user pressed Stop.
        conn.execute(
            "UPDATE harness_turn_claims SET status = ?1 WHERE session_id = ?2",
            params![STATUS_INTERRUPTED, "legacy"],
        )
        .unwrap();

        let legacy = load_claim(&conn, "legacy").unwrap().expect("row is kept");
        assert_eq!(legacy.status, STATUS_INTERRUPTED);
        let history: Vec<serde_json::Value> =
            serde_json::from_str(&legacy.history_json).expect("transcript is viewable");
        assert!(!history.is_empty(), "the legacy transcript is preserved");

        assert!(
            active_claims(&conn).unwrap().is_empty(),
            "legacy rows are not active recovery candidates"
        );
        assert!(
            resumable_review_claims(&conn, 20).unwrap().is_empty(),
            "legacy rows must not be offered"
        );
        assert!(
            plan_recovery(
                std::slice::from_ref(&legacy),
                2_000_000,
                &HashSet::new(),
                STALE_CLAIM_MS,
                7,
                700,
                |_, _| false,
            )
            .is_empty(),
            "auto recovery must ignore legacy interrupted rows"
        );
        assert!(
            try_reserve(&conn, "legacy", STATUS_INTERRUPTED, legacy.updated_at_ms).is_err(),
            "manual resume must refuse legacy interrupted rows"
        );
        assert!(
            !settle(&conn, "legacy", STATUS_REVIEW).unwrap(),
            "no transition revives a legacy row"
        );

        // Proven current recovery/error paths remain offered.
        begin_claim(&conn, &sample_claim("proven", STAGE_TOOLS)).unwrap();
        settle(&conn, "proven", STATUS_REVIEW).unwrap();
        let offered = resumable_review_claims(&conn, 20).unwrap();
        assert_eq!(offered.len(), 1);
        assert_eq!(offered[0].session_id, "proven");
    }

    #[test]
    fn legacy_rows_are_still_pruned_on_the_normal_schedule() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("legacy-old", STAGE_TOOLS)).unwrap();
        conn.execute(
            "UPDATE harness_turn_claims SET status = ?1, updated_at_ms = 1 WHERE session_id = ?2",
            params![STATUS_INTERRUPTED, "legacy-old"],
        )
        .unwrap();
        assert_eq!(prune_settled(&conn, 1_000).unwrap(), 1);
        assert!(load_claim(&conn, "legacy-old").unwrap().is_none());
    }

    #[test]
    fn a_dead_owner_left_in_recovering_is_retryable() {
        let now = 1_000_000;
        let mut claim = owned(sample_claim("recovering", STAGE_PROVIDER), 4242, 900);
        claim.status = STATUS_RECOVERING.to_string();
        claim.updated_at_ms = now - 500;

        let decisions = plan_recovery(
            &[claim],
            now,
            &HashSet::new(),
            STALE_CLAIM_MS,
            7,
            700,
            |_, _| false, // the process that reserved it is gone
        );
        assert_eq!(decisions.len(), 1);
        assert_eq!(
            decisions[0].action,
            RecoveryAction::Resume,
            "a crash between reserve and start must not strand the checkpoint"
        );
    }

    #[test]
    fn a_recovery_reserved_by_this_process_is_never_started_twice() {
        let now = 1_000_000;
        let (pid, started_s) = current_owner();
        let mut claim = owned(sample_claim("mine", STAGE_PROVIDER), pid, started_s);
        claim.status = STATUS_RECOVERING.to_string();
        // Even a very slow start must not be re-reserved by another scan in the
        // same process.
        claim.updated_at_ms = now - 3_600_000;

        let decisions = plan_recovery(
            &[claim],
            now,
            &HashSet::new(),
            STALE_CLAIM_MS,
            pid,
            started_s,
            |_, _| true,
        );
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].action, RecoveryAction::Defer);
    }

    #[test]
    fn manual_resume_reservation_has_exactly_one_winner_and_is_retryable() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("manual", STAGE_TOOLS)).unwrap();
        settle(&conn, "manual", STATUS_REVIEW).unwrap();
        let read = load_claim(&conn, "manual").unwrap().unwrap();
        assert_eq!(read.status, STATUS_REVIEW);

        // Two windows both read the same row. Only one reservation wins.
        assert!(try_reserve(&conn, "manual", STATUS_REVIEW, read.updated_at_ms).unwrap());
        assert!(
            !try_reserve(&conn, "manual", STATUS_REVIEW, read.updated_at_ms).unwrap(),
            "the second window must not start a duplicate run"
        );
        assert_eq!(
            load_claim(&conn, "manual").unwrap().unwrap().status,
            STATUS_RECOVERING
        );

        // A failed start releases the reservation, and the next attempt wins.
        assert!(release_reservation(&conn, "manual").unwrap());
        let restored = load_claim(&conn, "manual").unwrap().unwrap();
        assert_eq!(restored.status, STATUS_REVIEW);
        assert_eq!(
            resumable_review_claims(&conn, 20).unwrap().len(),
            1,
            "the failed start is still reachable after a restart"
        );
        assert!(try_reserve(&conn, "manual", STATUS_REVIEW, restored.updated_at_ms).unwrap());
    }

    #[test]
    fn a_release_never_overwrites_another_owners_reservation() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("foreign", STAGE_PROVIDER)).unwrap();
        // Simulate another process's reservation by changing the owner after
        // the current process wrote the row.
        conn.execute(
            "UPDATE harness_turn_claims SET status = ?1, owner_pid = ?2 WHERE session_id = ?3",
            params![STATUS_RECOVERING, 999_999_i64, "foreign"],
        )
        .unwrap();
        assert!(
            !release_reservation(&conn, "foreign").unwrap(),
            "this process must not release a reservation it does not own"
        );
        assert_eq!(
            load_claim(&conn, "foreign").unwrap().unwrap().status,
            STATUS_RECOVERING
        );
    }

    #[test]
    fn pruning_terminal_rows_never_deletes_an_active_recovery() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("keep", STAGE_PROVIDER)).unwrap();
        conn.execute(
            "UPDATE harness_turn_claims SET status = ?1, updated_at_ms = 1 WHERE session_id = ?2",
            params![STATUS_RECOVERING, "keep"],
        )
        .unwrap();
        begin_claim(&conn, &sample_claim("old", STAGE_PROVIDER)).unwrap();
        conn.execute(
            "UPDATE harness_turn_claims SET status = ?1, updated_at_ms = 1 WHERE session_id = ?2",
            params![STATUS_SETTLED, "old"],
        )
        .unwrap();

        assert_eq!(prune_settled(&conn, 1_000).unwrap(), 1);
        assert!(load_claim(&conn, "keep").unwrap().is_some());
        assert!(load_claim(&conn, "old").unwrap().is_none());
    }

    #[test]
    fn oversized_history_is_rejected() {
        let conn = conn();
        let mut claim = sample_claim("big", STAGE_PROVIDER);
        claim.history_json = "x".repeat(MAX_HISTORY_BYTES + 1);

        let err = begin_claim(&conn, &claim).expect_err("oversized history must fail");
        assert!(
            err.contains("4 MiB") && err.contains(&MAX_HISTORY_BYTES.to_string()),
            "error should name the limit: {err}"
        );
        assert!(load_claim(&conn, "big").unwrap().is_none());

        let history = vec![serde_json::json!({
            "role": "assistant",
            "content": "y".repeat(MAX_HISTORY_BYTES + 1),
        })];
        assert!(serialize_history(&history, "go").is_err());
    }

    #[test]
    fn history_appends_prompt_once() {
        let json = serialize_history(&[], "do the thing").unwrap();
        let messages: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["content"], "do the thing");

        let again = serialize_history(&messages, "do the thing").unwrap();
        let messages: Vec<serde_json::Value> = serde_json::from_str(&again).unwrap();
        assert_eq!(messages.len(), 1, "the opening prompt is not duplicated");

        // A later stage write ends with tool output, not the prompt. The prompt
        // is already in the transcript and must not be appended again.
        let mid_run = vec![
            serde_json::json!({ "role": "user", "content": "do the thing" }),
            serde_json::json!({ "role": "assistant", "content": "reading files" }),
            serde_json::json!({ "role": "tool", "content": "file contents" }),
        ];
        let json = serialize_history(&mid_run, "do the thing").unwrap();
        let messages: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[2]["role"], "tool");
    }

    #[test]
    fn an_empty_prompt_never_becomes_an_empty_user_message() {
        for prompt in ["", "   ", "\n\t"] {
            let json = serialize_history(&[], prompt).unwrap();
            let messages: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
            assert!(
                messages.is_empty(),
                "blank prompt {prompt:?} must not append a user turn: {messages:?}"
            );
        }
        // An existing transcript is preserved unchanged.
        let history = vec![serde_json::json!({ "role": "user", "content": "real task" })];
        let json = serialize_history(&history, "").unwrap();
        let messages: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
        assert_eq!(messages, history);
    }

    #[test]
    fn a_stage_refresh_keeps_the_first_transcript_and_never_regresses_stage() {
        let conn = conn();
        let mut claim = sample_claim("refresh", STAGE_PROVIDER);
        claim.history_json = serialize_history(&[], "original task").unwrap();
        begin_claim(&conn, &claim).unwrap();
        assert!(mark_stage(&conn, "refresh", STAGE_TOOLS, 1, 10).unwrap());

        // The next turn would carry a much larger history. A refresh must not
        // rewrite the stored resume point, and must not move tools -> provider.
        let mut next = claim.clone();
        // The real caller refreshes with the fence it read from the live row.
        next.fencing_token = load_claim(&conn, "refresh").unwrap().unwrap().fencing_token;
        next.stage = STAGE_PROVIDER.to_string();
        next.prompt = "a later prompt".to_string();
        next.turns_used = 2;
        next.total_tokens = 20;
        next.updated_at_ms = 2_000;
        next.history_json = serialize_history(
            &[serde_json::json!({ "role": "user", "content": "a later prompt" })],
            "a later prompt",
        )
        .unwrap();
        assert!(refresh_claim(&conn, &next).unwrap());

        let stored = load_claim(&conn, "refresh").unwrap().unwrap();
        assert_eq!(stored.history_json, claim.history_json);
        assert_eq!(stored.prompt, claim.prompt);
        assert_eq!(stored.stage, STAGE_TOOLS, "a refresh never regresses");
        assert_eq!(stored.turns_used, 2);
        assert_eq!(stored.total_tokens, 20);
        assert_eq!(stored.started_at_ms, claim.started_at_ms);

        // A settled row is not refreshed; the caller falls back to a full write.
        settle(&conn, "refresh", STATUS_SETTLED).unwrap();
        assert!(!refresh_claim(&conn, &next).unwrap());
    }

    // ── hibernation ─────────────────────────────────────────────────────────

    fn continuation(checkpoint: Option<&str>) -> HibernationContinuation {
        HibernationContinuation {
            mailbox_position: Some(MailboxPosition {
                agent_id: "thread:t1".into(),
                mailbox_id: "mbox-1".into(),
                fencing_token: 3,
            }),
            context_revision: Some("ctx-7".into()),
            budget: BudgetSnapshot {
                turns_used: 4,
                max_turns: Some(20),
                total_tokens: 900,
                token_budget: Some(100_000),
            },
            pending_operation_ids: vec!["op-1".into()],
            checkpoint_id: checkpoint.map(str::to_string),
            resume: serde_json::json!({ "prompt": "continue" }),
            followups: Vec::new(),
        }
    }

    fn hibernate(conn: &Connection, thread: &str, checkpoint: Option<&str>) -> HibernationRecord {
        hibernate_thread(
            conn,
            &HibernateRequest {
                project_dir: "/p",
                thread_id: thread,
                session_id: "s1",
                reason: Some("plan gate"),
                continuation: continuation(checkpoint),
            },
            1_000,
        )
        .unwrap()
    }

    #[test]
    fn a_hibernated_run_resumes_exactly_once() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        assert!(hibernate_claim(&conn, "s1", Some("{\"reason\":\"gate\"}"), 1_100).unwrap());
        assert_eq!(
            load_claim(&conn, "s1").unwrap().unwrap().status,
            STATUS_HIBERNATED
        );
        // A hibernated run is not an active recovery candidate, and pruning
        // terminal rows must never delete it.
        assert!(active_claims(&conn).unwrap().is_empty());
        assert_eq!(prune_settled(&conn, i64::MAX).unwrap(), 0);

        let parked = hibernate(&conn, "t1", Some("cp-1"));
        assert!(parked.blocks_new_primary_run());
        assert!(has_hibernated_threads(&conn, "/p").unwrap());
        assert!(hibernated_thread_ids(&conn, "/p").unwrap().contains("t1"));
        assert_eq!(
            hibernated_thread_owner(&conn, "/p", "t1")
                .unwrap()
                .unwrap()
                .continuation
                .checkpoint_id
                .as_deref(),
            Some("cp-1")
        );

        let first = reserve_hibernation_resume(&conn, "/p", "t1", parked.updated_at_ms, 2_000)
            .unwrap()
            .expect("one reserver");
        assert!(
            reserve_hibernation_resume(&conn, "/p", "t1", parked.updated_at_ms, 2_001)
                .unwrap()
                .is_none(),
            "a second window with the same read must lose"
        );
        assert!(
            hibernated_thread_owner(&conn, "/p", "t1")
                .unwrap()
                .is_some(),
            "resuming still owns the thread"
        );

        assert!(resume_hibernated_claim(&conn, "s1", 2_100).unwrap());
        let resumed_claim = load_claim(&conn, "s1").unwrap().unwrap();
        assert_eq!(resumed_claim.status, STATUS_RUNNING);
        assert!(
            resumed_claim.fencing_token > parked.fencing_token,
            "resume advances the claim fence"
        );

        assert!(
            complete_hibernation_resume(&conn, "/p", "t1", first.fencing_token, 2_200).unwrap()
        );
        assert!(
            hibernated_thread_owner(&conn, "/p", "t1")
                .unwrap()
                .is_none(),
            "a completed resume releases ownership"
        );
        assert!(!has_hibernated_threads(&conn, "/p").unwrap());
        assert!(
            reserve_hibernation_resume(&conn, "/p", "t1", first.updated_at_ms, 2_300)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_followup_waits_in_the_hibernated_thread_and_is_admitted_once() {
        let mut conn = conn();
        crate::agent::mailbox::ensure_schema(&conn).unwrap();
        hibernate(&conn, "t1", None);
        let input = FollowupInput {
            prompt: "keep going",
            idempotency_key: "followup:1",
            mailbox_kind: "hibernated_followup",
            payload: serde_json::json!({ "options": { "prompt": "keep going" } }),
        };
        let first = admit_followup(&mut conn, "/p", "t1", &input, 3_000).unwrap();
        let FollowupAdmission::Admitted {
            mailbox_id,
            was_new,
            ..
        } = first
        else {
            panic!("expected admission, got {first:?}");
        };
        assert!(was_new);
        let again = admit_followup(&mut conn, "/p", "t1", &input, 3_001).unwrap();
        assert!(
            matches!(again, FollowupAdmission::Admitted { was_new: false, .. }),
            "a retried admission is a no-op: {again:?}"
        );
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_mailboxes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1, "one transaction, one mailbox row");
        let record = load_hibernation(&conn, "/p", "t1").unwrap().unwrap();
        assert_eq!(record.continuation.followups.len(), 1);
        assert_eq!(
            record.continuation.followups[0].mailbox_id.as_deref(),
            Some(mailbox_id.as_str())
        );

        // Another thread is unaffected.
        assert_eq!(
            admit_followup(&mut conn, "/p", "t2", &input, 3_002).unwrap(),
            FollowupAdmission::NotHibernated
        );
        // Cancellation closes admission; a later follow-up starts normally.
        assert_eq!(
            cancel_hibernation(&conn, "/p", "t1", 3_100).unwrap(),
            HibernationCancelOutcome::Cancelled
        );
        assert_eq!(
            admit_followup(&mut conn, "/p", "t1", &input, 3_101).unwrap(),
            FollowupAdmission::Refused {
                state: HIBERNATION_CANCELLED.to_string()
            }
        );
    }

    #[test]
    fn cancellation_wins_over_suspension_but_not_over_an_inflight_resume() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        hibernate_claim(&conn, "s1", None, 1_100).unwrap();
        let parked = hibernate(&conn, "t1", None);
        let reserved = reserve_hibernation_resume(&conn, "/p", "t1", parked.updated_at_ms, 2_000)
            .unwrap()
            .unwrap();
        assert_eq!(
            cancel_hibernation(&conn, "/p", "t1", 2_100).unwrap(),
            HibernationCancelOutcome::ResumeInProgress,
            "a cancel must not silently kill a resume that is already starting"
        );
        assert!(release_hibernation_resume(
            &conn,
            "/p",
            "t1",
            reserved.fencing_token,
            "start failed",
            2_200
        )
        .unwrap());
        assert_eq!(
            cancel_hibernation(&conn, "/p", "t1", 2_300).unwrap(),
            HibernationCancelOutcome::Cancelled
        );
        assert!(cancel_hibernated_claim(&conn, "s1", 2_400).unwrap());
        assert_eq!(
            load_claim(&conn, "s1").unwrap().unwrap().status,
            STATUS_STOPPED,
            "an explicit cancellation is terminal"
        );
        assert!(reserve_hibernation_resume(&conn, "/p", "t1", 0, 2_500)
            .unwrap()
            .is_none());
        assert_eq!(
            cancel_hibernation(&conn, "/p", "t1", 2_600).unwrap(),
            HibernationCancelOutcome::AlreadyTerminal
        );
    }

    #[test]
    fn a_dead_resume_reservation_is_released_or_completed_from_evidence() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        hibernate_claim(&conn, "s1", None, 1_100).unwrap();
        let parked = hibernate(&conn, "t1", None);
        reserve_hibernation_resume(&conn, "/p", "t1", parked.updated_at_ms, 2_000)
            .unwrap()
            .unwrap();
        // The claim is still hibernated: nothing started, so release for retry.
        let report = recover_hibernations(&conn, "/p", 2_100, |_, _| false).unwrap();
        assert_eq!(report.released, 1);
        assert_eq!(
            load_hibernation(&conn, "/p", "t1").unwrap().unwrap().state,
            HIBERNATION_SUSPENDED
        );

        // Now the resume starts the claim and the process dies before completing.
        let parked = load_hibernation(&conn, "/p", "t1").unwrap().unwrap();
        reserve_hibernation_resume(&conn, "/p", "t1", parked.updated_at_ms, 2_200)
            .unwrap()
            .unwrap();
        resume_hibernated_claim(&conn, "s1", 2_300).unwrap();
        let report = recover_hibernations(&conn, "/p", 2_400, |_, _| false).unwrap();
        assert_eq!(report.completed, 1);
        assert_eq!(
            load_hibernation(&conn, "/p", "t1").unwrap().unwrap().state,
            HIBERNATION_RESUMED
        );

        // A reservation whose owner is alive is left alone.
        let parked = hibernate(&conn, "t2", None);
        reserve_hibernation_resume(&conn, "/p", "t2", parked.updated_at_ms, 2_500)
            .unwrap()
            .unwrap();
        let report = recover_hibernations(&conn, "/p", 2_600, |_, _| true).unwrap();
        assert_eq!(report, HibernationRecovery::default());
        assert_eq!(
            load_hibernation(&conn, "/p", "t2").unwrap().unwrap().state,
            HIBERNATION_RESUMING
        );
    }

    #[test]
    fn a_full_claim_write_advances_the_fence_and_never_overwrites_hibernation() {
        let conn = conn();
        let mut claim = sample_claim("s1", STAGE_PROVIDER);
        begin_claim(&conn, &claim).unwrap();
        assert_eq!(load_claim(&conn, "s1").unwrap().unwrap().fencing_token, 1);
        claim.updated_at_ms = 2_000;
        upsert_claim(&conn, &claim).unwrap();
        assert_eq!(
            load_claim(&conn, "s1").unwrap().unwrap().fencing_token,
            2,
            "a new owner generation advances the fence"
        );

        hibernate_claim(&conn, "s1", None, 2_100).unwrap();
        let error = upsert_claim(&conn, &claim).expect_err("hibernation is protected");
        assert!(error.contains("hibernated"), "{error}");
    }

    // ── operation journal ──────────────────────────────────────────────────

    fn operation(conn: &mut Connection, id: &str) -> OperationRecord {
        let mut new = NewOperation::new(
            "/p",
            "s1",
            OperationKind::FileWrite,
            Some("src/a.rs".into()),
            serde_json::json!({ "content": "after" }),
            serde_json::json!({ "exists": true, "sha256": "before" }),
        );
        new.operation_id = id.to_string();
        begin_operation(conn, &new, 1_000).unwrap()
    }

    #[test]
    fn an_applied_operation_is_never_reset_or_replayed() {
        let mut conn = conn();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        let fence = load_claim(&conn, "s1").unwrap().unwrap().fencing_token;
        let first = operation(&mut conn, "op-1");
        assert!(claim_operation(&conn, "op-1", fence, 1_100).unwrap());
        assert!(commit_operation(
            &conn,
            "op-1",
            fence,
            Some(&serde_json::json!({ "ok": true })),
            1_200
        )
        .unwrap());
        // A retried tool call sees the terminal row and cannot run again.
        let again = operation(&mut conn, "op-1");
        assert_eq!(again.status, OP_APPLIED);
        assert_eq!(again.attempts, first.attempts + 1);
        assert!(!claim_operation(&conn, "op-1", fence, 1_300).unwrap());
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM harness_operations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 1, "the OperationId is the identity of the effect");
    }

    #[test]
    fn a_stale_owner_cannot_commit_a_side_effect() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        let claim = load_claim(&conn, "s1").unwrap().unwrap();
        let fence = claim.fencing_token;
        let mut conn = conn;
        let op = operation(&mut conn, "op-1");
        assert_eq!(op.fencing_token, fence, "the intent records its generation");
        assert!(claim_operation(&conn, "op-1", fence, 1_100).unwrap());

        // A recovery takes the claim over and advances its fence.
        assert!(try_reserve(&conn, "s1", STATUS_RUNNING, claim.updated_at_ms).unwrap());
        let resumed_fence = load_claim(&conn, "s1").unwrap().unwrap().fencing_token;
        assert!(resumed_fence > fence);
        assert!(
            !commit_operation(&conn, "op-1", fence, None, 1_200).unwrap(),
            "the old worker's commit must be rejected"
        );
        assert!(
            !commit_operation(&conn, "op-1", resumed_fence, None, 1_201).unwrap(),
            "a new owner must reconcile the old effect, not commit it"
        );
        assert_eq!(
            load_operation(&conn, "op-1").unwrap().unwrap().status,
            OP_IN_FLIGHT
        );
    }

    #[test]
    fn an_uncertain_operation_is_reconciled_as_applied_without_replay() {
        let mut conn = conn();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        let fence = load_claim(&conn, "s1").unwrap().unwrap().fencing_token;
        operation(&mut conn, "op-1");
        assert!(claim_operation(&conn, "op-1", fence, 1_100).unwrap());
        assert!(mark_operation_uncertain(&conn, "op-1", fence, "timeout", 1_200).unwrap());

        let mut inspected = 0;
        let outcome = reconcile_operation(
            &conn,
            "op-1",
            |record| {
                inspected += 1;
                assert_eq!(record.status, OP_UNCERTAIN);
                assert_eq!(record.preconditions["exists"], true);
                ReconcileVerdict::Applied {
                    evidence: "file hash matches the intended content".into(),
                }
            },
            1_300,
        )
        .unwrap();
        assert_eq!(inspected, 1);
        assert_eq!(outcome.status, OP_APPLIED);
        assert!(!outcome.suspended);

        let record = load_operation(&conn, "op-1").unwrap().unwrap();
        assert_eq!(record.status, OP_APPLIED);
        assert_eq!(record.attempts, 1, "reconciliation never executes again");
        // Reconciling an applied row is a read-only no-op.
        let again = reconcile_operation(
            &conn,
            "op-1",
            |_| panic!("an applied operation must not be inspected"),
            1_400,
        )
        .unwrap();
        assert_eq!(again.status, OP_APPLIED);
    }

    #[test]
    fn a_not_applied_operation_is_retried_only_within_its_bound() {
        let mut conn = conn();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        let fence = load_claim(&conn, "s1").unwrap().unwrap().fencing_token;
        let mut new = NewOperation::new(
            "/p",
            "s1",
            OperationKind::FileWrite,
            None,
            serde_json::json!({}),
            serde_json::json!({}),
        );
        new.operation_id = "op-1".into();
        new.max_attempts = 2;
        begin_operation(&mut conn, &new, 1_000).unwrap();

        assert!(claim_operation(&conn, "op-1", fence, 1_100).unwrap());
        mark_operation_uncertain(&conn, "op-1", fence, "ambiguous", 1_200).unwrap();
        let outcome = reconcile_operation(
            &conn,
            "op-1",
            |_| ReconcileVerdict::NotApplied {
                evidence: "file unchanged".into(),
            },
            1_300,
        )
        .unwrap();
        assert_eq!(outcome.status, OP_NOT_APPLIED);
        assert!(!outcome.suspended, "the caller may retry once more");

        assert!(claim_operation(&conn, "op-1", fence, 1_400).unwrap());
        mark_operation_uncertain(&conn, "op-1", fence, "ambiguous again", 1_500).unwrap();
        let outcome = reconcile_operation(
            &conn,
            "op-1",
            |_| ReconcileVerdict::NotApplied {
                evidence: "still unchanged".into(),
            },
            1_600,
        )
        .unwrap();
        assert!(outcome.suspended);
        assert_eq!(outcome.status, OP_SUSPENDED);
        assert!(
            !claim_operation(&conn, "op-1", fence, 1_700).unwrap(),
            "a suspended operation needs review, not another attempt"
        );
    }

    #[test]
    fn an_undecidable_reconciliation_is_bounded_and_never_replayed() {
        let mut conn = conn();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        let fence = load_claim(&conn, "s1").unwrap().unwrap().fencing_token;
        let mut new = NewOperation::new(
            "/p",
            "s1",
            OperationKind::ShellCommand,
            Some("cargo test".into()),
            serde_json::json!({ "argv": ["cargo", "test"] }),
            serde_json::json!({}),
        );
        new.operation_id = "op-1".into();
        new.max_attempts = 2;
        begin_operation(&mut conn, &new, 1_000).unwrap();
        claim_operation(&conn, "op-1", fence, 1_100).unwrap();
        mark_operation_uncertain(&conn, "op-1", fence, "process died", 1_200).unwrap();

        let first = reconcile_operation(
            &conn,
            "op-1",
            |_| ReconcileVerdict::Unknown {
                evidence: "no exit marker".into(),
            },
            1_300,
        )
        .unwrap();
        assert_eq!(first.status, OP_UNCERTAIN);
        assert!(!first.suspended);
        let second = reconcile_operation(
            &conn,
            "op-1",
            |_| ReconcileVerdict::Unknown {
                evidence: "still no exit marker".into(),
            },
            1_400,
        )
        .unwrap();
        assert!(second.suspended);
        assert_eq!(
            load_operation(&conn, "op-1").unwrap().unwrap().status,
            OP_SUSPENDED
        );
        assert!(
            !claim_operation(&conn, "op-1", fence, 1_500).unwrap(),
            "an unknown result is never replayed"
        );
    }

    #[test]
    fn a_restart_turns_dead_inflight_operations_into_uncertain_ones() {
        let mut conn = conn();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        let fence = load_claim(&conn, "s1").unwrap().unwrap().fencing_token;
        operation(&mut conn, "op-1");
        claim_operation(&conn, "op-1", fence, 1_100).unwrap();
        assert_eq!(
            mark_inflight_uncertain_after_restart(&conn, "/p", 1_200, |_, _| true).unwrap(),
            0,
            "a live owner keeps its lease"
        );
        assert_eq!(
            mark_inflight_uncertain_after_restart(&conn, "/p", 1_300, |_, _| false).unwrap(),
            1
        );
        assert_eq!(
            load_operation(&conn, "op-1").unwrap().unwrap().status,
            OP_UNCERTAIN
        );
    }

    #[test]
    fn the_journal_survives_a_restart() {
        let path = std::env::temp_dir().join(format!(
            "haru-operation-journal-{}.sqlite",
            uuid::Uuid::new_v4()
        ));
        {
            let mut conn = Connection::open(&path).unwrap();
            ensure_schema(&conn).unwrap();
            begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
            let fence = load_claim(&conn, "s1").unwrap().unwrap().fencing_token;
            operation(&mut conn, "op-1");
            claim_operation(&conn, "op-1", fence, 1_100).unwrap();
            mark_operation_uncertain(&conn, "op-1", fence, "process died", 1_200).unwrap();
        }
        {
            let conn = Connection::open(&path).unwrap();
            let record = load_operation(&conn, "op-1")
                .unwrap()
                .expect("the journal outlives the process");
            assert_eq!(record.status, OP_UNCERTAIN);
            let outcome = reconcile_operation(
                &conn,
                "op-1",
                |_| ReconcileVerdict::Applied {
                    evidence: "workspace has the write".into(),
                },
                2_000,
            )
            .unwrap();
            assert_eq!(outcome.status, OP_APPLIED);
            assert_eq!(prune_operations(&conn, i64::MAX).unwrap(), 1);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_checkpoint_needed_by_a_suspended_run_or_open_operation_is_never_deleted() {
        let conn = conn();
        hibernate(&conn, "t1", Some("cp-1"));
        assert!(checkpoint_required_by_durable_run(&conn, "cp-1").unwrap());
        assert!(!checkpoint_required_by_durable_run(&conn, "cp-other").unwrap());
        cancel_hibernation(&conn, "/p", "t1", 5_000).unwrap();
        assert!(
            !checkpoint_required_by_durable_run(&conn, "cp-1").unwrap(),
            "a cancelled continuation releases its checkpoint"
        );

        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        let mut new = NewOperation::new(
            "/p",
            "s1",
            OperationKind::Patch,
            Some("src/a.rs".into()),
            serde_json::json!({}),
            serde_json::json!({}),
        );
        new.operation_id = "op-cp".into();
        new.checkpoint_id = Some("cp-2".into());
        let mut conn = conn;
        begin_operation(&mut conn, &new, 1_000).unwrap();
        assert!(checkpoint_required_by_durable_run(&conn, "cp-2").unwrap());
        let fence = load_claim(&conn, "s1").unwrap().unwrap().fencing_token;
        claim_operation(&conn, "op-cp", fence, 1_100).unwrap();
        commit_operation(&conn, "op-cp", fence, None, 1_200).unwrap();
        assert!(!checkpoint_required_by_durable_run(&conn, "cp-2").unwrap());
    }

    /// Reconciliation is a read of the workspace plus a journal write. It must
    /// never rewrite or revert the checkout: unrelated user edits survive an
    /// uncertain operation being reconciled as not applied.
    #[test]
    fn reconciliation_preserves_user_workspace_changes_and_never_reverts() {
        let workspace =
            std::env::temp_dir().join(format!("haru-reconcile-workspace-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&workspace).unwrap();
        let user_file = workspace.join("user-notes.txt");
        std::fs::write(&user_file, "unrelated user edit").unwrap();

        let mut conn = conn();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        let fence = load_claim(&conn, "s1").unwrap().unwrap().fencing_token;
        operation(&mut conn, "op-1");
        claim_operation(&conn, "op-1", fence, 1_100).unwrap();
        mark_operation_uncertain(&conn, "op-1", fence, "crash", 1_200).unwrap();
        let outcome = reconcile_operation(
            &conn,
            "op-1",
            |_| ReconcileVerdict::NotApplied {
                evidence: "target file is absent".into(),
            },
            1_300,
        )
        .unwrap();
        assert_eq!(outcome.status, OP_NOT_APPLIED);
        assert_eq!(
            std::fs::read_to_string(&user_file).unwrap(),
            "unrelated user edit",
            "reconciliation must not touch the workspace"
        );
        assert!(user_file.exists());
        let _ = std::fs::remove_dir_all(&workspace);
    }

    // ── recovery reservation and provider-stage history regressions ────────

    #[test]
    fn a_recovery_reservation_is_not_settled_by_the_previous_run() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("reserved", STAGE_TOOLS)).unwrap();
        let read = load_claim(&conn, "reserved").unwrap().unwrap();
        assert!(try_reserve(&conn, "reserved", STATUS_RUNNING, read.updated_at_ms).unwrap());

        // The old run exits late and tries to settle its turn.
        assert!(!settle(&conn, "reserved", STATUS_STOPPED).unwrap());
        assert_eq!(
            load_claim(&conn, "reserved").unwrap().unwrap().status,
            STATUS_RECOVERING,
            "a late exit must not stomp the recovery reservation"
        );
    }

    #[test]
    fn a_reservation_is_settled_only_with_its_fence() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("reserved", STAGE_TOOLS)).unwrap();
        let read = load_claim(&conn, "reserved").unwrap().unwrap();
        assert!(try_reserve(&conn, "reserved", STATUS_RUNNING, read.updated_at_ms).unwrap());
        let reserved = load_claim(&conn, "reserved").unwrap().unwrap();

        assert!(
            !settle_reservation(
                &conn,
                "reserved",
                reserved.fencing_token.saturating_sub(1),
                STATUS_REVIEW
            )
            .unwrap(),
            "a stale generation cannot settle the reservation"
        );
        assert_eq!(
            load_claim(&conn, "reserved").unwrap().unwrap().status,
            STATUS_RECOVERING
        );
        assert!(
            settle_reservation(&conn, "reserved", reserved.fencing_token, STATUS_REVIEW).unwrap()
        );
        assert_eq!(
            load_claim(&conn, "reserved").unwrap().unwrap().status,
            STATUS_REVIEW
        );
        assert!(settle_reservation(&conn, "reserved", reserved.fencing_token, "failed").is_err());
    }

    #[test]
    fn history_rewrite_is_fenced_and_keeps_the_stage() {
        let conn = conn();
        let mut claim = sample_claim("rewrite", STAGE_PROVIDER);
        claim.history_json = serialize_history(&[], "original task").unwrap();
        begin_claim(&conn, &claim).unwrap();
        let stored = load_claim(&conn, "rewrite").unwrap().unwrap();
        let next = serialize_history(
            &[
                serde_json::json!({ "role": "user", "content": "original task" }),
                serde_json::json!({ "role": "user", "content": "steer: also check the tests" }),
            ],
            "",
        )
        .unwrap();

        assert!(
            !update_claim_history(
                &conn,
                "rewrite",
                stored.fencing_token.saturating_add(1),
                &next,
                2_000
            )
            .unwrap(),
            "another generation cannot rewrite the resume point"
        );
        assert_eq!(
            load_claim(&conn, "rewrite").unwrap().unwrap().history_json,
            stored.history_json
        );

        assert!(
            update_claim_history(&conn, "rewrite", stored.fencing_token, &next, 2_001).unwrap()
        );
        let after = load_claim(&conn, "rewrite").unwrap().unwrap();
        assert_eq!(after.history_json, next, "steers land in the resume point");
        assert_eq!(
            after.stage, STAGE_PROVIDER,
            "a rewrite never changes the stage"
        );
        assert_eq!(
            after.fencing_token, stored.fencing_token,
            "no new generation"
        );

        settle(&conn, "rewrite", STATUS_SETTLED).unwrap();
        assert!(
            !update_claim_history(&conn, "rewrite", after.fencing_token, &next, 2_002).unwrap()
        );
    }

    #[test]
    fn an_oversized_history_rewrite_is_refused() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("big-rewrite", STAGE_PROVIDER)).unwrap();
        let stored = load_claim(&conn, "big-rewrite").unwrap().unwrap();
        let huge = "x".repeat(MAX_HISTORY_BYTES + 1);

        let error = update_claim_history(&conn, "big-rewrite", stored.fencing_token, &huge, 2_000)
            .expect_err("the existing 4 MiB limit must apply");
        assert!(error.contains("4 MiB"), "{error}");
        assert_eq!(
            load_claim(&conn, "big-rewrite")
                .unwrap()
                .unwrap()
                .history_json,
            stored.history_json,
            "a refused snapshot leaves the old resume point untouched"
        );
    }

    #[test]
    fn a_latched_claim_is_reviewed_not_resumed() {
        let conn = conn();
        begin_claim(&conn, &sample_claim("latched", STAGE_PROVIDER)).unwrap();
        assert!(latch_non_resumable(&conn, "latched", 2_000).unwrap());
        let stored = load_claim(&conn, "latched").unwrap().unwrap();
        assert_eq!(
            stored.stage, STAGE_TOOLS,
            "the latch is the no-resume stage"
        );

        let decisions = plan_recovery(
            std::slice::from_ref(&stored),
            2_001,
            &HashSet::new(),
            STALE_CLAIM_MS,
            7,
            700,
            |_, _| false, // the recorded owner is gone
        );
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].action, RecoveryAction::Interrupt);
    }

    #[test]
    fn an_operation_is_not_claimed_past_its_attempt_bound() {
        let mut conn = conn();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        let fence = load_claim(&conn, "s1").unwrap().unwrap().fencing_token;
        let mut new = NewOperation::new(
            "/p",
            "s1",
            OperationKind::FileWrite,
            None,
            serde_json::json!({}),
            serde_json::json!({}),
        );
        new.operation_id = "op-bounded".into();
        new.max_attempts = 1;
        begin_operation(&mut conn, &new, 1_000).unwrap();

        assert!(claim_operation(&conn, "op-bounded", fence, 1_100).unwrap());
        // Even a row made retryable by hand cannot exceed the bound.
        conn.execute(
            "UPDATE harness_operations SET status = ?1 WHERE operation_id = 'op-bounded'",
            params![OP_NOT_APPLIED],
        )
        .unwrap();
        assert!(!claim_operation(&conn, "op-bounded", fence, 1_200).unwrap());
    }

    // ── durable steer acknowledgement ──────────────────────────────────────

    fn pending_steers(conn: &Connection) -> Vec<String> {
        crate::agent::mailbox::steer::list_pending(conn, "/p", "s1")
            .unwrap()
            .into_iter()
            .map(|steer| steer.steer_id)
            .collect()
    }

    #[test]
    fn history_update_acknowledges_exact_steers_only_with_the_fence() {
        let mut conn = conn();
        crate::agent::mailbox::ensure_schema(&conn).unwrap();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        let claim = load_claim(&conn, "s1").unwrap().unwrap();
        for (id, text, at) in [("steer-a", "first", 1_000), ("steer-b", "second", 1_001)] {
            crate::agent::mailbox::steer::enqueue(&conn, "/p", Some("t1"), "s1", id, text, at)
                .unwrap();
        }
        let history_json = serde_json::to_string(&serde_json::json!([
            { "role": "user", "content": "go" },
            { "role": "user", "content": "first", "metadata": { "steer_id": "steer-a" } },
        ]))
        .unwrap();

        // A stale fence acknowledges nothing and stores nothing.
        assert!(!update_claim_history_and_deliver_steers(
            &mut conn,
            "/p",
            "s1",
            claim.fencing_token.saturating_add(1),
            &history_json,
            &["steer-a"],
            2_000,
        )
        .unwrap());
        assert_eq!(pending_steers(&conn), vec!["steer-a", "steer-b"]);
        assert_eq!(
            load_claim(&conn, "s1").unwrap().unwrap().history_json,
            claim.history_json
        );

        assert!(update_claim_history_and_deliver_steers(
            &mut conn,
            "/p",
            "s1",
            claim.fencing_token,
            &history_json,
            &["steer-a"],
            2_001,
        )
        .unwrap());
        assert_eq!(
            load_claim(&conn, "s1").unwrap().unwrap().history_json,
            history_json
        );
        assert_eq!(
            pending_steers(&conn),
            vec!["steer-b"],
            "only the exact id in the snapshot is acknowledged"
        );

        // An oversized snapshot fails before any settlement.
        let huge = "x".repeat(MAX_HISTORY_BYTES + 1);
        assert!(update_claim_history_and_deliver_steers(
            &mut conn,
            "/p",
            "s1",
            claim.fencing_token,
            &huge,
            &["steer-b"],
            2_002,
        )
        .is_err());
        assert_eq!(pending_steers(&conn), vec!["steer-b"]);
    }

    #[test]
    fn a_full_claim_write_acknowledges_steers_atomically() {
        let mut conn = conn();
        crate::agent::mailbox::ensure_schema(&conn).unwrap();
        crate::agent::mailbox::steer::enqueue(
            &conn,
            "/p",
            Some("t1"),
            "s1",
            "steer-a",
            "first",
            1_000,
        )
        .unwrap();
        let mut claim = sample_claim("s1", STAGE_PROVIDER);
        claim.history_json = serde_json::to_string(&serde_json::json!([
            { "role": "user", "content": "first", "metadata": { "steer_id": "steer-a" } },
        ]))
        .unwrap();

        upsert_claim_and_deliver_steers(&mut conn, &claim, "/p", &["steer-a"], 2_000).unwrap();
        let stored = load_claim(&conn, "s1").unwrap().unwrap();
        assert_eq!(stored.status, STATUS_RUNNING);
        assert_eq!(stored.history_json, claim.history_json);
        assert!(pending_steers(&conn).is_empty());
    }

    #[test]
    fn a_refused_full_write_does_not_acknowledge_steers() {
        let mut conn = conn();
        crate::agent::mailbox::ensure_schema(&conn).unwrap();
        begin_claim(&conn, &sample_claim("s1", STAGE_PROVIDER)).unwrap();
        hibernate_claim(&conn, "s1", None, 1_500).unwrap();
        crate::agent::mailbox::steer::enqueue(
            &conn,
            "/p",
            Some("t1"),
            "s1",
            "steer-a",
            "first",
            1_000,
        )
        .unwrap();

        // The hibernated row refuses the write, and the transaction rolls the
        // steer acknowledgement back with it.
        assert!(upsert_claim_and_deliver_steers(
            &mut conn,
            &sample_claim("s1", STAGE_PROVIDER),
            "/p",
            &["steer-a"],
            2_000,
        )
        .is_err());
        assert_eq!(pending_steers(&conn), vec!["steer-a"]);
    }
}
