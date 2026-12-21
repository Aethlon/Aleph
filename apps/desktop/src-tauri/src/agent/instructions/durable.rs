//! Durable, content-addressed text for compiled instruction revisions.
//!
//! [`SnapshotCache`](super::cache::SnapshotCache) makes an unchanged turn
//! cheap, but it dies with the process. The thread instruction state and the
//! `instructions` transcript markers only stored hashes, so after a restart a
//! revision was identifiable but not re-renderable. This module keeps the text:
//!
//! * `harness_instruction_blobs` - one row per distinct layer text, keyed by its
//!   SHA-256 (`LayerSnapshot::hash`). Identical layers and identical snapshots
//!   are stored once.
//! * `harness_instruction_snapshots` - one manifest per total hash, listing the
//!   ordered `(id, scope, layer hash)` references.
//! * `harness_instruction_revisions` - `revision -> total hash` history. The
//!   revision counter is per process, so a revision is a hint; the total hash
//!   is the durable identity.
//!
//! The tables live in the global database beside `harness_thread_markers` and
//! `harness_thread_instruction_state`, which reference the hashes.
//!
//! Retention is explicit. Nothing in this slice prunes automatically:
//! [`prune_unreferenced`] is called by a policy owner and refuses to touch a
//! blob referenced by instruction state, a retained marker, a retained
//! snapshot manifest, or an extra run reference supplied by the caller.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::layer::{content_hash, InstructionSnapshot, LayerSnapshot};

/// Canonical DDL. `db::schema` calls [`ensure_schema`] on the global database
/// and the unit tests use the same SQL, so they exercise the real tables.
pub const CREATE_SCHEMA_SQL: &str = "\
CREATE TABLE IF NOT EXISTS harness_instruction_blobs (\n\
    hash          TEXT PRIMARY KEY,\n\
    text          TEXT NOT NULL,\n\
    bytes         INTEGER NOT NULL,\n\
    created_at_ms INTEGER NOT NULL\n\
);\n\
CREATE TABLE IF NOT EXISTS harness_instruction_snapshots (\n\
    total_hash    TEXT PRIMARY KEY,\n\
    layers_json   TEXT NOT NULL,\n\
    created_at_ms INTEGER NOT NULL\n\
);\n\
CREATE TABLE IF NOT EXISTS harness_instruction_revisions (\n\
    revision      INTEGER NOT NULL,\n\
    total_hash    TEXT NOT NULL,\n\
    created_at_ms INTEGER NOT NULL,\n\
    PRIMARY KEY (revision, total_hash)\n\
);\n\
CREATE INDEX IF NOT EXISTS idx_harness_instruction_revisions_revision\n\
    ON harness_instruction_revisions (revision, created_at_ms DESC);\n\
CREATE INDEX IF NOT EXISTS idx_harness_instruction_blobs_created\n\
    ON harness_instruction_blobs (created_at_ms);\n";

/// One layer reference inside a snapshot manifest. The text is not copied
/// here: it is addressed by `hash` in `harness_instruction_blobs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LayerRef {
    id: String,
    scope: String,
    hash: String,
}

/// Result of persisting one compiled snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistOutcome {
    pub total_hash: String,
    pub revision: u64,
    /// Layer texts written by this call.
    pub stored_layers: usize,
    /// Layer texts that were already stored under the same hash.
    pub reused_layers: usize,
    /// The snapshot manifest already existed; nothing was rebuilt.
    pub reused_snapshot: bool,
}

/// What an explicit retention pass removed. `blobs_kept` counts blobs that
/// were old enough but still referenced, so a caller can tell "nothing to do"
/// from "everything is protected".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PruneReport {
    pub blobs_deleted: usize,
    pub snapshots_deleted: usize,
    pub revision_refs_deleted: usize,
    pub blobs_kept: usize,
}

/// Explicit retention policy. There is no automatic caller: pruning is a
/// deliberate operation with an age floor and a hard per-pass cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetentionPolicy {
    /// Only rows older than this are eligible.
    pub min_age_ms: i64,
    /// Maximum blobs removed by one call.
    pub max_blobs: usize,
    /// Maximum snapshot manifests removed by one call.
    pub max_snapshots: usize,
    /// Whether unreferenced manifests may be removed. When false, every
    /// manifest keeps its layer blobs resolvable.
    pub prune_snapshots: bool,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            min_age_ms: 30 * 24 * 60 * 60 * 1000,
            max_blobs: 1_000,
            max_snapshots: 100,
            prune_snapshots: false,
        }
    }
}

impl RetentionPolicy {
    pub fn new(min_age_ms: i64, max_blobs: usize) -> Self {
        Self {
            min_age_ms,
            max_blobs,
            ..Self::default()
        }
    }
}

pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(CREATE_SCHEMA_SQL)
        .map_err(|e| format!("create durable instruction tables: {e}"))
}

/// Reject a snapshot whose hashes do not describe its text. A revision is only
/// worth persisting if its identity is true by construction.
fn verify_snapshot(snapshot: &InstructionSnapshot) -> Result<(), String> {
    let mut seen_ids = HashSet::new();
    for layer in &snapshot.layers {
        if layer.hash.trim().is_empty() {
            return Err(format!("instruction layer '{}' has no hash", layer.id));
        }
        let actual = content_hash(&layer.text);
        if actual != layer.hash {
            return Err(format!(
                "instruction layer '{}' hash mismatch: manifest {} but text hashes to {}",
                layer.id, layer.hash, actual
            ));
        }
        if !seen_ids.insert(layer.id.as_str()) {
            return Err(format!("instruction layer '{}' appears twice", layer.id));
        }
    }
    let total = InstructionSnapshot::hash_layers(&snapshot.layers);
    if total != snapshot.total_hash {
        return Err(format!(
            "instruction snapshot hash mismatch: manifest {} but layers hash to {}",
            snapshot.total_hash, total
        ));
    }
    Ok(())
}

fn manifest_json(layers: &[LayerSnapshot]) -> Result<String, String> {
    let refs: Vec<LayerRef> = layers
        .iter()
        .map(|layer| LayerRef {
            id: layer.id.clone(),
            scope: layer.scope.clone(),
            hash: layer.hash.clone(),
        })
        .collect();
    serde_json::to_string(&refs).map_err(|e| format!("serialize instruction manifest: {e}"))
}

fn parse_manifest(raw: &str) -> Result<Vec<LayerRef>, String> {
    serde_json::from_str(raw).map_err(|e| format!("instruction manifest is not readable: {e}"))
}

/// Persist one compiled snapshot inside a caller-owned transaction.
///
/// Used by the marker/instruction-state write path so the revision an
/// inference used and the baseline that references it commit together.
pub fn persist_snapshot_in(
    conn: &Connection,
    snapshot: &InstructionSnapshot,
    now_ms: i64,
) -> Result<PersistOutcome, String> {
    verify_snapshot(snapshot)?;
    let mut stored_layers = 0;
    let mut reused_layers = 0;
    for layer in &snapshot.layers {
        let changed = conn
            .execute(
                "INSERT OR IGNORE INTO harness_instruction_blobs
                   (hash, text, bytes, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4)",
                params![layer.hash, layer.text, layer.text.len() as i64, now_ms],
            )
            .map_err(|e| format!("store instruction blob {}: {e}", layer.hash))?;
        if changed == 1 {
            stored_layers += 1;
            continue;
        }
        let existing: String = conn
            .query_row(
                "SELECT text FROM harness_instruction_blobs WHERE hash = ?1",
                [&layer.hash],
                |row| row.get(0),
            )
            .map_err(|e| format!("read instruction blob {}: {e}", layer.hash))?;
        if existing != layer.text {
            return Err(format!(
                "instruction blob {} already stores different text (hash collision or corruption)",
                layer.hash
            ));
        }
        reused_layers += 1;
    }

    let manifest = manifest_json(&snapshot.layers)?;
    let inserted = conn
        .execute(
            "INSERT OR IGNORE INTO harness_instruction_snapshots
               (total_hash, layers_json, created_at_ms)
             VALUES (?1, ?2, ?3)",
            params![snapshot.total_hash, manifest, now_ms],
        )
        .map_err(|e| format!("store instruction snapshot {}: {e}", snapshot.total_hash))?;

    conn.execute(
        "INSERT OR IGNORE INTO harness_instruction_revisions
           (revision, total_hash, created_at_ms)
         VALUES (?1, ?2, ?3)",
        params![snapshot.revision as i64, snapshot.total_hash, now_ms],
    )
    .map_err(|e| format!("store instruction revision {}: {e}", snapshot.revision))?;

    Ok(PersistOutcome {
        total_hash: snapshot.total_hash.clone(),
        revision: snapshot.revision,
        stored_layers,
        reused_layers,
        reused_snapshot: inserted == 0,
    })
}

/// Persist one compiled snapshot in its own immediate transaction.
pub fn persist_snapshot(
    conn: &mut Connection,
    snapshot: &InstructionSnapshot,
    now_ms: i64,
) -> Result<PersistOutcome, String> {
    ensure_schema(conn)?;
    let txn = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("begin instruction persistence: {e}"))?;
    let outcome = persist_snapshot_in(&txn, snapshot, now_ms)?;
    txn.commit()
        .map_err(|e| format!("commit instruction persistence: {e}"))?;
    Ok(outcome)
}

/// Resolve one layer hash to its exact text. A stored text that no longer
/// hashes to its key is corruption, not a cache miss.
pub fn resolve_layer_text(conn: &Connection, hash: &str) -> Result<Option<String>, String> {
    let text: Option<String> = conn
        .query_row(
            "SELECT text FROM harness_instruction_blobs WHERE hash = ?1",
            [hash],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("read instruction blob {hash}: {e}"))?;
    match text {
        Some(text) => {
            let actual = content_hash(&text);
            if actual != hash {
                return Err(format!(
                    "instruction blob {hash} is corrupt: stored text hashes to {actual}"
                ));
            }
            Ok(Some(text))
        }
        None => Ok(None),
    }
}

fn load_manifest(conn: &Connection, total_hash: &str) -> Result<Option<(String, i64)>, String> {
    conn.query_row(
        "SELECT layers_json, COALESCE(
             (SELECT r.revision FROM harness_instruction_revisions r
               WHERE r.total_hash = s.total_hash
               ORDER BY r.created_at_ms DESC, r.rowid DESC LIMIT 1), 0)
           FROM harness_instruction_snapshots s
          WHERE s.total_hash = ?1",
        [total_hash],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .map_err(|e| format!("read instruction snapshot {total_hash}: {e}"))
}

fn rebuild(
    conn: &Connection,
    total_hash: &str,
    revision: u64,
    manifest: &str,
) -> Result<InstructionSnapshot, String> {
    let refs = parse_manifest(manifest)?;
    let mut layers = Vec::with_capacity(refs.len());
    for layer in refs {
        let text = resolve_layer_text(conn, &layer.hash)?.ok_or_else(|| {
            format!(
                "instruction snapshot {total_hash} references missing blob {} ({})",
                layer.hash, layer.id
            )
        })?;
        layers.push(LayerSnapshot {
            id: layer.id,
            scope: layer.scope,
            hash: layer.hash,
            text,
        });
    }
    let actual = InstructionSnapshot::hash_layers(&layers);
    if actual != total_hash {
        return Err(format!(
            "instruction snapshot {total_hash} is corrupt: manifest layers hash to {actual}"
        ));
    }
    Ok(InstructionSnapshot {
        revision,
        total_hash: total_hash.to_string(),
        layers,
    })
}

/// Load a snapshot by its durable identity, the total hash.
pub fn load_snapshot(
    conn: &Connection,
    total_hash: &str,
) -> Result<Option<InstructionSnapshot>, String> {
    let Some((manifest, revision)) = load_manifest(conn, total_hash)? else {
        return Ok(None);
    };
    rebuild(conn, total_hash, revision as u64, &manifest).map(Some)
}

/// Load the newest snapshot recorded for a revision.
///
/// Revisions are allocated per process, so after a restart a number can name
/// more than one content. The newest row wins; use [`load_snapshot`] when the
/// exact content matters.
pub fn load_snapshot_by_revision(
    conn: &Connection,
    revision: u64,
) -> Result<Option<InstructionSnapshot>, String> {
    let total_hash: Option<String> = conn
        .query_row(
            "SELECT total_hash FROM harness_instruction_revisions
              WHERE revision = ?1
              ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
            [revision as i64],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("read instruction revision {revision}: {e}"))?;
    match total_hash {
        Some(total_hash) => load_snapshot(conn, &total_hash),
        None => Ok(None),
    }
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |row| row.get::<_, i64>(0),
    )
    .map(|exists| exists == 1)
    .map_err(|e| format!("check table {name}: {e}"))
}

/// Collect every total hash and layer hash the retained instruction state and
/// transcript markers point at. `extra` carries references from callers that
/// can see active/suspended runs (their turn claims live in the project DB).
fn referenced_hashes(
    conn: &Connection,
    extra: &HashSet<String>,
) -> Result<(HashSet<String>, HashSet<String>, HashSet<u64>), String> {
    let mut totals: HashSet<String> = HashSet::new();
    let mut layers: HashSet<String> = HashSet::new();
    let mut revisions: HashSet<u64> = HashSet::new();
    totals.extend(extra.iter().cloned());

    if table_exists(conn, "harness_thread_instruction_state")? {
        let mut stmt = conn
            .prepare("SELECT fingerprints FROM harness_thread_instruction_state")
            .map_err(|e| format!("read instruction state references: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let raw: String = row.get(0).map_err(|e| e.to_string())?;
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            let Some(object) = value.as_object() else {
                continue;
            };
            for (key, value) in object {
                let Some(hash) = value.as_str() else {
                    continue;
                };
                if key == "ark.snapshot.total_hash" {
                    totals.insert(hash.to_string());
                } else if key.starts_with("ark.layer.") {
                    layers.insert(hash.to_string());
                }
            }
        }
    }

    if table_exists(conn, "harness_thread_markers")? {
        let mut stmt = conn
            .prepare("SELECT payload FROM harness_thread_markers WHERE kind = 'instructions'")
            .map_err(|e| format!("read instruction marker references: {e}"))?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let raw: String = row.get(0).map_err(|e| e.to_string())?;
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
                continue;
            };
            if let Some(hash) = value.get("total_hash").and_then(|v| v.as_str()) {
                totals.insert(hash.to_string());
            }
            if let Some(revision) = value.get("revision").and_then(|v| v.as_u64()) {
                revisions.insert(revision);
            }
        }
    }

    // A marker written before total hashes were recorded still names a
    // revision; resolve it through the revision history.
    if !revisions.is_empty() {
        let mut stmt = conn
            .prepare(
                "SELECT total_hash FROM harness_instruction_revisions
                  WHERE revision = ?1 ORDER BY created_at_ms DESC",
            )
            .map_err(|e| format!("read revision references: {e}"))?;
        for revision in &revisions {
            let hashes = stmt
                .query_map([*revision as i64], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for hash in hashes {
                totals.insert(hash.map_err(|e| e.to_string())?);
            }
        }
    }

    Ok((totals, layers, revisions))
}

/// Explicit retention pass.
///
/// Run this against the database that holds the instruction state and markers
/// (the global database); references in another database are invisible here.
/// A blob is deleted only when it is older than `policy.min_age_ms`, no
/// retained snapshot manifest references it, no instruction-state row or
/// marker references it (directly or by revision), and `protected` does not
/// name it. Snapshots referenced by state/markers are never removed. At most
/// `policy.max_blobs` blobs and `policy.max_snapshots` manifests are removed
/// per call.
pub fn prune_unreferenced(
    conn: &mut Connection,
    policy: &RetentionPolicy,
    now_ms: i64,
) -> Result<PruneReport, String> {
    prune_unreferenced_protecting(conn, policy, now_ms, &HashSet::new())
}

/// [`prune_unreferenced`] with extra hashes the caller must keep (for example
/// the revisions an active or suspended run is using).
pub fn prune_unreferenced_protecting(
    conn: &mut Connection,
    policy: &RetentionPolicy,
    now_ms: i64,
    protected: &HashSet<String>,
) -> Result<PruneReport, String> {
    ensure_schema(conn)?;
    if policy.max_blobs == 0 && policy.max_snapshots == 0 {
        return Ok(PruneReport::default());
    }
    let cutoff = now_ms.saturating_sub(policy.min_age_ms.max(0));
    let txn = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("begin instruction retention: {e}"))?;
    let (totals, mut layers, _) = referenced_hashes(&txn, protected)?;
    let mut report = PruneReport::default();

    if policy.prune_snapshots && policy.max_snapshots > 0 {
        let candidates = {
            let mut stmt = txn
                .prepare(
                    "SELECT total_hash FROM harness_instruction_snapshots
                      WHERE created_at_ms < ?1 ORDER BY created_at_ms ASC, rowid ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([cutoff], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };
        for total_hash in candidates {
            if report.snapshots_deleted >= policy.max_snapshots {
                break;
            }
            if totals.contains(&total_hash) {
                continue;
            }
            txn.execute(
                "DELETE FROM harness_instruction_snapshots WHERE total_hash = ?1",
                [&total_hash],
            )
            .map_err(|e| e.to_string())?;
            report.revision_refs_deleted += txn
                .execute(
                    "DELETE FROM harness_instruction_revisions WHERE total_hash = ?1",
                    [&total_hash],
                )
                .map_err(|e| e.to_string())?;
            report.snapshots_deleted += 1;
        }
    }

    // Every retained manifest keeps its layers resolvable, plus the layer
    // hashes that state rows name directly.
    {
        let mut stmt = txn
            .prepare("SELECT layers_json FROM harness_instruction_snapshots")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let raw: String = row.get(0).map_err(|e| e.to_string())?;
            if let Ok(refs) = parse_manifest(&raw) {
                for layer in refs {
                    layers.insert(layer.hash);
                }
            }
        }
    }

    let candidates = {
        let mut stmt = txn
            .prepare(
                "SELECT hash FROM harness_instruction_blobs
                  WHERE created_at_ms < ?1 ORDER BY created_at_ms ASC, hash ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([cutoff], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
    };
    for hash in candidates {
        if layers.contains(&hash) {
            report.blobs_kept += 1;
            continue;
        }
        if report.blobs_deleted >= policy.max_blobs {
            break;
        }
        txn.execute(
            "DELETE FROM harness_instruction_blobs WHERE hash = ?1",
            [&hash],
        )
        .map_err(|e| e.to_string())?;
        report.blobs_deleted += 1;
    }

    // Drop revision rows that no longer resolve to a manifest (only when the
    // caller allowed manifest pruning).
    if policy.prune_snapshots {
        let _ = txn.execute(
            "DELETE FROM harness_instruction_revisions
              WHERE total_hash NOT IN (SELECT total_hash FROM harness_instruction_snapshots)",
            [],
        );
    }
    txn.commit()
        .map_err(|e| format!("commit instruction retention: {e}"))?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> (std::path::PathBuf, Connection) {
        let path = std::env::temp_dir().join(format!(
            "haru-instruction-durable-{}.db",
            uuid::Uuid::new_v4()
        ));
        let conn = Connection::open(&path).unwrap();
        ensure_schema(&conn).unwrap();
        (path, conn)
    }

    fn snapshot(revision: u64, layers: &[(&str, &str)]) -> InstructionSnapshot {
        let layers: Vec<LayerSnapshot> = layers
            .iter()
            .map(|(id, text)| LayerSnapshot {
                id: (*id).to_string(),
                scope: "project".to_string(),
                hash: content_hash(text),
                text: (*text).to_string(),
            })
            .collect();
        InstructionSnapshot {
            revision,
            total_hash: InstructionSnapshot::hash_layers(&layers),
            layers,
        }
    }

    #[test]
    fn round_trips_after_reopening_the_database() {
        let (path, mut conn) = temp_db();
        let original = snapshot(
            7,
            &[
                ("L0.policy.safety", "Never print secrets."),
                ("L3.project.AGENTS.md", "Use tabs."),
            ],
        );
        persist_snapshot(&mut conn, &original, 1_000).unwrap();
        drop(conn);

        let reopened = Connection::open(&path).unwrap();
        ensure_schema(&reopened).unwrap();
        let by_hash = load_snapshot(&reopened, &original.total_hash)
            .unwrap()
            .expect("snapshot survives the restart");
        assert_eq!(by_hash.layers, original.layers);
        assert_eq!(by_hash.revision, 7);
        let by_revision = load_snapshot_by_revision(&reopened, 7)
            .unwrap()
            .expect("revision resolves after restart");
        assert_eq!(by_revision.total_hash, original.total_hash);
        assert_eq!(
            resolve_layer_text(&reopened, &original.layers[1].hash).unwrap(),
            Some("Use tabs.".to_string())
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn identical_layers_and_snapshots_are_stored_once() {
        let (_path, mut conn) = temp_db();
        let first = snapshot(
            1,
            &[
                ("L0.policy.safety", "shared text"),
                ("L3.project.one", "one"),
            ],
        );
        let second = snapshot(
            2,
            &[
                ("L0.policy.other", "shared text"),
                ("L3.project.two", "two"),
            ],
        );
        let one = persist_snapshot(&mut conn, &first, 1_000).unwrap();
        assert_eq!(one.stored_layers, 2);
        assert!(!one.reused_snapshot);

        let two = persist_snapshot(&mut conn, &second, 2_000).unwrap();
        assert_eq!(two.stored_layers, 1, "the shared layer is deduplicated");
        assert_eq!(two.reused_layers, 1);

        let again = persist_snapshot(&mut conn, &second, 3_000).unwrap();
        assert!(again.reused_snapshot, "unchanged snapshot is reused");
        assert_eq!(again.stored_layers, 0);
        let blobs: i64 = conn
            .query_row("SELECT COUNT(*) FROM harness_instruction_blobs", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            blobs, 3,
            "two from the first snapshot, one new from the second"
        );
    }

    #[test]
    fn hash_mismatches_are_rejected() {
        let (_path, mut conn) = temp_db();
        let mut bad_layer = snapshot(1, &[("L0.policy.safety", "real text")]);
        bad_layer.layers[0].hash = content_hash("different text");
        assert!(persist_snapshot(&mut conn, &bad_layer, 1_000)
            .unwrap_err()
            .contains("hash mismatch"));

        let mut bad_total = snapshot(1, &[("L0.policy.safety", "real text")]);
        bad_total.total_hash = "not-the-total".to_string();
        assert!(persist_snapshot(&mut conn, &bad_total, 1_000)
            .unwrap_err()
            .contains("snapshot hash mismatch"));

        // A corrupted blob is rejected on read, not returned as text.
        let good = snapshot(2, &[("L0.policy.safety", "real text")]);
        persist_snapshot(&mut conn, &good, 1_000).unwrap();
        conn.execute(
            "UPDATE harness_instruction_blobs SET text = 'tampered' WHERE hash = ?1",
            [&good.layers[0].hash],
        )
        .unwrap();
        assert!(resolve_layer_text(&conn, &good.layers[0].hash).is_err());
    }

    #[test]
    fn retention_never_removes_a_referenced_blob() {
        let (_path, mut conn) = temp_db();
        // The marker/state tables live beside the blobs in the global DB.
        conn.execute_batch(
            "CREATE TABLE harness_thread_markers (
               id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, session_id TEXT,
               kind TEXT NOT NULL, payload TEXT NOT NULL, created_at_ms INTEGER NOT NULL);
             CREATE TABLE harness_thread_instruction_state (
               thread_id TEXT PRIMARY KEY, fingerprints TEXT NOT NULL,
               request_at_ms INTEGER NOT NULL);",
        )
        .unwrap();
        let referenced = snapshot(1, &[("L0.policy.safety", "keep me")]);
        let orphan = snapshot(2, &[("L0.policy.orphan", "delete me")]);
        persist_snapshot(&mut conn, &referenced, 1_000).unwrap();
        persist_snapshot(&mut conn, &orphan, 1_000).unwrap();
        let state = {
            let mut map = serde_json::Map::new();
            map.insert(
                "ark.snapshot.total_hash".to_string(),
                serde_json::json!(referenced.total_hash),
            );
            map.insert(
                format!("ark.layer.{}", referenced.layers[0].id),
                serde_json::json!(referenced.layers[0].hash),
            );
            serde_json::Value::Object(map)
        };
        conn.execute(
            "INSERT INTO harness_thread_instruction_state VALUES ('thread', ?1, 1)",
            [state.to_string()],
        )
        .unwrap();

        let policy = RetentionPolicy {
            min_age_ms: 0,
            max_blobs: 10,
            max_snapshots: 10,
            prune_snapshots: true,
        };
        let report = prune_unreferenced(&mut conn, &policy, 10_000).unwrap();
        assert_eq!(report.snapshots_deleted, 1, "the orphan manifest goes");
        assert_eq!(report.blobs_deleted, 1, "the orphan layer goes");
        assert_eq!(report.blobs_kept, 1);
        assert!(resolve_layer_text(&conn, &referenced.layers[0].hash)
            .unwrap()
            .is_some());
        assert!(load_snapshot(&conn, &referenced.total_hash)
            .unwrap()
            .is_some());
        assert!(resolve_layer_text(&conn, &orphan.layers[0].hash)
            .unwrap()
            .is_none());
    }

    #[test]
    fn retention_honours_an_explicit_run_reference_and_the_age_floor() {
        let (_path, mut conn) = temp_db();
        let in_flight = snapshot(1, &[("L0.policy.safety", "active run")]);
        let young = snapshot(2, &[("L0.policy.young", "too young")]);
        persist_snapshot(&mut conn, &in_flight, 1_000).unwrap();
        persist_snapshot(&mut conn, &young, 9_500).unwrap();

        let protected: HashSet<String> = [in_flight.total_hash.clone()].into_iter().collect();
        let policy = RetentionPolicy {
            min_age_ms: 1_000,
            max_blobs: 10,
            max_snapshots: 10,
            prune_snapshots: true,
        };
        let report = prune_unreferenced_protecting(&mut conn, &policy, 10_000, &protected).unwrap();
        assert_eq!(
            report.blobs_deleted, 0,
            "one is protected, one is too young"
        );
        assert_eq!(report.blobs_kept, 1);
        assert!(load_snapshot(&conn, &in_flight.total_hash)
            .unwrap()
            .is_some());
        assert!(load_snapshot(&conn, &young.total_hash).unwrap().is_some());
    }
}
