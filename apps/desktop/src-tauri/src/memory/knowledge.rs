//! Knowledge facts — the user-facing key/value knowledge store that backs the
//! Knowledge view and the knowledge half of prompt retrieval.
//!
//! # Confidentiality of `knowledge_facts.value`
//!
//! `save_memory_item` writes one user-supplied value to three tables and encrypts
//! only one of them. `pilot_memory` and the derived `memory_embeddings` chunks
//! hold AES-256-GCM ciphertext; this table held the same value *in the clear*,
//! which is no confidentiality at all — a copy of `haru.db`, a backup, or a sync
//! folder disclosed the secret even though the design said it was encrypted.
//!
//! So `value` is sealed on the way in and opened on the way out, with the same
//! legacy tolerance as `retrieval::memory_rag`. `key` deliberately stays in the
//! clear: it is the identifier every other table joins on and the handle the
//! Knowledge view addresses rows by, so sealing it would break lookups without
//! protecting anything — a key is a name (`deploy_target`), not a secret.
//!
//! # Why searching by value is not a `LIKE` any more
//!
//! Three call sites used to run `lower(value) LIKE '%term%'` in SQL. Against
//! ciphertext that predicate matches nothing, and the failure is silent: search
//! returns an empty list, which reads as "no such knowledge" rather than "the
//! index can no longer see inside the column". `search_by_query` below is the
//! single implementation those three sites share, because the alternative —
//! three hand-ported copies of an over-fetch heuristic — drifts apart within a
//! release.
//!
//! # Why `fact_id` is derived rather than minted
//!
//! `store_knowledge_fact` used to mint a fresh `Uuid::new_v4()` while
//! `db::chat::save_memory_item` used `sha256(key)`. `key` is `UNIQUE`, so the
//! two paths fought over the same key with different primary keys: whichever ran
//! second either hit the `UNIQUE (key)` constraint (a hard error, because that
//! statement was a plain `INSERT`) or replaced the row under a different id and
//! left every id held elsewhere — `related_symbols` links, the Knowledge view's
//! selection — pointing at a row that no longer exists. Both paths now derive
//! the id from the key through [`fact_id`], so a key is one row forever and an
//! id means the same thing no matter which writer produced it.
use crate::memory::schema;
use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct KnowledgeFact {
    pub id: String,
    pub key: String,
    pub value: String,
    pub confidence: f64,
    pub source: Option<String>,
    pub related_symbols: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Seal a `value` for storage.
///
/// Named `seal` rather than inlined so that every write into this column goes
/// through one function and the read side has exactly one counterpart to mirror.
fn seal(plain: &str) -> String {
    crate::db::encrypt_content(plain)
}

/// Open a stored `value`, tolerating rows written before it was sealed.
///
/// The fallback is what makes this shippable on an existing database: a row from
/// before the fix is still plaintext. `decrypt_content` passes non-hex text
/// through unchanged, but it *errors* on text that happens to be a long hex
/// string (an API token, a git SHA, a commit id), so `unwrap_or_else` rather
/// than trusting the pass-through — otherwise sealing would corrupt those rows
/// on the first re-save instead of leaving them readable.
fn open(stored: &str) -> String {
    crate::db::decrypt_content(stored).unwrap_or_else(|_| stored.to_string())
}

/// Deterministic `knowledge_facts.id` for a `key`.
///
/// SHA-256 rather than a fresh UUID: the agent write path and the Knowledge-view
/// write path have to land on the same row, or re-saving churns the primary key
/// and every id held elsewhere dangles. `DefaultHasher` is the obvious cheaper
/// choice and is explicitly not stable across Rust releases, so it cannot be
/// persisted in a key column. The `kf_` prefix keeps the derived id
/// distinguishable from the UUIDs that earlier versions wrote, which matters
/// only until each such row is rewritten.
pub fn fact_id(key: &str) -> String {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(key.as_bytes());
    format!("kf_{}", hex::encode(digest))
}

/// Row ? fact, with the value opened.
///
/// Every reader goes through here so that a new call site cannot forget to open
/// and hand ciphertext straight to the UI or to a prompt.
fn read_fact(row: &Row<'_>) -> rusqlite::Result<KnowledgeFact> {
    Ok(KnowledgeFact {
        id: row.get(0)?,
        key: row.get(1)?,
        value: open(&row.get::<_, String>(2)?),
        confidence: row.get(3)?,
        source: row.get(4)?,
        related_symbols: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

const FACT_COLUMNS: &str =
    "id, key, value, confidence, source, related_symbols, created_at, updated_at";

/// Insert or update the fact for `key`, sealing the value.
///
/// The single write path: `store_knowledge_fact` and `db::chat::save_memory_item`
/// both call this, which is what makes "sealed on write" and "one id per key"
/// properties of the table rather than of each individual caller.
///
/// `INSERT OR REPLACE` is load-bearing. `key` is `UNIQUE`, so a legacy row
/// carrying a UUID id would otherwise collide with the derived id we are about
/// to write; SQLite resolves the REPLACE conflict by deleting the conflicting
/// row first, so the UUID row is absorbed rather than duplicated or rejected.
///
/// `created_at` is carried forward and a `None` from the caller means "leave
/// what is there" rather than "erase". The agent path has no opinion about
/// `related_symbols` and passes `None` for it, so treating that as an erasure
/// would silently wipe the Knowledge view's symbol links on every memory save.
pub fn upsert_fact(
    conn: &Connection,
    key: &str,
    value: &str,
    confidence: f64,
    source: Option<&str>,
    related_symbols: Option<&str>,
    now: i64,
) -> Result<KnowledgeFact, String> {
    let id = fact_id(key);

    let existing = conn
        .query_row(
            "SELECT created_at, source, related_symbols FROM knowledge_facts WHERE key = ?1",
            params![key],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .ok();

    let (created_at, source, related_symbols) = match existing {
        Some((created_at, prev_source, prev_symbols)) => (
            created_at,
            source.map(str::to_string).or(prev_source),
            related_symbols.map(str::to_string).or(prev_symbols),
        ),
        None => (
            now,
            source.map(str::to_string),
            related_symbols.map(str::to_string),
        ),
    };

    conn.execute(
        &format!(
            "INSERT OR REPLACE INTO knowledge_facts ({}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            FACT_COLUMNS
        ),
        params![
            id,
            key,
            seal(value),
            confidence,
            source,
            related_symbols,
            created_at,
            now
        ],
    )
    .map_err(|e| format!("upsert_fact failed: {}", e))?;

    Ok(KnowledgeFact {
        id,
        key: key.to_string(),
        value: value.to_string(),
        confidence,
        source,
        related_symbols,
        created_at,
        updated_at: now,
    })
}

/// Fetch the fact for `key`, opening the value. Key lookup needs no `LIKE`, so
/// sealing costs it nothing.
pub fn get_by_key(conn: &Connection, key: &str) -> Result<Option<KnowledgeFact>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {} FROM knowledge_facts WHERE key = ?1",
            FACT_COLUMNS
        ))
        .map_err(|e| format!("get_by_key prepare failed: {}", e))?;
    let mut rows = stmt
        .query_map(params![key], read_fact)
        .map_err(|e| format!("get_by_key query failed: {}", e))?;
    match rows.next() {
        Some(row) => Ok(Some(
            row.map_err(|e| format!("get_by_key row failed: {}", e))?,
        )),
        None => Ok(None),
    }
}

/// Most-recently-updated facts, opened. Ordering is on `updated_at`, a plaintext
/// integer, so the Knowledge view's paging is unaffected by sealing.
pub fn list_recent(
    conn: &Connection,
    limit: usize,
    offset: usize,
) -> Result<Vec<KnowledgeFact>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {} FROM knowledge_facts ORDER BY updated_at DESC LIMIT ?1 OFFSET ?2",
            FACT_COLUMNS
        ))
        .map_err(|e| format!("list_recent prepare failed: {}", e))?;
    let facts = stmt
        .query_map(params![limit as i64, offset as i64], read_fact)
        .map_err(|e| format!("list_recent query failed: {}", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("list_recent collect failed: {}", e))?;
    Ok(facts)
}

/// Facts whose `key` starts with `prefix`, newest first.
///
/// A plain prefix match (no leading wildcard) is the one `LIKE` shape SQLite
/// can answer from `idx_knowledge_key`, so this stays an index range scan
/// rather than a table walk. Used by the preference store, whose records all
/// share the reserved `preference:` namespace and are identified by the rest
/// of the key.
pub fn list_by_key_prefix(
    conn: &Connection,
    prefix: &str,
    limit: usize,
) -> Result<Vec<KnowledgeFact>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {} FROM knowledge_facts
             WHERE key LIKE ?1
             ORDER BY updated_at DESC
             LIMIT ?2",
            FACT_COLUMNS
        ))
        .map_err(|e| format!("list_by_key_prefix prepare failed: {}", e))?;
    let pattern = format!("{}%", prefix);
    let facts = stmt
        .query_map(params![pattern, limit.max(1) as i64], read_fact)
        .map_err(|e| format!("list_by_key_prefix query failed: {}", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("list_by_key_prefix collect failed: {}", e))?;
    Ok(facts)
}

/// How many candidate rows a `search_by_query` pulls per result the caller wants.
///
/// The factor exists because the `LIMIT` can no longer be the last step. It used
/// to be: SQL evaluated `lower(value) LIKE ?1` and only matching rows reached the
/// limit. Sealing moved the value predicate into Rust, so a SQL `LIMIT` now
/// truncates *before* that predicate runs — rows that genuinely match can be cut,
/// and a naive port returns fewer results than were asked for. Fetching
/// `limit * SEARCH_OVERFETCH` candidates and truncating in Rust puts the cut back
/// where it belongs. Eight is generous on a table whose rows are a user's own
/// knowledge base; the residual miss case is a value-matching row ranked below
/// eight times as many key-matching rows of higher confidence.
pub const SEARCH_OVERFETCH: usize = 8;

/// Ceiling on how many rows one search will pull. Bounds the decrypt work a
/// single prompt build can trigger; far above any realistic fact count, and low
/// enough that a pathological table cannot make every retrieval walk the whole
/// table.
pub const SEARCH_SCAN_MAX: usize = 500;

/// Find facts whose key **or** value contains `query`, case-insensitively.
///
/// This is the one implementation the three former `LIKE`-on-value sites share
/// (`search_knowledge`, `retrieve_context` step 5b, `build_memory_layer`). With
/// `value` sealed, SQL cannot express the value half of the predicate at all, so
/// the candidate set is assembled from two clauses:
///
///   * `lower(key) LIKE ?1` — the cheap half, still evaluated by the database
///     against a plaintext column, and the only one that can reach rows ranked
///     below the scan ceiling;
///   * `id IN (SELECT id … ORDER BY confidence DESC LIMIT ?2)` — a bounded
///     confidence-ordered window over the whole table, which is the *only* way to
///     reach a row whose term appears solely in its value.
///
/// The second clause is what stops sealing from becoming a quiet total loss of
/// "find by value": without it, a search for a word that appears only in values
/// returns nothing at all, and nothing in the result set says why.
///
/// Matching semantics live here and nowhere else: the filter is a literal
/// substring test, so a query containing `%` or `_` is treated as text rather
/// than as a SQL `LIKE` wildcard. A search box is not a pattern language, and a
/// wildcard the database honoured but Rust did not would be a silent
/// inconsistency between the two halves.
pub fn search_by_query(
    conn: &Connection,
    query: &str,
    limit: usize,
) -> Result<Vec<KnowledgeFact>, String> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }

    let want = limit.min(SEARCH_SCAN_MAX);
    let fetch = want
        .saturating_mul(SEARCH_OVERFETCH)
        .min(SEARCH_SCAN_MAX.saturating_mul(SEARCH_OVERFETCH));

    let mut stmt = conn
        .prepare(&format!(
            "SELECT {cols} FROM knowledge_facts
             WHERE lower(key) LIKE ?1
                OR id IN (SELECT id FROM knowledge_facts ORDER BY confidence DESC LIMIT ?2)
             ORDER BY confidence DESC",
            cols = FACT_COLUMNS
        ))
        .map_err(|e| format!("search_by_query prepare failed: {}", e))?;

    let like = format!("%{}%", needle);
    let candidates = stmt
        .query_map(params![like, fetch as i64], read_fact)
        .map_err(|e| format!("search_by_query query failed: {}", e))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("search_by_query collect failed: {}", e))?;

    Ok(candidates
        .into_iter()
        .filter(|fact| {
            fact.key.to_lowercase().contains(&needle) || fact.value.to_lowercase().contains(&needle)
        })
        .take(want)
        .collect())
}

#[tauri::command]
pub async fn store_knowledge_fact(
    app_handle: tauri::AppHandle,
    dir: String,
    key: String,
    value: String,
    confidence: Option<f64>,
    source: Option<String>,
    related_symbols: Option<String>,
) -> Result<KnowledgeFact, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = schema::get_memory_db_connection(&app_handle, &dir)?;
        let now = chrono::Utc::now().timestamp_millis();
        upsert_fact(
            &conn,
            &key,
            &value,
            confidence.unwrap_or(1.0),
            source.as_deref(),
            related_symbols.as_deref(),
            now,
        )
    })
    .await
    .map_err(|e| format!("store_knowledge_fact join failed: {}", e))?
}

#[tauri::command]
pub async fn get_knowledge_fact(
    app_handle: tauri::AppHandle,
    dir: String,
    key: String,
) -> Result<Option<KnowledgeFact>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = schema::get_memory_db_connection(&app_handle, &dir)?;
        get_by_key(&conn, &key)
    })
    .await
    .map_err(|e| format!("get_knowledge_fact join failed: {}", e))?
}

#[tauri::command]
pub async fn list_knowledge_facts(
    app_handle: tauri::AppHandle,
    dir: String,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<Vec<KnowledgeFact>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = schema::get_memory_db_connection(&app_handle, &dir)?;
        list_recent(&conn, limit.unwrap_or(50), offset.unwrap_or(0))
    })
    .await
    .map_err(|e| format!("list_knowledge_facts join failed: {}", e))?
}

#[tauri::command]
pub async fn search_knowledge(
    app_handle: tauri::AppHandle,
    dir: String,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<KnowledgeFact>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = schema::get_memory_db_connection(&app_handle, &dir)?;
        search_by_query(&conn, &query, limit.unwrap_or(20))
    })
    .await
    .map_err(|e| format!("search_knowledge join failed: {}", e))?
}

#[tauri::command]
pub async fn delete_knowledge_fact(
    app_handle: tauri::AppHandle,
    dir: String,
    key: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = schema::get_memory_db_connection(&app_handle, &dir)?;
        conn.execute("DELETE FROM knowledge_facts WHERE key = ?1", params![key])
            .map_err(|e| e.to_string())?;
        Ok(())
    })
    .await
    .map_err(|e| format!("delete_knowledge_fact join failed: {}", e))?
}

#[tauri::command]
pub async fn get_knowledge_count(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = schema::get_memory_db_connection(&app_handle, &dir)?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM knowledge_facts", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        Ok(count as usize)
    })
    .await
    .map_err(|e| format!("get_knowledge_count join failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory db");
        crate::db::schema::initialize_all_tables(&conn).expect("init schema");
        conn
    }

    fn count_rows(conn: &Connection, key: &str) -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM knowledge_facts WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .expect("count rows")
    }

    fn raw_value(conn: &Connection, key: &str) -> String {
        conn.query_row(
            "SELECT value FROM knowledge_facts WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .expect("read raw column")
    }

    #[test]
    fn the_column_does_not_hold_the_value_in_the_clear() {
        // The confidentiality property, asserted against the raw column rather
        // than through the accessor — the accessor opening it again would prove
        // nothing about what is on disk.
        let conn = test_conn();
        let secret = "the deploy token is hunter2 and it rotates weekly";

        upsert_fact(
            &conn,
            "deploy_token",
            secret,
            1.0,
            Some("agent"),
            None,
            1_000,
        )
        .expect("upsert");

        let stored = raw_value(&conn, "deploy_token");
        assert_ne!(
            stored, secret,
            "the value must not sit in the column in the clear"
        );
        assert!(
            !stored.contains("hunter2"),
            "no fragment may survive: {stored}"
        );
        assert!(
            !stored.contains("rotates"),
            "the ciphertext must not be a partial echo: {stored}"
        );
        // …and it still reads back as the plaintext, which is the point.
        assert_eq!(
            get_by_key(&conn, "deploy_token")
                .expect("get")
                .expect("some")
                .value,
            secret
        );
    }

    #[test]
    fn the_key_column_stays_readable_because_it_is_the_identifier() {
        // The deliberate half of the design. `key` is what every lookup and
        // join addresses rows by, so sealing it would break the store without
        // protecting a secret — a key names a thing, it is not the thing.
        let conn = test_conn();
        upsert_fact(
            &conn,
            "deploy_target",
            "a value that is not in the key",
            1.0,
            None,
            None,
            1,
        )
        .expect("upsert");

        let stored_key: String = conn
            .query_row(
                "SELECT key FROM knowledge_facts WHERE key = 'deploy_target'",
                [],
                |row| row.get(0),
            )
            .expect("read key column");
        assert_eq!(stored_key, "deploy_target");
    }

    #[test]
    fn a_row_written_before_the_fix_is_still_readable() {
        // The migration property. Failing closed would make every pre-existing
        // knowledge fact unreadable the moment the upgrade landed.
        let conn = test_conn();
        let legacy = "legacy plaintext fact written before sealing";
        conn.execute(
            "INSERT INTO knowledge_facts (id, key, value, confidence, source, related_symbols, created_at, updated_at)
             VALUES (?1, ?2, ?3, 1.0, 'legacy', NULL, 1, 1)",
            params!["7f1c2d64-legacy-uuid", "legacy_key", legacy],
        )
        .expect("insert legacy row");

        assert_eq!(
            get_by_key(&conn, "legacy_key")
                .expect("get")
                .expect("some")
                .value,
            legacy,
            "a pre-fix row must still be readable by key"
        );
        let listed = list_recent(&conn, 50, 0).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(
            listed[0].value, legacy,
            "…and in the Knowledge view listing"
        );
        let found = search_by_query(&conn, "legacy", 20).expect("search");
        assert_eq!(found.len(), 1, "…and it must still be searchable");
        assert_eq!(found[0].value, legacy);
    }

    #[test]
    fn a_legacy_row_whose_value_looks_like_ciphertext_is_still_readable() {
        // `decrypt_content` passes non-hex text through unchanged but *errors* on
        // a long hex string, because that is indistinguishable from a blob it
        // cannot open. Without the `unwrap_or_else` fallback in `open`, sealing
        // would have turned these rows into unreadable garbage on the next save.
        let conn = test_conn();
        let hex_looking = "deadbeefdeadbeefdeadbeef";
        conn.execute(
            "INSERT INTO knowledge_facts (id, key, value, confidence, source, related_symbols, created_at, updated_at)
             VALUES ('kf_x', 'commit_sha', ?1, 1.0, 'user', NULL, 1, 1)",
            params![hex_looking],
        )
        .expect("insert hex-looking row");

        assert!(
            crate::db::decrypt_content(hex_looking).is_err(),
            "the premise of this test"
        );
        assert_eq!(
            get_by_key(&conn, "commit_sha")
                .expect("get")
                .expect("some")
                .value,
            hex_looking,
            "a value that decrypts to an error must fall back to itself"
        );
        assert_eq!(
            search_by_query(&conn, "deadbeef", 20)
                .expect("search")
                .len(),
            1
        );
    }

    #[test]
    fn search_still_finds_a_term_that_only_appears_in_the_value() {
        // The regression this whole design exists to avoid. `key` LIKE alone
        // matches nothing for "hunter2", so if the bounded confidence window
        // were dropped the search would return an empty list and nothing in that
        // empty list would say the index had gone blind.
        let conn = test_conn();
        upsert_fact(
            &conn,
            "notes",
            "the staging deploy token is hunter2",
            0.5,
            None,
            None,
            1,
        )
        .expect("upsert");

        let found = search_by_query(&conn, "hunter2", 20).expect("search");
        assert_eq!(found.len(), 1, "a term only in the value must still match");
        assert_eq!(found[0].key, "notes");
        assert!(found[0].value.contains("hunter2"));
        assert!(search_by_query(&conn, "kubernetes", 20)
            .expect("search")
            .is_empty());
    }

    #[test]
    fn a_key_match_is_not_dropped_by_the_value_filter() {
        // The other direction: the key half must still work, and rows that match
        // on key alone must not be discarded because the value does not contain
        // the term.
        let conn = test_conn();
        upsert_fact(
            &conn,
            "deploy_target",
            "linux with systemd units",
            1.0,
            None,
            None,
            1,
        )
        .expect("upsert");

        let found = search_by_query(&conn, "deploy", 20).expect("search");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "deploy_target");
    }

    #[test]
    fn a_low_confidence_value_match_survives_higher_confidence_key_decoys() {
        // Why the over-fetch exists. The `LIMIT` used to be the last step; it is
        // not any more, because the value predicate now runs in Rust *after* the
        // rows come back. Twenty key-matching decoys outrank the one row that
        // actually matches on value, so a naive port that kept `LIMIT 3` in SQL
        // would truncate the real answer away and report "not found".
        let conn = test_conn();
        for i in 0..20 {
            upsert_fact(
                &conn,
                &format!("config_flag_{i}"),
                &format!("unrelated setting number {i}"),
                0.9,
                None,
                None,
                1,
            )
            .expect("upsert decoy");
        }
        upsert_fact(
            &conn,
            "notes",
            "the staging deploy token is hunter2",
            0.1,
            None,
            None,
            1,
        )
        .expect("upsert target");

        let found = search_by_query(&conn, "config_flag", 3).expect("search");
        assert_eq!(found.len(), 3, "the requested limit is still honoured");
        assert!(found.iter().all(|f| f.key.starts_with("config_flag_")));

        let found = search_by_query(&conn, "hunter2", 3).expect("search");
        assert_eq!(found.len(), 1, "the value match must survive the decoys");
        assert_eq!(found[0].key, "notes");
    }

    #[test]
    fn writing_the_same_key_twice_leaves_exactly_one_row() {
        // The dual-id bug. The agent path and the Knowledge-view path both write
        // this table; when they minted different ids for the same key, the
        // second write either hit `UNIQUE (key)` or replaced the row under a new
        // id and orphaned every id held elsewhere.
        let conn = test_conn();
        let first = upsert_fact(
            &conn,
            "deploy_token",
            "the first value",
            1.0,
            Some("agent"),
            None,
            1_000,
        )
        .expect("first upsert");
        let second = upsert_fact(
            &conn,
            "deploy_token",
            "the second value",
            1.0,
            Some("agent"),
            None,
            2_000,
        )
        .expect("second upsert");

        assert_eq!(count_rows(&conn, "deploy_token"), 1, "one key, one row");
        assert_eq!(first.id, second.id, "the id must not churn across saves");
        assert_eq!(first.id, fact_id("deploy_token"));

        let stored = get_by_key(&conn, "deploy_token")
            .expect("get")
            .expect("some");
        assert_eq!(stored.value, "the second value", "the later write wins");
        assert_eq!(
            stored.created_at, 1_000,
            "created_at must not be reset by a re-save"
        );
        assert_eq!(stored.updated_at, 2_000);
    }

    #[test]
    fn a_legacy_uuid_row_is_absorbed_rather_than_duplicated() {
        // `key` is UNIQUE, so a pre-existing row with a UUID id collides with the
        // derived id this version writes. `INSERT OR REPLACE` resolves that by
        // deleting the conflicting row; a plain `INSERT` (what
        // `store_knowledge_fact` used to do) would have returned a constraint
        // error and the row would have stayed plaintext forever.
        let conn = test_conn();
        conn.execute(
            "INSERT INTO knowledge_facts (id, key, value, confidence, source, related_symbols, created_at, updated_at)
             VALUES ('3f0a9c11-uuid', 'legacy_key', 'stale plaintext', 1.0, 'legacy', NULL, 1, 1)",
            [],
        )
        .expect("insert legacy row");

        upsert_fact(
            &conn,
            "legacy_key",
            "fresh value",
            1.0,
            Some("agent"),
            None,
            5_000,
        )
        .expect("upsert over legacy row");

        assert_eq!(count_rows(&conn, "legacy_key"), 1);
        let ids: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM knowledge_facts WHERE id = '3f0a9c11-uuid'",
                [],
                |row| row.get(0),
            )
            .expect("count legacy ids");
        assert_eq!(ids, 0, "the UUID row must be gone, not coexisting");
        assert_eq!(
            get_by_key(&conn, "legacy_key")
                .expect("get")
                .expect("some")
                .id,
            fact_id("legacy_key")
        );
    }

    #[test]
    fn the_agent_write_path_does_not_erase_knowledge_view_metadata() {
        // `save_memory_item` has nothing to say about `related_symbols` and passes
        // `None`, so treating that as an erasure would silently unlink every
        // symbol the Knowledge view had attached on each agent memory save.
        let conn = test_conn();
        upsert_fact(
            &conn,
            "deploy_token",
            "v1",
            1.0,
            Some("user"),
            Some("deploy.rs::run"),
            1,
        )
        .expect("first upsert");

        let stored = upsert_fact(&conn, "deploy_token", "v2", 1.0, Some("agent"), None, 2)
            .expect("second upsert");
        assert_eq!(stored.related_symbols.as_deref(), Some("deploy.rs::run"));
        assert_eq!(
            stored.source.as_deref(),
            Some("agent"),
            "an explicit source still wins"
        );

        // …and an explicit value still overrides, rather than accumulating.
        let cleared = upsert_fact(&conn, "deploy_token", "v3", 1.0, None, Some("other.rs"), 3)
            .expect("third upsert");
        assert_eq!(cleared.related_symbols.as_deref(), Some("other.rs"));
    }

    #[test]
    fn the_two_write_paths_agree_on_the_id() {
        // The property that makes `save_memory_item` and `store_knowledge_fact`
        // safe to interleave, stated directly rather than left to a comment: both
        // derive from the key, so neither can orphan the other.
        assert_eq!(fact_id("deploy_token"), fact_id("deploy_token"));
        assert_ne!(fact_id("deploy_token"), fact_id("deploy_target"));
        assert!(fact_id("deploy_token").starts_with("kf_"));
        assert_eq!(fact_id("deploy_token").len(), 3 + 64);
    }
}
