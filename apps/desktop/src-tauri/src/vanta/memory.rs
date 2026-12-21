//! Code-aware memories for agents.
//!
//! This is HARU's port of the Vanta memory model: a memory is a durable fact
//! with a kind, a scope, provenance, a confidence, a revision it was written
//! against, and links to the files/symbols it is about. It is deliberately
//! separate from the world: the world is bounded live state, memory is a
//! long-lived knowledge store.
//!
//! The body is sealed with the project content key. The upstream Vanta CLI uses
//! SQLite FTS5 over plaintext; HARU cannot, because the same database already
//! seals memory values and the Knowledge view. Recall therefore decrypts active
//! candidates and ranks them in Rust. Project memory is small enough that this
//! is the right trade, and it keeps the encryption property honest.
//!
//! The invariants carried over from upstream:
//!
//! * writing the same kind/scope/text/source updates the existing record rather
//!   than making a duplicate;
//! * a record keeps every link it was given, not a single "best" symbol;
//! * retraction is a status (`retracted`), never a delete;
//! * scope is a filter, not a fallback: asking for `user` memories does not
//!   silently return repo memories.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::schema::ensure_vanta_tables;

pub const SCOPES: &[&str] = &["session", "repo", "user", "workspace"];
pub const MAX_TEXT_CHARS: usize = 4_000;
pub const MAX_LINKS: usize = 16;

/// Most recent in-scope records one recall decrypts and ranks.
///
/// Ranking is lexical over the (sealed) body, so it happens in Rust after
/// decryption; without a bound, every recall paid for the whole store. A record
/// older than this window is not recalled until it is re-saved (which refreshes
/// `updated_ms`) or the filters narrow the set below the window. A store
/// smaller than the window behaves exactly as an unbounded scan.
pub const RECALL_CANDIDATE_WINDOW: usize = 500;

/// Most ids one batched link query binds. Well under SQLite's
/// `SQLITE_MAX_VARIABLE_NUMBER` (32766 in the bundled build), and the window
/// above means one chunk in practice.
const LINK_BATCH: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryLink {
    pub target_kind: String,
    pub target_id: String,
    pub relation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VantaMemory {
    pub id: String,
    pub kind: String,
    pub scope: String,
    pub scope_id: String,
    pub text: String,
    pub source: String,
    pub source_ref: Option<String>,
    pub confidence: f64,
    pub status: String,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub as_of_revision: u64,
    pub half_life_days: f64,
    pub corroboration: u32,
    pub links: Vec<MemoryLink>,
    /// Set by recall when the record was written against an older revision.
    #[serde(default)]
    pub stale_reason: Option<String>,
    /// Retrieval score; zero when the record was read by id rather than ranked.
    #[serde(default)]
    pub rank: f64,
}

#[derive(Debug, Clone)]
pub struct NewMemory {
    pub text: String,
    pub kind: String,
    pub scope: String,
    pub source: String,
    pub source_ref: Option<String>,
    pub confidence: f64,
    pub links: Vec<MemoryLink>,
}

pub fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

fn seal(text: &str) -> String {
    crate::db::encrypt_content(text)
}

fn unseal(text: &str) -> String {
    // Non-ASCII cannot be ciphertext (`seal` emits ASCII hex), so it is legacy
    // plaintext: return it before the hex decoder slices it by byte index and
    // panics on a multibyte string of even byte length.
    if !text.is_ascii() {
        return text.to_string();
    }
    crate::db::decrypt_content(text).unwrap_or_else(|_| text.to_string())
}

fn memory_id(kind: &str, scope: &str, scope_id: &str, text: &str, source: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(kind.as_bytes());
    hasher.update([0]);
    hasher.update(scope.as_bytes());
    hasher.update([0]);
    hasher.update(scope_id.as_bytes());
    hasher.update([0]);
    hasher.update(text.trim().as_bytes());
    hasher.update([0]);
    hasher.update(source.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn validate(input: &NewMemory, scope_id: &str) -> Result<(), String> {
    let text = input.text.trim();
    if text.is_empty() {
        return Err("vanta_memory remember needs non-empty text".to_string());
    }
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(format!(
            "memory text is longer than {MAX_TEXT_CHARS} characters"
        ));
    }
    if input.kind.trim().is_empty() || input.kind.chars().count() > 40 {
        return Err("memory kind must be 1-40 characters".to_string());
    }
    if !SCOPES.contains(&input.scope.as_str()) {
        return Err(format!("memory scope must be one of {}", SCOPES.join(", ")));
    }
    if input.scope != "user" && scope_id.trim().is_empty() {
        return Err("memory scope_id is required for non-user scopes".to_string());
    }
    if input.links.len() > MAX_LINKS {
        return Err(format!("a memory may carry at most {MAX_LINKS} links"));
    }
    for link in &input.links {
        if link.target_id.trim().is_empty() || link.target_kind.trim().is_empty() {
            return Err("a memory link needs target_kind and target_id".to_string());
        }
    }
    Ok(())
}

/// Write one memory. Repeating the same kind/scope/text/source is idempotent and
/// refreshes provenance instead of creating a duplicate.
pub fn remember(
    conn: &Connection,
    input: NewMemory,
    scope_id: &str,
    revision: u64,
) -> Result<VantaMemory, String> {
    validate(&input, scope_id)?;
    ensure_vanta_tables(conn).map_err(|e| e.to_string())?;
    let text = input.text.trim().to_string();
    let kind = input.kind.trim().to_string();
    let source = if input.source.trim().is_empty() {
        "agent".to_string()
    } else {
        input.source.trim().to_string()
    };
    let id = memory_id(&kind, &input.scope, scope_id, &text, &source);
    let now = now_ms();
    let confidence = input.confidence.clamp(0.0, 1.0);

    // The record and its links are one write: a memory whose link rewrite half
    // applied is a corrupt record, and the readback must see the same snapshot
    // that commits. `unchecked_transaction` keeps the `&Connection` signature.
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("vanta_memory transaction: {e}"))?;

    tx.execute(
        "INSERT INTO vanta_memories
            (id, kind, scope, scope_id, text, source, source_ref, confidence, status,
             created_ms, updated_ms, as_of_revision, half_life_days, corroboration)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'active', ?9, ?9, ?10, 30, ?11)
         ON CONFLICT(id) DO UPDATE SET
            text = excluded.text,
            scope_id = excluded.scope_id,
            source_ref = excluded.source_ref,
            confidence = excluded.confidence,
            updated_ms = excluded.updated_ms,
            as_of_revision = excluded.as_of_revision,
            corroboration = vanta_memories.corroboration + 1",
        params![
            id,
            kind,
            input.scope,
            scope_id,
            seal(&text),
            source,
            input.source_ref,
            confidence,
            now as i64,
            revision as i64,
            1u32,
        ],
    )
    .map_err(|e| format!("vanta_memory write: {e}"))?;

    // Links are part of the record, not a separate best guess. Replace them so
    // re-saving with fewer links does not keep a stale relation.
    tx.execute(
        "DELETE FROM vanta_memory_links WHERE memory_id = ?1",
        params![id],
    )
    .map_err(|e| e.to_string())?;
    for link in &input.links {
        tx.execute(
            "INSERT OR IGNORE INTO vanta_memory_links
                (memory_id, target_kind, target_id, relation)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                id,
                link.target_kind.trim(),
                link.target_id.trim(),
                if link.relation.trim().is_empty() {
                    "about"
                } else {
                    link.relation.trim()
                }
            ],
        )
        .map_err(|e| e.to_string())?;
    }

    let memory = load_one(&tx, &id)?
        .ok_or_else(|| "memory was written but could not be read back".to_string())?;
    tx.commit()
        .map_err(|e| format!("vanta_memory commit: {e}"))?;
    Ok(memory)
}

pub fn load_one(conn: &Connection, id: &str) -> Result<Option<VantaMemory>, String> {
    let row = conn
        .query_row(
            "SELECT id, kind, scope, scope_id, text, source, source_ref, confidence,
                    status, created_ms, updated_ms, as_of_revision, half_life_days, corroboration
             FROM vanta_memories WHERE id = ?1",
            params![id],
            row_to_memory,
        )
        .optional()
        .map_err(|e| e.to_string())?;
    row.map(|mut memory| {
        memory.links = links_for(conn, &memory.id)?;
        Ok(memory)
    })
    .transpose()
}

fn row_to_memory(row: &rusqlite::Row<'_>) -> rusqlite::Result<VantaMemory> {
    let sealed: String = row.get(4)?;
    Ok(VantaMemory {
        id: row.get(0)?,
        kind: row.get(1)?,
        scope: row.get(2)?,
        scope_id: row.get(3)?,
        text: unseal(&sealed),
        source: row.get(5)?,
        source_ref: row.get(6)?,
        confidence: row.get(7)?,
        status: row.get(8)?,
        created_ms: row.get::<_, i64>(9)? as u64,
        updated_ms: row.get::<_, i64>(10)? as u64,
        as_of_revision: row.get::<_, i64>(11)? as u64,
        half_life_days: row.get(12)?,
        corroboration: row.get::<_, i64>(13)? as u32,
        links: Vec::new(),
        stale_reason: None,
        rank: 0.0,
    })
}

fn links_for(conn: &Connection, id: &str) -> Result<Vec<MemoryLink>, String> {
    let mut statement = conn
        .prepare(
            "SELECT target_kind, target_id, relation
             FROM vanta_memory_links WHERE memory_id = ?1
             ORDER BY target_kind, target_id",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map(params![id], |row| {
            Ok(MemoryLink {
                target_kind: row.get(0)?,
                target_id: row.get(1)?,
                relation: row.get(2)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// Links for many memories in one query per chunk of ids, keyed by memory id.
///
/// The recall path needs links for every candidate; calling [`links_for`] once
/// per record was an N+1. Row order is the same `target_kind, target_id` order
/// the per-record query guarantees, so a record's links are identical either
/// way.
fn links_for_many(
    conn: &Connection,
    ids: &[&str],
) -> Result<std::collections::HashMap<String, Vec<MemoryLink>>, String> {
    let mut out: std::collections::HashMap<String, Vec<MemoryLink>> =
        std::collections::HashMap::new();
    for chunk in ids.chunks(LINK_BATCH) {
        if chunk.is_empty() {
            continue;
        }
        let placeholders = std::iter::repeat("?")
            .take(chunk.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT memory_id, target_kind, target_id, relation
             FROM vanta_memory_links
             WHERE memory_id IN ({placeholders})
             ORDER BY memory_id, target_kind, target_id"
        );
        let mut statement = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = statement
            .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    MemoryLink {
                        target_kind: row.get(1)?,
                        target_id: row.get(2)?,
                        relation: row.get(3)?,
                    },
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (memory_id, link) = row.map_err(|e| e.to_string())?;
            out.entry(memory_id).or_default().push(link);
        }
    }
    Ok(out)
}

/// Why a record was stale when it was read. Kept as a separate string so a
/// caller can decide whether to trust the body; it never silently deletes.
pub fn stale_reason(memory: &VantaMemory, current_revision: u64) -> Option<String> {
    if memory.status != "active" {
        return Some(format!("memory is {}", memory.status));
    }
    if current_revision > 0 && memory.as_of_revision > 0 && memory.as_of_revision < current_revision
    {
        return Some(format!(
            "written at revision {}, current revision {}",
            memory.as_of_revision, current_revision
        ));
    }
    None
}

/// Rank memories for a query. Scope and kind are filters; an empty query returns
/// the most recently updated records.
///
/// Only the most recently updated [`RECALL_CANDIDATE_WINDOW`] records in scope
/// are decrypted and ranked: the store is sealed, so ranking cannot happen in
/// SQL, and an unbounded scan made each recall cost the whole memory store.
/// Links are loaded for that window in one batched query rather than one query
/// per record.
pub fn recall(
    conn: &Connection,
    query: &str,
    kind: Option<&str>,
    scope: Option<&str>,
    scope_id: Option<&str>,
    limit: usize,
    include_retracted: bool,
    current_revision: u64,
) -> Result<Vec<VantaMemory>, String> {
    if let Some(scope) = scope {
        if !SCOPES.contains(&scope) {
            return Err(format!("unknown memory scope {scope:?}"));
        }
    }
    ensure_vanta_tables(conn).map_err(|e| e.to_string())?;
    let limit = limit.clamp(1, 50);
    let mut statement = conn
        .prepare(
            "SELECT id, kind, scope, scope_id, text, source, source_ref, confidence,
                    status, created_ms, updated_ms, as_of_revision, half_life_days, corroboration,
                    (SELECT count(*) FROM vanta_retrieval_feedback WHERE memory_id = m.id),
                    (SELECT coalesce(sum(useful), 0) FROM vanta_retrieval_feedback WHERE memory_id = m.id)
             FROM vanta_memories m
             WHERE (?1 = 1 OR status = 'active')
               AND (?2 IS NULL OR kind = ?2)
               AND (?3 IS NULL OR scope = ?3)
               AND (?4 IS NULL OR scope_id = ?4)
             ORDER BY updated_ms DESC
             LIMIT ?5",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map(
            params![
                include_retracted as i64,
                kind,
                scope,
                scope_id,
                RECALL_CANDIDATE_WINDOW as i64
            ],
            |row| {
                let mut memory = row_to_memory(row)?;
                memory.rank = feedback_factor(row.get(14)?, row.get(15)?);
                Ok(memory)
            },
        )
        .map_err(|e| e.to_string())?;
    let mut memories: Vec<VantaMemory> = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let ids: Vec<&str> = memories.iter().map(|memory| memory.id.as_str()).collect();
    let mut links = links_for_many(conn, &ids)?;
    for memory in &mut memories {
        memory.links = links.remove(&memory.id).unwrap_or_default();
    }

    let query = query.trim().to_lowercase();
    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|s| s.chars().count() >= 2)
        .map(str::to_string)
        .collect();
    let now = now_ms() as f64;
    for memory in &mut memories {
        let body = memory.text.to_lowercase();
        let lexical = if terms.is_empty() {
            0.8
        } else {
            let matched = terms
                .iter()
                .filter(|term| body.contains(term.as_str()))
                .count();
            if matched == 0 {
                0.0
            } else {
                matched as f64 / terms.len() as f64 + if body.contains(&query) { 0.25 } else { 0.0 }
            }
        };
        if lexical == 0.0 {
            memory.rank = 0.0;
            continue;
        }
        let age_days = ((now - memory.updated_ms as f64) / 86_400_000.0).max(0.0);
        let recency = 1.0 / (1.0 + age_days / 30.0);
        let decay = if memory.kind == "lesson" {
            0.5f64.powf(age_days / memory.half_life_days.max(1.0))
        } else {
            1.0
        };
        let link_bonus = 1.0 + 0.05 * (memory.links.len().min(5) as f64);
        memory.rank *=
            lexical * (0.5 + memory.confidence.clamp(0.0, 1.0)) * recency * decay * link_bonus;
        let stale = stale_reason(memory, current_revision);
        memory.stale_reason = stale;
    }
    memories.retain(|memory| memory.rank > 0.0);
    memories.sort_by(|a, b| b.rank.total_cmp(&a.rank));
    memories.truncate(limit);
    Ok(memories)
}

/// One explicit usefulness judgement per recalled memory and session. Unknown
/// outcomes (including mere exposure or an unrelated turn failure) are omitted.
pub fn record_retrieval_feedback(
    conn: &Connection,
    memory_id: &str,
    scope: &str,
    scope_id: &str,
    session_id: &str,
    useful: bool,
) -> Result<bool, String> {
    let session_id = session_id.trim();
    if session_id.is_empty() || session_id.len() > 256 {
        return Err("Invalid retrieval feedback session id".into());
    }
    ensure_vanta_tables(conn).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO vanta_retrieval_feedback(memory_id, session_id, useful)
         SELECT id, ?4, ?5 FROM vanta_memories
         WHERE id = ?1 AND scope = ?2 AND scope_id = ?3 AND status = 'active'
         ON CONFLICT(memory_id, session_id) DO UPDATE SET useful = excluded.useful",
        params![memory_id, scope, scope_id, session_id, useful],
    )
    .map(|rows| rows > 0)
    .map_err(|e| e.to_string())
}

// Signed balance with eight neutral pseudo-observations; never displace
// lexical filtering or move the original score by more than ten percent.
fn feedback_factor(samples: i64, useful: i64) -> f64 {
    if samples < 4 {
        return 1.0;
    }
    1.0 + 0.10 * (2 * useful - samples) as f64 / (samples + 8) as f64
}

/// Soft-retract a memory. `false` when the id is unknown.
pub fn forget(conn: &Connection, id: &str) -> Result<bool, String> {
    let changed = conn
        .execute(
            "UPDATE vanta_memories SET status = 'retracted', updated_ms = ?2 WHERE id = ?1",
            params![id, now_ms() as i64],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryCount {
    pub kind: String,
    pub scope: String,
    pub count: usize,
}

/// Memory counts by kind/scope, for the agent's overview.
pub fn tree(conn: &Connection) -> Result<Vec<MemoryCount>, String> {
    ensure_vanta_tables(conn).map_err(|e| e.to_string())?;
    let mut statement = conn
        .prepare(
            "SELECT kind, scope, COUNT(*) FROM vanta_memories
             WHERE status = 'active' GROUP BY kind, scope ORDER BY kind, scope",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok(MemoryCount {
                kind: row.get(0)?,
                scope: row.get(1)?,
                count: row.get::<_, i64>(2)? as usize,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_vanta_tables(&conn).expect("schema");
        conn
    }

    fn input(text: &str, kind: &str, scope: &str) -> NewMemory {
        NewMemory {
            text: text.to_string(),
            kind: kind.to_string(),
            scope: scope.to_string(),
            source: "agent".to_string(),
            source_ref: Some("test".to_string()),
            confidence: 0.9,
            links: Vec::new(),
        }
    }

    #[test]
    fn remember_is_idempotent_and_sealed() {
        let conn = conn();
        let first =
            remember(&conn, input("auth uses PKCE", "fact", "repo"), "/repo", 7).expect("write");
        let second =
            remember(&conn, input("auth uses PKCE", "fact", "repo"), "/repo", 8).expect("rewrite");
        assert_eq!(
            first.id, second.id,
            "the same fact must update, not duplicate"
        );
        assert!(second.corroboration >= 2, "a repeat is corroboration");

        let raw: String = conn
            .query_row(
                "SELECT text FROM vanta_memories WHERE id = ?1",
                params![first.id],
                |row| row.get(0),
            )
            .expect("raw row");
        assert!(
            !raw.contains("PKCE"),
            "memory text must not be plaintext in the DB"
        );
        let loaded = load_one(&conn, &first.id).expect("load").expect("row");
        assert_eq!(loaded.text, "auth uses PKCE");
        assert_eq!(loaded.as_of_revision, 8);
    }

    #[test]
    fn links_survive_and_are_replaced() {
        let conn = conn();
        let mut entry = input("the parser rejects CRLF", "lesson", "repo");
        entry.links = vec![
            MemoryLink {
                target_kind: "file".to_string(),
                target_id: "src/parser.rs".to_string(),
                relation: "about".to_string(),
            },
            MemoryLink {
                target_kind: "symbol".to_string(),
                target_id: "Parser::feed".to_string(),
                relation: "about".to_string(),
            },
        ];
        let written = remember(&conn, entry, "/repo", 1).expect("write");
        assert_eq!(written.links.len(), 2);
        let mut second = input("the parser rejects CRLF", "lesson", "repo");
        second.links = vec![MemoryLink {
            target_kind: "file".to_string(),
            target_id: "src/parser.rs".to_string(),
            relation: "about".to_string(),
        }];
        let rewritten = remember(&conn, second, "/repo", 2).expect("rewrite");
        assert_eq!(
            rewritten.links.len(),
            1,
            "rewriting must not keep removed links"
        );
    }

    #[test]
    fn feedback_is_scoped_deduplicated_and_bounded() {
        let conn = conn();
        let recall_auth = || recall(&conn, "auth", None, None, None, 5, false, 1).unwrap();
        remember(&conn, input("auth callback", "fact", "repo"), "/repo", 1).unwrap();
        let initial = recall_auth().remove(0);
        let record = |scope_id: &str, i: usize, useful| {
            record_retrieval_feedback(&conn, &initial.id, "repo", scope_id, &i.to_string(), useful)
                .unwrap()
        };
        assert!(!record("/other", 0, true));
        for _ in 0..5 {
            assert!(record("/repo", 0, true));
        }
        assert!((recall_auth()[0].rank / initial.rank - 1.0).abs() < 0.001);
        for i in 1..4 {
            assert!(record("/repo", i, true));
        }
        assert!((1.03..1.10).contains(&(recall_auth()[0].rank / initial.rank)));
        for i in 4..36 {
            assert!(record("/repo", i, false));
        }
        assert!((recall_auth()[0].rank / initial.rank - 0.92).abs() < 0.001);
        forget(&conn, &initial.id).unwrap();
        assert!(!record("/repo", 36, true));
    }

    #[test]
    fn recall_ranks_the_relevant_memory_and_filters_scope() {
        let conn = conn();
        remember(
            &conn,
            input("auth uses PKCE with a local callback", "fact", "repo"),
            "/repo",
            1,
        )
        .expect("write");
        remember(
            &conn,
            input("the settings page uses a two-column grid", "fact", "user"),
            "/user",
            1,
        )
        .expect("write");

        let hits = recall(
            &conn,
            "PKCE callback",
            None,
            Some("repo"),
            Some("/repo"),
            5,
            false,
            1,
        )
        .expect("recall");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].text.contains("PKCE"));
        assert!(hits[0].rank > 0.0);

        let user = recall(&conn, "", None, Some("user"), None, 5, false, 1).expect("recall");
        assert_eq!(user.len(), 1);
        assert!(user[0].text.contains("settings"));

        assert!(
            recall(
                &conn,
                "PKCE",
                None,
                Some("workspace"),
                Some("/other"),
                5,
                false,
                1
            )
            .expect("recall")
            .is_empty(),
            "scope is a filter, not a fallback"
        );
    }

    #[test]
    fn forget_retracts_without_deleting() {
        let conn = conn();
        let written =
            remember(&conn, input("temporary fact", "note", "repo"), "/repo", 1).expect("write");
        assert!(forget(&conn, &written.id).expect("forget"));
        assert!(recall(&conn, "", None, None, None, 5, false, 1)
            .expect("recall")
            .is_empty());
        let all = recall(&conn, "", None, None, None, 5, true, 1).expect("recall retracted");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].status, "retracted");
        // Re-writing the same fact does not silently revive a retraction; the
        // status is the decision, and a new fact is a new write.
        remember(&conn, input("temporary fact", "note", "repo"), "/repo", 1).expect("rewrite");
        assert!(recall(&conn, "", None, None, None, 5, false, 1)
            .expect("recall")
            .is_empty());
    }

    #[test]
    fn a_bad_scope_is_refused() {
        let conn = conn();
        assert!(remember(&conn, input("x", "fact", "everything"), "/repo", 1).is_err());
        assert!(recall(&conn, "x", None, Some("everything"), None, 5, false, 1).is_err());
    }

    #[test]
    fn session_scope_does_not_leak_between_sessions() {
        let conn = conn();
        remember(
            &conn,
            input("session one fact", "fact", "session"),
            "session-1",
            1,
        )
        .expect("one");
        remember(
            &conn,
            input("session two fact", "fact", "session"),
            "session-2",
            1,
        )
        .expect("two");
        let one = recall(
            &conn,
            "",
            None,
            Some("session"),
            Some("session-1"),
            5,
            false,
            1,
        )
        .expect("recall");
        assert_eq!(one.len(), 1);
        assert!(one[0].text.contains("session one"));
    }

    #[test]
    fn tree_counts_active_memories() {
        let conn = conn();
        remember(&conn, input("one", "fact", "repo"), "/repo", 1).expect("write");
        remember(&conn, input("two", "lesson", "repo"), "/repo", 1).expect("write");
        let tree = tree(&conn).expect("tree");
        assert!(tree.iter().any(|row| row.kind == "fact" && row.count == 1));
        assert!(tree
            .iter()
            .any(|row| row.kind == "lesson" && row.count == 1));
    }

    /// Insert a row directly so tests can control `updated_ms` (recall orders
    /// the candidate window by it, and `remember` stamps `now_ms`).
    #[allow(clippy::too_many_arguments)]
    fn insert_raw_memory(
        conn: &Connection,
        id: &str,
        kind: &str,
        text: &str,
        scope: &str,
        scope_id: &str,
        updated_ms: i64,
    ) {
        conn.execute(
            "INSERT INTO vanta_memories
                (id, kind, scope, scope_id, text, source, confidence, status,
                 created_ms, updated_ms, as_of_revision, half_life_days, corroboration)
             VALUES (?1, ?2, ?3, ?4, ?5, 'agent', 0.9, 'active', ?6, ?6, 0, 30, 1)",
            params![id, kind, scope, scope_id, seal(text), updated_ms],
        )
        .expect("insert raw memory");
    }

    #[test]
    fn recall_returns_every_link_in_the_per_record_order() {
        let conn = conn();
        let mut entry = input("the parser rejects CRLF", "lesson", "repo");
        entry.links = vec![
            MemoryLink {
                target_kind: "symbol".to_string(),
                target_id: "Parser::feed".to_string(),
                relation: "about".to_string(),
            },
            MemoryLink {
                target_kind: "file".to_string(),
                target_id: "src/parser.rs".to_string(),
                relation: "about".to_string(),
            },
            MemoryLink {
                target_kind: "file".to_string(),
                target_id: "src/lexer.rs".to_string(),
                relation: "mentions".to_string(),
            },
        ];
        let written = remember(&conn, entry, "/repo", 1).expect("write");

        let hits = recall(
            &conn,
            "parser",
            None,
            Some("repo"),
            Some("/repo"),
            5,
            false,
            1,
        )
        .expect("recall");
        assert_eq!(hits.len(), 1);
        let per_record = links_for(&conn, &written.id).expect("per-record links");
        assert_eq!(
            hits[0].links, per_record,
            "the batched query must equal the per-record one"
        );
        let order: Vec<(&str, &str)> = hits[0]
            .links
            .iter()
            .map(|link| (link.target_kind.as_str(), link.target_id.as_str()))
            .collect();
        assert_eq!(
            order,
            vec![
                ("file", "src/lexer.rs"),
                ("file", "src/parser.rs"),
                ("symbol", "Parser::feed"),
            ],
            "links stay ordered by target_kind, target_id"
        );
    }

    #[test]
    fn batched_links_span_more_ids_than_one_chunk() {
        let conn = conn();
        let ids: Vec<String> = (0..(LINK_BATCH + 1)).map(|i| format!("mem-{i}")).collect();
        for id in &ids {
            conn.execute(
                "INSERT INTO vanta_memory_links (memory_id, target_kind, target_id, relation)
                 VALUES (?1, 'file', 'src/lib.rs', 'about')",
                params![id],
            )
            .expect("link");
        }
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let links = links_for_many(&conn, &refs).expect("batched links");
        assert_eq!(links.len(), ids.len(), "every chunk's rows are collected");
        assert!(links.values().all(|links| links.len() == 1));
    }

    #[test]
    fn recall_only_reads_the_candidate_window() {
        let conn = conn();
        // The one record this query matches is the oldest, beyond the window.
        insert_raw_memory(
            &conn,
            "oldest-needle",
            "needle",
            "the needle fact",
            "repo",
            "/repo",
            0,
        );
        for i in 0..RECALL_CANDIDATE_WINDOW {
            insert_raw_memory(
                &conn,
                &format!("filler-{i}"),
                "fact",
                &format!("filler memory {i}"),
                "repo",
                "/repo",
                (i + 1) as i64,
            );
        }

        assert!(
            recall(
                &conn,
                "needle",
                None,
                Some("repo"),
                Some("/repo"),
                5,
                false,
                1
            )
            .expect("recall")
            .is_empty(),
            "a record older than the window is not recalled"
        );

        // Filters run before the window, so narrowing the set finds it.
        let by_kind = recall(
            &conn,
            "needle",
            Some("needle"),
            Some("repo"),
            Some("/repo"),
            5,
            false,
            1,
        )
        .expect("recall by kind");
        assert_eq!(by_kind.len(), 1);
        assert_eq!(by_kind[0].id, "oldest-needle");

        // Re-saving refreshes updated_ms, which is the documented way back in.
        conn.execute(
            "UPDATE vanta_memories SET updated_ms = ?2 WHERE id = ?1",
            params!["oldest-needle", (RECALL_CANDIDATE_WINDOW + 10) as i64],
        )
        .expect("refresh updated_ms");
        assert_eq!(
            recall(
                &conn,
                "needle",
                None,
                Some("repo"),
                Some("/repo"),
                5,
                false,
                1
            )
            .expect("recall")
            .len(),
            1
        );
    }

    #[test]
    fn a_failed_link_write_rolls_back_the_memory() {
        let conn = conn();
        conn.execute_batch(
            "CREATE TRIGGER fail_links BEFORE INSERT ON vanta_memory_links
             BEGIN SELECT RAISE(ABORT, 'link boom'); END;",
        )
        .expect("trigger");
        let mut entry = input("must not survive", "fact", "repo");
        entry.links = vec![MemoryLink {
            target_kind: "file".to_string(),
            target_id: "src/lib.rs".to_string(),
            relation: "about".to_string(),
        }];

        assert!(remember(&conn, entry, "/repo", 1).is_err());
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM vanta_memories", [], |row| row.get(0))
            .expect("count");
        assert_eq!(
            rows, 0,
            "the memory row must roll back with its failed link"
        );
    }

    #[test]
    fn a_legacy_multibyte_body_is_read_not_panicked_on() {
        let conn = conn();
        // Even-length multibyte plaintext used to reach the hex decoder's byte
        // slicing and panic on a non-char-boundary. It is legacy plaintext, not
        // ciphertext (ciphertext is ASCII hex).
        conn.execute(
            "INSERT INTO vanta_memories
                (id, kind, scope, scope_id, text, source, confidence, status,
                 created_ms, updated_ms, as_of_revision, half_life_days, corroboration)
             VALUES ('legacy', 'fact', 'repo', '/repo', '日本', 'agent', 0.9, 'active',
                     1, 1, 0, 30, 1)",
            [],
        )
        .expect("legacy row");

        let hits = recall(&conn, "", None, Some("repo"), Some("/repo"), 5, false, 1)
            .expect("recall must not panic");
        assert!(hits
            .iter()
            .any(|memory| memory.id == "legacy" && memory.text == "日本"));
    }
}
