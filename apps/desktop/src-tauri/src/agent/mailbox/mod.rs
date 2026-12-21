//! Durable per-agent mailbox.
//!
//! Every agent is a logical actor with its own mailbox. A message is admitted
//! once (idempotency key), claimed by exactly one worker (compare-and-set lease
//! plus a monotonically increasing fencing token), and settled by that worker
//! (`ack`) or retried (`nack`). A worker whose lease expired can never ack: the
//! next claim increments the fence and its own token is stale.
//!
//! The tables are project-scoped (`agent_mailboxes.project_dir`), and every
//! query filters by it. Nothing here reads across projects.
//!
//! States:
//!
//! | state | meaning |
//! |---|---|
//! | `pending` | admitted, waiting for `available_at_ms` |
//! | `claimed` | one worker owns it until `lease_expires_at_ms` |
//! | `processed` | acked, terminal |
//! | `failed` | retries exhausted (or lease expired past `max_attempts`), terminal |
//! | `cancelled` | explicitly dropped, terminal; the fence is bumped so an in-flight worker cannot ack |
//!
//! Payloads up to [`MAX_INLINE_PAYLOAD_BYTES`] are stored inline; larger ones
//! are content-addressed in `agent_mailbox_payloads` by SHA-256.

pub mod steer;

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Payloads larger than this are stored in the payload blob table.
pub const MAX_INLINE_PAYLOAD_BYTES: usize = 64 * 1024;

pub const STATE_PENDING: &str = "pending";
pub const STATE_CLAIMED: &str = "claimed";
pub const STATE_PROCESSED: &str = "processed";
pub const STATE_FAILED: &str = "failed";
pub const STATE_CANCELLED: &str = "cancelled";

/// Canonical DDL. `db::schema::initialize_all_tables` calls [`ensure_schema`]
/// for the project database; unit tests use the same SQL.
pub const CREATE_SCHEMA_SQL: &str = "\
CREATE TABLE IF NOT EXISTS agent_mailboxes (\n\
    mailbox_id          TEXT PRIMARY KEY,\n\
    project_dir         TEXT NOT NULL,\n\
    thread_id           TEXT,\n\
    agent_id            TEXT NOT NULL,\n\
    run_id              TEXT,\n\
    direction           TEXT NOT NULL,\n\
    kind                TEXT NOT NULL,\n\
    delivery            TEXT NOT NULL DEFAULT 'steer',\n\
    payload_json        TEXT NOT NULL DEFAULT '',\n\
    payload_blob_hash   TEXT,\n\
    idempotency_key     TEXT NOT NULL,\n\
    state               TEXT NOT NULL,\n\
    attempts            INTEGER NOT NULL DEFAULT 0,\n\
    max_attempts        INTEGER NOT NULL DEFAULT 5,\n\
    available_at_ms     INTEGER NOT NULL,\n\
    lease_owner         TEXT,\n\
    lease_expires_at_ms INTEGER,\n\
    fencing_token       INTEGER NOT NULL DEFAULT 0,\n\
    last_error          TEXT,\n\
    created_at_ms       INTEGER NOT NULL,\n\
    updated_at_ms       INTEGER NOT NULL,\n\
    claimed_at_ms       INTEGER,\n\
    processed_at_ms     INTEGER,\n\
    UNIQUE(project_dir, idempotency_key)\n\
);\n\
CREATE INDEX IF NOT EXISTS idx_agent_mailboxes_ready\n\
    ON agent_mailboxes (project_dir, agent_id, state, available_at_ms, created_at_ms);\n\
CREATE INDEX IF NOT EXISTS idx_agent_mailboxes_lease\n\
    ON agent_mailboxes (state, lease_expires_at_ms);\n\
CREATE INDEX IF NOT EXISTS idx_agent_mailboxes_thread\n\
    ON agent_mailboxes (project_dir, thread_id, state);\n\
CREATE TABLE IF NOT EXISTS agent_mailbox_payloads (\n\
    hash          TEXT PRIMARY KEY,\n\
    payload       TEXT NOT NULL,\n\
    bytes         INTEGER NOT NULL,\n\
    created_at_ms INTEGER NOT NULL\n\
);\n";

/// One mailbox state, typed for callers that branch on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailboxState {
    Pending,
    Claimed,
    Processed,
    Failed,
    Cancelled,
}

impl MailboxState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => STATE_PENDING,
            Self::Claimed => STATE_CLAIMED,
            Self::Processed => STATE_PROCESSED,
            Self::Failed => STATE_FAILED,
            Self::Cancelled => STATE_CANCELLED,
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            STATE_PENDING => Some(Self::Pending),
            STATE_CLAIMED => Some(Self::Claimed),
            STATE_PROCESSED => Some(Self::Processed),
            STATE_FAILED => Some(Self::Failed),
            STATE_CANCELLED => Some(Self::Cancelled),
            _ => None,
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Processed | Self::Failed | Self::Cancelled)
    }
}

/// Which way a message travels. `inbound` is work delivered to an agent,
/// `outbound` is a result it produced for somebody else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailboxDirection {
    Inbound,
    Outbound,
}

impl MailboxDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inbound => "inbound",
            Self::Outbound => "outbound",
        }
    }
}

pub const DELIVERY_STEER: &str = "steer";
pub const DELIVERY_QUEUE: &str = "queue";

/// How a pending item is delivered to its consumer. `Steer` items are
/// delivered ahead of queued ones; for ordinary mailbox traffic this is
/// inert (everything defaults to `Steer`) — the distinction only bites user
/// steers, see `steer::plan_delivery`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    Steer,
    Queue,
}

impl Default for Delivery {
    fn default() -> Self {
        Self::Steer
    }
}

impl Delivery {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Steer => DELIVERY_STEER,
            Self::Queue => DELIVERY_QUEUE,
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            DELIVERY_STEER => Some(Self::Steer),
            DELIVERY_QUEUE => Some(Self::Queue),
            _ => None,
        }
    }
}

fn default_delivery() -> String {
    DELIVERY_STEER.to_string()
}

/// One durable mailbox row, including the lease fields the caller needs for
/// every subsequent CAS (`owner` + `fencing_token`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxEntry {
    pub mailbox_id: String,
    pub project_dir: String,
    pub thread_id: Option<String>,
    pub agent_id: String,
    pub run_id: Option<String>,
    pub direction: String,
    pub kind: String,
    #[serde(default = "default_delivery")]
    pub delivery: String,
    pub payload_json: String,
    pub payload_blob_hash: Option<String>,
    pub idempotency_key: String,
    pub state: String,
    pub attempts: u32,
    pub max_attempts: u32,
    pub available_at_ms: i64,
    pub lease_owner: Option<String>,
    pub lease_expires_at_ms: Option<i64>,
    pub fencing_token: u64,
    pub last_error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub claimed_at_ms: Option<i64>,
    pub processed_at_ms: Option<i64>,
}

impl MailboxEntry {
    pub fn state(&self) -> Option<MailboxState> {
        MailboxState::parse(&self.state)
    }

    pub fn is_terminal(&self) -> bool {
        self.state().is_some_and(MailboxState::is_terminal)
    }
}

/// A message to admit. `payload` is serialized once; `idempotency_key` makes a
/// repeated admission a no-op that returns the original row.
#[derive(Debug, Clone)]
pub struct NewMailboxMessage {
    pub project_dir: String,
    pub thread_id: Option<String>,
    pub agent_id: String,
    pub run_id: Option<String>,
    pub direction: MailboxDirection,
    pub kind: String,
    /// `Steer` unless the caller asks for queued delivery. Only meaningful
    /// for user steers today; other traffic keeps the default.
    pub delivery: Delivery,
    pub payload: serde_json::Value,
    pub idempotency_key: String,
    pub max_attempts: u32,
    /// Delay admission until this time. `None` means immediately.
    pub available_at_ms: Option<i64>,
}

impl NewMailboxMessage {
    pub fn new(
        project_dir: impl Into<String>,
        agent_id: impl Into<String>,
        kind: impl Into<String>,
        payload: serde_json::Value,
        idempotency_key: impl Into<String>,
    ) -> Self {
        Self {
            project_dir: project_dir.into(),
            thread_id: None,
            agent_id: agent_id.into(),
            run_id: None,
            direction: MailboxDirection::Inbound,
            kind: kind.into(),
            delivery: Delivery::Steer,
            payload,
            idempotency_key: idempotency_key.into(),
            max_attempts: 5,
            available_at_ms: None,
        }
    }
}

/// Result of an idempotent admission. `inserted == false` means the key was
/// already present and `entry` is the original row (never resurrected).
#[derive(Debug, Clone)]
pub struct EnqueueOutcome {
    pub entry: MailboxEntry,
    pub inserted: bool,
}

/// Everything a worker needs to make a claim.
#[derive(Debug, Clone)]
pub struct ClaimOptions {
    pub project_dir: String,
    pub agent_id: String,
    /// Stable identity of the worker process/thread holding the lease.
    pub owner: String,
    pub lease_ms: i64,
}

/// Bounded exponential retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    pub base_delay_ms: i64,
    pub max_delay_ms: i64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            base_delay_ms: 1_000,
            max_delay_ms: 60_000,
        }
    }
}

impl RetryPolicy {
    pub fn delay_ms(&self, attempts: u32) -> i64 {
        let exponent = attempts.saturating_sub(1).min(16);
        self.base_delay_ms
            .max(1)
            .saturating_mul(1i64 << exponent)
            .min(self.max_delay_ms.max(self.base_delay_ms))
    }
}

/// What `nack` decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NackOutcome {
    Retried { available_at_ms: i64 },
    Failed,
}

/// What `recover_expired` did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecoverReport {
    pub reclaimed: usize,
    pub failed: usize,
}

pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(CREATE_SCHEMA_SQL)
        .map_err(|e| format!("create agent mailbox tables: {e}"))?;
    // Tables created before `delivery` existed keep their old shape under
    // `CREATE TABLE IF NOT EXISTS`; add the column in place (existing rows
    // backfill to the `'steer'` default).
    ensure_column(
        conn,
        "agent_mailboxes",
        "delivery",
        "TEXT NOT NULL DEFAULT 'steer'",
    )
}

/// Add a column to an older table. SQLite has no `ADD COLUMN IF NOT EXISTS`;
/// this is the migration guard for columns added after a table shipped.
fn ensure_column(conn: &Connection, table: &str, col: &str, decl: &str) -> Result<(), String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| format!("inspect {table} columns: {e}"))?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| format!("inspect {table} columns: {e}"))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("inspect {table} columns: {e}"))?;
    drop(stmt);
    if !cols.iter().any(|c| c == col) {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"), [])
            .map_err(|e| format!("add {table}.{col}: {e}"))?;
    }
    Ok(())
}

const COLUMNS: &str = "mailbox_id, project_dir, thread_id, agent_id, run_id, direction, kind, \
                       payload_json, payload_blob_hash, idempotency_key, state, attempts, \
                       max_attempts, available_at_ms, lease_owner, lease_expires_at_ms, \
                       fencing_token, last_error, created_at_ms, updated_at_ms, claimed_at_ms, \
                       processed_at_ms, delivery";

fn row_to_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<MailboxEntry> {
    Ok(MailboxEntry {
        mailbox_id: row.get(0)?,
        project_dir: row.get(1)?,
        thread_id: row.get(2)?,
        agent_id: row.get(3)?,
        run_id: row.get(4)?,
        direction: row.get(5)?,
        kind: row.get(6)?,
        payload_json: row.get(7)?,
        payload_blob_hash: row.get(8)?,
        idempotency_key: row.get(9)?,
        state: row.get(10)?,
        attempts: row.get::<_, i64>(11)? as u32,
        max_attempts: row.get::<_, i64>(12)? as u32,
        available_at_ms: row.get(13)?,
        lease_owner: row.get(14)?,
        lease_expires_at_ms: row.get(15)?,
        fencing_token: row.get::<_, i64>(16)? as u64,
        last_error: row.get(17)?,
        created_at_ms: row.get(18)?,
        updated_at_ms: row.get(19)?,
        claimed_at_ms: row.get(20)?,
        processed_at_ms: row.get(21)?,
        delivery: row.get(22)?,
    })
}

fn load_entry(conn: &Connection, mailbox_id: &str) -> Result<Option<MailboxEntry>, String> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM agent_mailboxes WHERE mailbox_id = ?1"),
        [mailbox_id],
        row_to_entry,
    )
    .optional()
    .map_err(|e| format!("read mailbox entry {mailbox_id}: {e}"))
}

fn hex_sha256(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// Admit one message. The unique `(project_dir, idempotency_key)` pair makes a
/// repeated call a no-op: the original row (whatever its state) is returned and
/// nothing is resurrected.
pub fn enqueue(
    conn: &Connection,
    message: &NewMailboxMessage,
    now_ms: i64,
) -> Result<EnqueueOutcome, String> {
    if message.project_dir.trim().is_empty() {
        return Err("mailbox message is missing its project directory".to_string());
    }
    if message.agent_id.trim().is_empty() {
        return Err("mailbox message is missing its agent id".to_string());
    }
    if message.idempotency_key.trim().is_empty() {
        return Err("mailbox message is missing its idempotency key".to_string());
    }
    let serialized = serde_json::to_string(&message.payload)
        .map_err(|e| format!("serialize mailbox payload: {e}"))?;
    let (payload_json, payload_blob_hash) = if serialized.len() > MAX_INLINE_PAYLOAD_BYTES {
        let hash = hex_sha256(&serialized);
        conn.execute(
            "INSERT OR IGNORE INTO agent_mailbox_payloads
               (hash, payload, bytes, created_at_ms)
             VALUES (?1, ?2, ?3, ?4)",
            params![hash, serialized, serialized.len() as i64, now_ms],
        )
        .map_err(|e| format!("store mailbox payload {hash}: {e}"))?;
        let existing: String = conn
            .query_row(
                "SELECT payload FROM agent_mailbox_payloads WHERE hash = ?1",
                [&hash],
                |row| row.get(0),
            )
            .map_err(|e| format!("read mailbox payload {hash}: {e}"))?;
        if existing != serialized {
            return Err(format!(
                "mailbox payload {hash} already stores different bytes (hash collision or corruption)"
            ));
        }
        (String::new(), Some(hash))
    } else {
        (serialized, None)
    };

    let mailbox_id = format!("mbox-{}", uuid::Uuid::new_v4());
    let available_at = message.available_at_ms.unwrap_or(now_ms);
    let inserted = conn
        .execute(
            "INSERT OR IGNORE INTO agent_mailboxes
               (mailbox_id, project_dir, thread_id, agent_id, run_id, direction, kind,
                delivery, payload_json, payload_blob_hash, idempotency_key, state, attempts,
                max_attempts, available_at_ms, fencing_token, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, ?13, ?14, 0, ?15, ?15)",
            params![
                mailbox_id,
                message.project_dir,
                message.thread_id,
                message.agent_id,
                message.run_id,
                message.direction.as_str(),
                message.kind,
                message.delivery.as_str(),
                payload_json,
                payload_blob_hash,
                message.idempotency_key,
                STATE_PENDING,
                message.max_attempts.max(1) as i64,
                available_at,
                now_ms,
            ],
        )
        .map_err(|e| format!("enqueue mailbox message: {e}"))?;

    let entry = if inserted == 1 {
        load_entry(conn, &mailbox_id)?
            .ok_or_else(|| "mailbox row vanished after insert".to_string())?
    } else {
        conn.query_row(
            &format!(
                "SELECT {COLUMNS} FROM agent_mailboxes
                  WHERE project_dir = ?1 AND idempotency_key = ?2"
            ),
            params![message.project_dir, message.idempotency_key],
            row_to_entry,
        )
        .map_err(|e| format!("read idempotent mailbox message: {e}"))?
    };
    Ok(EnqueueOutcome {
        entry,
        inserted: inserted == 1,
    })
}

/// Claim the oldest ready message for one agent.
///
/// Selection and the lease update share one immediate transaction, and the
/// update is a compare-and-set on `state = 'pending'`: two workers that both
/// saw the row cannot both win. A successful claim increments the fencing
/// token, so every older holder is stale by construction.
pub fn claim(
    conn: &mut Connection,
    options: &ClaimOptions,
    now_ms: i64,
) -> Result<Option<MailboxEntry>, String> {
    claim_inner(conn, options, None, now_ms)
}

/// Claim the oldest ready message of one kind for an agent. Recovery uses this
/// so it never takes a claim on an unrelated message that happens to be older.
pub fn claim_kind(
    conn: &mut Connection,
    options: &ClaimOptions,
    kind: &str,
    now_ms: i64,
) -> Result<Option<MailboxEntry>, String> {
    claim_inner(conn, options, Some(kind), now_ms)
}

fn claim_inner(
    conn: &mut Connection,
    options: &ClaimOptions,
    kind: Option<&str>,
    now_ms: i64,
) -> Result<Option<MailboxEntry>, String> {
    if options.project_dir.trim().is_empty() || options.agent_id.trim().is_empty() {
        return Err("mailbox claim needs a project directory and an agent id".to_string());
    }
    if options.owner.trim().is_empty() {
        return Err("mailbox claim needs an owner".to_string());
    }
    let txn = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("begin mailbox claim: {e}"))?;
    let candidate: Option<String> = txn
        .query_row(
            "SELECT mailbox_id FROM agent_mailboxes
              WHERE project_dir = ?1 AND agent_id = ?2
                AND state = ?3 AND available_at_ms <= ?4
                AND (?5 IS NULL OR kind = ?5)
              ORDER BY available_at_ms ASC, created_at_ms ASC, rowid ASC
              LIMIT 1",
            params![
                options.project_dir,
                options.agent_id,
                STATE_PENDING,
                now_ms,
                kind
            ],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("select mailbox candidate: {e}"))?;
    let Some(mailbox_id) = candidate else {
        txn.commit().map_err(|e| e.to_string())?;
        return Ok(None);
    };
    let expires = now_ms.saturating_add(options.lease_ms.max(1));
    let changed = txn
        .execute(
            "UPDATE agent_mailboxes
                SET state = ?2, lease_owner = ?3, lease_expires_at_ms = ?4,
                    fencing_token = fencing_token + 1,
                    attempts = attempts + 1,
                    claimed_at_ms = ?5, updated_at_ms = ?5
              WHERE mailbox_id = ?1 AND state = ?6 AND available_at_ms <= ?5",
            params![
                mailbox_id,
                STATE_CLAIMED,
                options.owner,
                expires,
                now_ms,
                STATE_PENDING
            ],
        )
        .map_err(|e| format!("claim mailbox message {mailbox_id}: {e}"))?;
    let entry = if changed == 1 {
        load_entry(&txn, &mailbox_id)?
    } else {
        None
    };
    txn.commit().map_err(|e| e.to_string())?;
    Ok(entry)
}

/// Extend a live lease. An expired lease cannot be renewed: at expiry the row
/// belongs to whoever reclaims it next.
pub fn renew(
    conn: &Connection,
    mailbox_id: &str,
    owner: &str,
    fencing_token: u64,
    lease_ms: i64,
    now_ms: i64,
) -> Result<bool, String> {
    let expires = now_ms.saturating_add(lease_ms.max(1));
    conn.execute(
        "UPDATE agent_mailboxes
            SET lease_expires_at_ms = ?5, updated_at_ms = ?6
          WHERE mailbox_id = ?1 AND state = ?2 AND lease_owner = ?3
            AND fencing_token = ?4
            AND lease_expires_at_ms IS NOT NULL AND lease_expires_at_ms > ?6",
        params![
            mailbox_id,
            STATE_CLAIMED,
            owner,
            fencing_token as i64,
            expires,
            now_ms
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("renew mailbox lease {mailbox_id}: {e}"))
}

/// Settle a claimed message. Only the current owner with the current fence and
/// a live lease can ack.
pub fn ack(
    conn: &Connection,
    mailbox_id: &str,
    owner: &str,
    fencing_token: u64,
    now_ms: i64,
) -> Result<bool, String> {
    conn.execute(
        "UPDATE agent_mailboxes
            SET state = ?5, processed_at_ms = ?6, lease_owner = NULL,
                lease_expires_at_ms = NULL, updated_at_ms = ?6
          WHERE mailbox_id = ?1 AND state = ?2 AND lease_owner = ?3
            AND fencing_token = ?4
            AND lease_expires_at_ms IS NOT NULL AND lease_expires_at_ms > ?6",
        params![
            mailbox_id,
            STATE_CLAIMED,
            owner,
            fencing_token as i64,
            STATE_PROCESSED,
            now_ms
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("ack mailbox message {mailbox_id}: {e}"))
}

/// Retry a claimed message with bounded backoff, or fail it when the attempt
/// budget is exhausted. A stale owner gets `None`.
pub fn nack(
    conn: &Connection,
    mailbox_id: &str,
    owner: &str,
    fencing_token: u64,
    error: &str,
    policy: &RetryPolicy,
    now_ms: i64,
) -> Result<Option<NackOutcome>, String> {
    let budget: Option<(u32, u32)> = conn
        .query_row(
            "SELECT attempts, max_attempts FROM agent_mailboxes
              WHERE mailbox_id = ?1 AND state = ?2 AND lease_owner = ?3
                AND fencing_token = ?4
                AND lease_expires_at_ms IS NOT NULL AND lease_expires_at_ms > ?5",
            params![
                mailbox_id,
                STATE_CLAIMED,
                owner,
                fencing_token as i64,
                now_ms
            ],
            |row| Ok((row.get::<_, i64>(0)? as u32, row.get::<_, i64>(1)? as u32)),
        )
        .optional()
        .map_err(|e| format!("read mailbox retry budget {mailbox_id}: {e}"))?;
    let Some((attempts, max_attempts)) = budget else {
        return Ok(None);
    };
    if attempts >= max_attempts {
        let changed = conn
            .execute(
                "UPDATE agent_mailboxes
                    SET state = ?2, last_error = ?3, lease_owner = NULL,
                        lease_expires_at_ms = NULL, processed_at_ms = ?4, updated_at_ms = ?4
                  WHERE mailbox_id = ?1 AND state = ?5 AND lease_owner = ?6
                    AND fencing_token = ?7",
                params![
                    mailbox_id,
                    STATE_FAILED,
                    error,
                    now_ms,
                    STATE_CLAIMED,
                    owner,
                    fencing_token as i64
                ],
            )
            .map_err(|e| format!("fail mailbox message {mailbox_id}: {e}"))?;
        return Ok((changed > 0).then_some(NackOutcome::Failed));
    }
    let available_at_ms = now_ms.saturating_add(policy.delay_ms(attempts));
    let changed = conn
        .execute(
            "UPDATE agent_mailboxes
                SET state = ?2, available_at_ms = ?3, last_error = ?4,
                    lease_owner = NULL, lease_expires_at_ms = NULL, updated_at_ms = ?5
              WHERE mailbox_id = ?1 AND state = ?6 AND lease_owner = ?7
                AND fencing_token = ?8",
            params![
                mailbox_id,
                STATE_PENDING,
                available_at_ms,
                error,
                now_ms,
                STATE_CLAIMED,
                owner,
                fencing_token as i64
            ],
        )
        .map_err(|e| format!("retry mailbox message {mailbox_id}: {e}"))?;
    Ok((changed > 0).then_some(NackOutcome::Retried { available_at_ms }))
}

/// Cancel a pending or claimed message. The fence is bumped, so an in-flight
/// worker cannot ack it afterwards.
pub fn cancel(
    conn: &Connection,
    project_dir: &str,
    mailbox_id: &str,
    now_ms: i64,
) -> Result<bool, String> {
    conn.execute(
        "UPDATE agent_mailboxes
            SET state = ?4, fencing_token = fencing_token + 1,
                lease_owner = NULL, lease_expires_at_ms = NULL,
                processed_at_ms = ?3, updated_at_ms = ?3
          WHERE mailbox_id = ?1 AND project_dir = ?2 AND state IN (?5, ?6)",
        params![
            mailbox_id,
            project_dir,
            now_ms,
            STATE_CANCELLED,
            STATE_PENDING,
            STATE_CLAIMED
        ],
    )
    .map(|changed| changed > 0)
    .map_err(|e| format!("cancel mailbox message {mailbox_id}: {e}"))
}

/// Pending messages for one agent, oldest first. Delayed rows are included;
/// `available_at_ms` says when each becomes claimable.
pub fn list_pending(
    conn: &Connection,
    project_dir: &str,
    agent_id: &str,
    limit: usize,
) -> Result<Vec<MailboxEntry>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM agent_mailboxes
              WHERE project_dir = ?1 AND agent_id = ?2 AND state = ?3
              ORDER BY available_at_ms ASC, created_at_ms ASC, rowid ASC LIMIT ?4"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            params![project_dir, agent_id, STATE_PENDING, limit as i64],
            row_to_entry,
        )
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Pending messages for a whole project, oldest first. This is the recovery
/// view: it does not need to know which agent the row belongs to.
pub fn list_pending_for_project(
    conn: &Connection,
    project_dir: &str,
    limit: usize,
) -> Result<Vec<MailboxEntry>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM agent_mailboxes
              WHERE project_dir = ?1 AND state = ?2
              ORDER BY available_at_ms ASC, created_at_ms ASC, rowid ASC LIMIT ?3"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            params![project_dir, STATE_PENDING, limit as i64],
            row_to_entry,
        )
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// One message by id, scoped to the project that owns it.
pub fn get(
    conn: &Connection,
    project_dir: &str,
    mailbox_id: &str,
) -> Result<Option<MailboxEntry>, String> {
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM agent_mailboxes
              WHERE mailbox_id = ?1 AND project_dir = ?2"
        ),
        params![mailbox_id, project_dir],
        row_to_entry,
    )
    .optional()
    .map_err(|e| format!("read mailbox message {mailbox_id}: {e}"))
}

/// Resolve a row's payload, following the blob reference when it was too large
/// to store inline. A blob whose bytes no longer hash to its key is an error.
pub fn load_payload(conn: &Connection, entry: &MailboxEntry) -> Result<serde_json::Value, String> {
    match entry.payload_blob_hash.as_deref() {
        Some(hash) => {
            let payload: String = conn
                .query_row(
                    "SELECT payload FROM agent_mailbox_payloads WHERE hash = ?1",
                    [hash],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| format!("read mailbox payload {hash}: {e}"))?
                .ok_or_else(|| format!("mailbox payload {hash} is missing"))?;
            let actual = hex_sha256(&payload);
            if actual != hash {
                return Err(format!(
                    "mailbox payload {hash} is corrupt: bytes hash to {actual}"
                ));
            }
            serde_json::from_str(&payload)
                .map_err(|e| format!("mailbox payload {hash} is not JSON: {e}"))
        }
        None => serde_json::from_str(&entry.payload_json)
            .map_err(|e| format!("mailbox payload is not JSON: {e}")),
    }
}

/// Reclaim leases that expired. Rows still under their attempt budget go back
/// to `pending` (the next claim gets a new fence); exhausted rows become
/// `failed`. The old owner can no longer ack either way.
pub fn recover_expired(
    conn: &Connection,
    project_dir: &str,
    now_ms: i64,
) -> Result<RecoverReport, String> {
    let failed = conn
        .execute(
            "UPDATE agent_mailboxes
                SET state = ?2, lease_owner = NULL, lease_expires_at_ms = NULL,
                    processed_at_ms = ?3, updated_at_ms = ?3,
                    last_error = COALESCE(last_error, 'lease expired')
              WHERE project_dir = ?1 AND state = ?4
                AND lease_expires_at_ms IS NOT NULL AND lease_expires_at_ms < ?3
                AND attempts >= max_attempts",
            params![project_dir, STATE_FAILED, now_ms, STATE_CLAIMED],
        )
        .map_err(|e| format!("fail expired mailbox leases: {e}"))?;
    let reclaimed = conn
        .execute(
            "UPDATE agent_mailboxes
                SET state = ?2, available_at_ms = ?3, lease_owner = NULL,
                    lease_expires_at_ms = NULL, updated_at_ms = ?3,
                    last_error = COALESCE(last_error, 'lease expired')
              WHERE project_dir = ?1 AND state = ?4
                AND lease_expires_at_ms IS NOT NULL AND lease_expires_at_ms < ?3
                AND attempts < max_attempts",
            params![project_dir, STATE_PENDING, now_ms, STATE_CLAIMED],
        )
        .map_err(|e| format!("reclaim expired mailbox leases: {e}"))?;
    Ok(RecoverReport { reclaimed, failed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier, Mutex};

    /// A named shared-cache in-memory database. Each thread opens its own
    /// connection to the same database; the anchor keeps it alive.
    fn shared_db(label: &str) -> (Connection, String) {
        let uri = format!(
            "file:haru-mailbox-{label}-{}?mode=memory&cache=shared",
            uuid::Uuid::new_v4()
        );
        let anchor = Connection::open(&uri).unwrap();
        anchor
            .busy_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        ensure_schema(&anchor).unwrap();
        (anchor, uri)
    }

    fn open(uri: &str) -> Connection {
        let conn = Connection::open(uri).unwrap();
        conn.busy_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        conn
    }

    fn message(project: &str, agent: &str, key: &str) -> NewMailboxMessage {
        NewMailboxMessage::new(
            project,
            agent,
            "child_result",
            serde_json::json!({ "summary": format!("result for {key}") }),
            key,
        )
    }

    fn claim_options(project: &str, agent: &str, owner: &str) -> ClaimOptions {
        ClaimOptions {
            project_dir: project.to_string(),
            agent_id: agent.to_string(),
            owner: owner.to_string(),
            lease_ms: 60_000,
        }
    }

    #[test]
    fn enqueue_is_idempotent_and_never_resurrects() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        let first = enqueue(&conn, &message("/p", "agent", "key"), 1).unwrap();
        assert!(first.inserted);
        let second = enqueue(&conn, &message("/p", "agent", "key"), 2).unwrap();
        assert!(!second.inserted);
        assert_eq!(second.entry.mailbox_id, first.entry.mailbox_id);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_mailboxes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);

        // A terminal row is returned as-is: the key is a permanent identity.
        let mut conn = conn;
        let claim = claim(&mut conn, &claim_options("/p", "agent", "w"), 3)
            .unwrap()
            .unwrap();
        ack(&conn, &claim.mailbox_id, "w", claim.fencing_token, 4).unwrap();
        let third = enqueue(&conn, &message("/p", "agent", "key"), 5).unwrap();
        assert!(!third.inserted);
        assert_eq!(third.entry.state, STATE_PROCESSED);
    }

    #[test]
    fn exactly_one_thread_wins_a_claim() {
        let (anchor, uri) = shared_db("claim");
        enqueue(&anchor, &message("/p", "agent", "key"), 1).unwrap();
        let barrier = Arc::new(Barrier::new(8));
        let winners = Arc::new(Mutex::new(Vec::new()));
        let mut handles = Vec::new();
        for index in 0..8 {
            let uri = uri.clone();
            let barrier = Arc::clone(&barrier);
            let winners = Arc::clone(&winners);
            handles.push(std::thread::spawn(move || {
                let mut conn = open(&uri);
                barrier.wait();
                let claimed = claim(
                    &mut conn,
                    &claim_options("/p", "agent", &format!("worker-{index}")),
                    2,
                )
                .unwrap();
                if let Some(entry) = claimed {
                    winners.lock().unwrap().push(entry);
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let winners = winners.lock().unwrap();
        assert_eq!(winners.len(), 1, "one compare-and-set winner");
        assert_eq!(winners[0].attempts, 1);
        assert_eq!(winners[0].fencing_token, 1);
        drop(anchor);
    }

    #[test]
    fn lease_expiry_reclaims_with_a_new_fence_and_the_stale_owner_cannot_ack() {
        let mut conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        enqueue(&conn, &message("/p", "agent", "key"), 1).unwrap();
        let first = claim(&mut conn, &claim_options("/p", "agent", "a"), 2)
            .unwrap()
            .unwrap();
        // A live lease can be extended before it expires.
        assert!(renew(
            &conn,
            &first.mailbox_id,
            "a",
            first.fencing_token,
            60_000,
            3
        )
        .unwrap());

        let renewed = get(&conn, "/p", &first.mailbox_id).unwrap().unwrap();
        let later = renewed.lease_expires_at_ms.unwrap() + 1;
        let report = recover_expired(&conn, "/p", later).unwrap();
        assert_eq!(report.reclaimed, 1);
        let second = claim(&mut conn, &claim_options("/p", "agent", "b"), later + 1)
            .unwrap()
            .unwrap();
        assert_eq!(second.fencing_token, first.fencing_token + 1);
        assert_eq!(second.lease_owner.as_deref(), Some("b"));
        // The old holder's fence is stale even though it still has the id.
        assert!(!ack(
            &conn,
            &first.mailbox_id,
            "a",
            first.fencing_token,
            later + 2
        )
        .unwrap());
        assert!(ack(
            &conn,
            &second.mailbox_id,
            "b",
            second.fencing_token,
            later + 2
        )
        .unwrap());
    }

    #[test]
    fn an_expired_lease_cannot_ack_or_renew() {
        let mut conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        enqueue(&conn, &message("/p", "agent", "key"), 1).unwrap();
        let entry = claim(
            &mut conn,
            &ClaimOptions {
                project_dir: "/p".into(),
                agent_id: "agent".into(),
                owner: "a".into(),
                lease_ms: 10,
            },
            2,
        )
        .unwrap()
        .unwrap();
        let after = entry.lease_expires_at_ms.unwrap() + 1;
        assert!(!ack(&conn, &entry.mailbox_id, "a", entry.fencing_token, after).unwrap());
        assert!(!renew(
            &conn,
            &entry.mailbox_id,
            "a",
            entry.fencing_token,
            100,
            after
        )
        .unwrap());
    }

    #[test]
    fn retry_backs_off_then_fails_and_cancel_is_terminal() {
        let mut conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        let mut msg = message("/p", "agent", "retry");
        msg.max_attempts = 2;
        enqueue(&conn, &msg, 1).unwrap();
        let policy = RetryPolicy {
            base_delay_ms: 100,
            max_delay_ms: 1_000,
        };
        let first = claim(&mut conn, &claim_options("/p", "agent", "a"), 2)
            .unwrap()
            .unwrap();
        let outcome = nack(
            &conn,
            &first.mailbox_id,
            "a",
            first.fencing_token,
            "transient",
            &policy,
            3,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            outcome,
            NackOutcome::Retried {
                available_at_ms: 103
            }
        );
        // Not claimable before the backoff elapses.
        assert!(claim(&mut conn, &claim_options("/p", "agent", "b"), 102)
            .unwrap()
            .is_none());
        let second = claim(&mut conn, &claim_options("/p", "agent", "b"), 104)
            .unwrap()
            .unwrap();
        assert_eq!(second.attempts, 2);
        let outcome = nack(
            &conn,
            &second.mailbox_id,
            "b",
            second.fencing_token,
            "still broken",
            &policy,
            105,
        )
        .unwrap()
        .unwrap();
        assert_eq!(outcome, NackOutcome::Failed);
        assert_eq!(
            get(&conn, "/p", &second.mailbox_id).unwrap().unwrap().state,
            STATE_FAILED
        );

        enqueue(&conn, &message("/p", "agent", "cancel"), 200).unwrap();
        let third = claim(&mut conn, &claim_options("/p", "agent", "c"), 201)
            .unwrap()
            .unwrap();
        assert!(cancel(&conn, "/p", &third.mailbox_id, 202).unwrap());
        assert!(!ack(&conn, &third.mailbox_id, "c", third.fencing_token, 203).unwrap());
        assert!(!cancel(&conn, "/p", &third.mailbox_id, 204).unwrap());
    }

    #[test]
    fn projects_are_isolated_even_with_the_same_idempotency_key() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        let one = enqueue(&conn, &message("/p1", "agent", "same"), 1).unwrap();
        let two = enqueue(&conn, &message("/p2", "agent", "same"), 2).unwrap();
        assert!(one.inserted && two.inserted);
        assert_ne!(one.entry.mailbox_id, two.entry.mailbox_id);

        assert_eq!(list_pending(&conn, "/p1", "agent", 10).unwrap().len(), 1);
        assert_eq!(list_pending(&conn, "/p2", "agent", 10).unwrap().len(), 1);
        assert!(list_pending(&conn, "/p3", "agent", 10).unwrap().is_empty());
        // A project cannot read or cancel another project's row.
        assert!(get(&conn, "/p2", &one.entry.mailbox_id).unwrap().is_none());
        assert!(!cancel(&conn, "/p2", &one.entry.mailbox_id, 3).unwrap());
    }

    #[test]
    fn no_entry_is_lost_or_delivered_twice_under_threads() {
        let (anchor, uri) = shared_db("drain");
        const MESSAGES: usize = 40;
        for index in 0..MESSAGES {
            enqueue(&anchor, &message("/p", "agent", &format!("key-{index}")), 1).unwrap();
        }
        let delivered = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut handles = Vec::new();
        for worker in 0..6 {
            let uri = uri.clone();
            let delivered = Arc::clone(&delivered);
            handles.push(std::thread::spawn(move || {
                let mut conn = open(&uri);
                loop {
                    let claimed = claim(
                        &mut conn,
                        &claim_options("/p", "agent", &format!("worker-{worker}")),
                        10_000,
                    )
                    .unwrap();
                    let Some(entry) = claimed else {
                        break;
                    };
                    delivered
                        .lock()
                        .unwrap()
                        .push(entry.idempotency_key.clone());
                    assert!(ack(
                        &conn,
                        &entry.mailbox_id,
                        &format!("worker-{worker}"),
                        entry.fencing_token,
                        10_001
                    )
                    .unwrap());
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let delivered = delivered.lock().unwrap();
        assert_eq!(delivered.len(), MESSAGES, "every entry delivered");
        let unique: std::collections::HashSet<_> = delivered.iter().collect();
        assert_eq!(unique.len(), MESSAGES, "no entry delivered twice");
        drop(anchor);
    }

    #[test]
    fn large_payloads_round_trip_through_the_blob_table() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        let big = "x".repeat(MAX_INLINE_PAYLOAD_BYTES + 1);
        let mut msg = message("/p", "agent", "big");
        msg.payload = serde_json::json!({ "text": big });
        let entry = enqueue(&conn, &msg, 1).unwrap().entry;
        assert!(entry.payload_blob_hash.is_some());
        assert!(entry.payload_json.is_empty());
        let payload = load_payload(&conn, &entry).unwrap();
        assert_eq!(payload["text"].as_str().unwrap().len(), big.len());
        // The blob is deduplicated by content.
        let again = enqueue(&conn, &msg, 2).unwrap();
        assert!(!again.inserted);
    }

    #[test]
    fn ensure_schema_adds_delivery_to_a_pre_delivery_table() {
        let conn = Connection::open_in_memory().unwrap();
        // A table shaped like the pre-delivery schema: `CREATE TABLE IF NOT
        // EXISTS` leaves it alone, so `ensure_schema` must add the column.
        conn.execute_batch(
            "CREATE TABLE agent_mailboxes (
                 mailbox_id TEXT PRIMARY KEY,
                 project_dir TEXT NOT NULL,
                 thread_id TEXT,
                 agent_id TEXT NOT NULL,
                 run_id TEXT,
                 direction TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 payload_json TEXT NOT NULL DEFAULT '',
                 payload_blob_hash TEXT,
                 idempotency_key TEXT NOT NULL,
                 state TEXT NOT NULL,
                 attempts INTEGER NOT NULL DEFAULT 0,
                 max_attempts INTEGER NOT NULL DEFAULT 5,
                 available_at_ms INTEGER NOT NULL,
                 lease_owner TEXT,
                 lease_expires_at_ms INTEGER,
                 fencing_token INTEGER NOT NULL DEFAULT 0,
                 last_error TEXT,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 claimed_at_ms INTEGER,
                 processed_at_ms INTEGER,
                 UNIQUE(project_dir, idempotency_key)
             );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agent_mailboxes
               (mailbox_id, project_dir, agent_id, direction, kind, idempotency_key,
                state, available_at_ms, created_at_ms, updated_at_ms)
             VALUES ('mbox-old', '/p', 'agent', 'inbound', 'child_result', 'old', 'pending', 0, 0, 0)",
            [],
        )
        .unwrap();

        ensure_schema(&conn).unwrap();
        // Running it again is a no-op, and the old row reads back as a steer.
        ensure_schema(&conn).unwrap();
        let delivery: String = conn
            .query_row(
                "SELECT delivery FROM agent_mailboxes WHERE mailbox_id = 'mbox-old'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(delivery, DELIVERY_STEER);
    }
}
