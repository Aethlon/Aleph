//! The `vanta_*` world tables, which VANTA declares and never creates.
//!
//! `vanta_core::tables` names eighteen tables. `vanta-index`'s `SCHEMA_SQL`
//! creates nine of them — the index half (`vanta_files`, `vanta_symbols`,
//! `vanta_edges`, `vanta_fingerprints`, `vanta_channels`, `vanta_revisions`,
//! `vanta_changes`, `vanta_domains`, `vanta_meta`) — and the other nine are the
//! *world* half, owned by `vanta-world`, which is in-memory only. There is no
//! store behind it, so a restart currently loses every agent, claim, rule and
//! event.
//!
//! This module supplies the DDL for that half. It is deliberately **HARU's**
//! schema rather than a second copy of VANTA's, because the shapes are HARU's:
//! the columns are the ones the service layer reads and writes, in the naming
//! style of `db::schema` (snake_case, `_ms` suffix for epoch milliseconds,
//! `_json` suffix for serialised payloads), and they are created in the *project*
//! database next to HARU's other ~60 tables rather than in the separate
//! `vanta-index` store file. That keeps the world in the same transaction
//! boundary as the harness state that reads it, which is the property the
//! coordinator actually needs — a claim and the session that took it must be
//! able to commit together.
//!
//! Additive only. `ensure_vanta_tables` is `CREATE TABLE IF NOT EXISTS` plus
//! `CREATE INDEX IF NOT EXISTS`, so running it against a database that already
//! has these tables is a no-op rather than a destructive redefinition, and
//! `migrate_vanta` only ever *adds* a column, guarded by `PRAGMA table_info`.
//!
//! Foreign keys are declared as intent and are **not** enforced by SQLite unless
//! the connection has `PRAGMA foreign_keys = ON` — which `db::schema` does set
//! for the project database, but a bare `Connection::open` does not. A dangling
//! `vanta_query_deps.query_id` is therefore possible on an unmanaged connection,
//! and reads here treat a missing parent as a miss rather than as an error.

use rusqlite::{Connection, OptionalExtension};

/// Additive column additions applied by [`migrate_vanta`], as
/// `(table, column, declaration)`.
///
/// The create statements above already contain these columns, so on a fresh
/// database this list is a no-op. It exists for a database written by a build
/// that predates the column, and — more importantly — it is the pattern every
/// future column change has to follow: append here, never rewrite the DDL.
const VANTA_COLUMN_MIGRATIONS: &[(&str, &str, &str)] = &[
    ("vanta_agents", "capabilities", "TEXT NOT NULL DEFAULT '[]'"),
    ("vanta_agents", "limits_json", "TEXT"),
    ("vanta_agents", "working_dir", "TEXT NOT NULL DEFAULT ''"),
    ("vanta_agents", "profile_json", "TEXT"),
    ("vanta_claims", "path", "TEXT"),
    ("vanta_claims", "reason", "TEXT"),
    ("vanta_events", "revision", "INTEGER"),
    ("vanta_events", "is_fact", "INTEGER NOT NULL DEFAULT 1"),
    ("vanta_events", "recorded_ms", "INTEGER NOT NULL DEFAULT 0"),
    ("vanta_queries", "fingerprint", "INTEGER NOT NULL DEFAULT 0"),
    ("vanta_queries", "payload_json", "TEXT"),
    (
        "vanta_queries",
        "cache_outcome",
        "TEXT NOT NULL DEFAULT 'fresh'",
    ),
    ("vanta_rules", "detail", "TEXT"),
    ("vanta_tasks", "assignee", "TEXT"),
    ("vanta_tasks", "updated_ms", "INTEGER NOT NULL DEFAULT 0"),
];

/// Create the world tables and their indexes if they are absent.
///
/// Nine are the `vanta_core::tables` world half; three more are HARU's
/// code-aware knowledge tables (`vanta_memories`, `vanta_memory_links`,
/// `vanta_notes`). Every statement is `IF NOT EXISTS`, so this is safe to call
/// on every connection checkout and safe to call twice in a row.
/// It is *not* a migration — a table that exists with the wrong shape is left
/// exactly as it is, and [`migrate_vanta`] is what brings it forward.
pub fn ensure_vanta_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(WORLD_TABLES_SQL)
}

/// Add any column listed in [`VANTA_COLUMN_MIGRATIONS`] that the table is
/// missing.
///
/// Separate from [`ensure_vanta_tables`] because the two answer different
/// questions: this one may only *add*, and it must run after the tables exist.
/// Every statement is guarded by `PRAGMA table_info`, so it is idempotent, and
/// it never drops or rewrites a column — a build that needs a different shape
/// adds a column rather than changing one.
pub fn migrate_vanta(conn: &Connection) -> rusqlite::Result<()> {
    for (table, column, decl) in VANTA_COLUMN_MIGRATIONS {
        if table_exists(conn, table)? && !column_exists(conn, table, column)? {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))?;
        }
    }
    Ok(())
}

/// Create and migrate in one call, which is what every caller actually wants.
pub fn init_vanta_tables(conn: &Connection) -> rusqlite::Result<()> {
    ensure_vanta_tables(conn)?;
    migrate_vanta(conn)
}

/// Whether a table is present. `sqlite_master` rather than a bare `SELECT`,
/// because a query against a missing table is an error and this has to be a
/// question with an answer.
fn table_exists(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    let found: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

/// The columns a table has, in declaration order.
fn table_columns(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    if !table_exists(conn, table)? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(names)
}

/// Whether a column is present. A missing table reads as "no columns", so a
/// migration for a table that was never created is skipped rather than failing.
fn column_exists(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    Ok(table_columns(conn, table)?
        .iter()
        .any(|c| c.eq_ignore_ascii_case(column)))
}

/// Every `vanta_*` table present in a database, sorted.
///
/// Diagnostic helper: a database that is missing one of these is a database
/// whose world will be silently lost on restart, and that is not the kind of
/// thing a user should have to discover by losing it.
pub fn existing_vanta_tables(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'vanta_%' ORDER BY name",
    )?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(names)
}

/// Every table `vanta_core::tables` names, which is the contract these nine
/// complete. Exposed so `db::schema`'s Vanta section and the tests can both
/// assert against the engine's own list rather than a copy of it.
pub fn declared_vanta_tables() -> Vec<&'static str> {
    vanta_core::tables::ALL.to_vec()
}

/// The declared tables the index store already creates, and which this module
/// therefore must *not* define.
pub fn index_owned_tables() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = vec![
        vanta_core::tables::META,
        vanta_core::tables::FILES,
        vanta_core::tables::SYMBOLS,
        vanta_core::tables::EDGES,
        vanta_core::tables::FINGERPRINTS,
        vanta_core::tables::CHANNELS,
        vanta_core::tables::REVISIONS,
        vanta_core::tables::CHANGES,
        vanta_core::tables::DOMAINS,
    ];
    out.sort_unstable();
    out
}

/// The declared tables that nothing creates until this module does.
pub fn world_only_tables() -> Vec<&'static str> {
    let index_owned = index_owned_tables();
    let mut out: Vec<&'static str> = declared_vanta_tables()
        .into_iter()
        .filter(|t| !index_owned.contains(t))
        .collect();
    out.sort_unstable();
    out
}

/// The world-half DDL.
///
/// Column choices worth stating, because each is a decision and not a default:
///
/// * `vanta_agents.capabilities` is a JSON array of `Capability::as_str`, not a
///   join table. A capability set is read whole on every tool check and written
///   whole on every profile change; a join table would turn one row read into
///   five and gain nothing, since the set is small, bounded and never queried by
///   membership across agents.
/// * `vanta_claims.path` duplicates the resource id deliberately. The id is the
///   identity and the path is the human-readable face of it, and a claim outlives
///   the indexing pass that minted its id — a claim on a file that was never
///   indexed has a path and a synthesised id, and a coordinator reading the
///   conflict list needs the path.
/// * `vanta_events.seq` is the `EventLog` sequence number, so a consumer can tell
///   "nothing happened" from "this event aged out of the ring" — exactly the
///   distinction `EventLog::dropped` exists to make in memory.
/// * `vanta_queries` keeps the package's fingerprint and cache outcome but not
///   its body. A package is re-derivable from the store; a *fingerprint* is not,
///   and it is what the cutoff check compares against.
const WORLD_TABLES_SQL: &str = r#"
-- Which grammar produced which fingerprint, and whether it was accepted.
CREATE TABLE IF NOT EXISTS vanta_grammars (
    language     TEXT PRIMARY KEY,
    grammar_ver  TEXT NOT NULL DEFAULT '',
    abi          INTEGER NOT NULL DEFAULT 0,
    digest       TEXT NOT NULL DEFAULT '',
    rejected     INTEGER NOT NULL DEFAULT 0,
    reason       TEXT,
    activated_ms INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;

-- One row per compiled ContextPackage: what was asked, what it cost, and the
-- fingerprint the cutoff check compares a recompile against. The package body
-- is deliberately absent; it is derived, this is not.
CREATE TABLE IF NOT EXISTS vanta_queries (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    query        TEXT NOT NULL,
    revision     INTEGER NOT NULL DEFAULT 0,
    fingerprint  INTEGER NOT NULL DEFAULT 0,
    approx_tokens INTEGER NOT NULL DEFAULT 0,
    entities_read INTEGER NOT NULL DEFAULT 0,
    cache_outcome TEXT NOT NULL DEFAULT 'fresh',
    compiled_ms  INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_vanta_queries_query ON vanta_queries(query);
CREATE INDEX IF NOT EXISTS idx_vanta_queries_revision ON vanta_queries(revision);

-- The dependency set of a compiled package, which is what a later commit has to
-- re-validate. (entity, kind) is deliberate: the same integer can be a file id
-- or a symbol id depending on which allocator minted it, so the kind is part of
-- the key rather than an attribute looked up later.
CREATE TABLE IF NOT EXISTS vanta_query_deps (
    query_id INTEGER NOT NULL REFERENCES vanta_queries(id) ON DELETE CASCADE,
    entity   INTEGER NOT NULL,
    kind     TEXT NOT NULL DEFAULT 'symbol',
    PRIMARY KEY (query_id, entity, kind)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_vanta_query_deps_entity ON vanta_query_deps(entity);

-- Agents as the harness sees them: the identity and role VANTA's world holds,
-- plus the policy only HARU has (capabilities, limits, working directory) and
-- the twelve-state lifecycle that collapses into VANTA's four.
CREATE TABLE IF NOT EXISTS vanta_agents (
    agent_id     TEXT PRIMARY KEY,
    role         TEXT NOT NULL DEFAULT '',
    lifecycle    TEXT NOT NULL DEFAULT 'created',
    capabilities TEXT NOT NULL DEFAULT '[]',
    limits_json  TEXT,
    profile_json TEXT,
    working_dir  TEXT NOT NULL DEFAULT '',
    registered_ms INTEGER NOT NULL DEFAULT 0,
    last_seen_ms INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_vanta_agents_lifecycle ON vanta_agents(lifecycle);
CREATE INDEX IF NOT EXISTS idx_vanta_agents_role ON vanta_agents(role);

-- Units of work. The id comes from the world and is never reused, so a stale
-- package naming task 7 cannot resolve to different work.
CREATE TABLE IF NOT EXISTS vanta_tasks (
    task_id    INTEGER PRIMARY KEY,
    summary    TEXT NOT NULL DEFAULT '',
    assignee   TEXT,
    state      TEXT NOT NULL DEFAULT 'pending',
    created_ms INTEGER NOT NULL DEFAULT 0,
    updated_ms INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_vanta_tasks_assignee ON vanta_tasks(assignee);
CREATE INDEX IF NOT EXISTS idx_vanta_tasks_state ON vanta_tasks(state);

-- Code-aware memories (the Vanta memory layer). `text` is sealed with the
-- project's content key, so recall decrypts candidates in Rust instead of using
-- an FTS index over plaintext: the security property wins over the index.
CREATE TABLE IF NOT EXISTS vanta_memories (
    id            TEXT PRIMARY KEY,
    kind          TEXT NOT NULL,
    scope         TEXT NOT NULL,
    scope_id      TEXT NOT NULL,
    text          TEXT NOT NULL,
    source        TEXT NOT NULL,
    source_ref    TEXT,
    confidence    REAL NOT NULL DEFAULT 1.0,
    status        TEXT NOT NULL DEFAULT 'active',
    created_ms    INTEGER NOT NULL DEFAULT 0,
    updated_ms    INTEGER NOT NULL DEFAULT 0,
    as_of_revision INTEGER NOT NULL DEFAULT 0,
    half_life_days REAL NOT NULL DEFAULT 30,
    corroboration INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS idx_vanta_memories_scope ON vanta_memories(scope, scope_id);
CREATE INDEX IF NOT EXISTS idx_vanta_memories_kind ON vanta_memories(kind);
CREATE INDEX IF NOT EXISTS idx_vanta_memories_status ON vanta_memories(status);
-- The recall read: filter by scope/scope_id and status, then take the newest
-- window by updated_ms. Without it the window sort scans every memory row.
CREATE INDEX IF NOT EXISTS idx_vanta_memories_scope_status
    ON vanta_memories(scope, scope_id, status, updated_ms DESC);

CREATE TABLE IF NOT EXISTS vanta_retrieval_feedback (
    memory_id TEXT NOT NULL REFERENCES vanta_memories(id) ON DELETE CASCADE,
    session_id TEXT NOT NULL,
    useful INTEGER NOT NULL CHECK(useful IN (0,1)),
    PRIMARY KEY(memory_id, session_id)
);
CREATE TRIGGER IF NOT EXISTS vanta_feedback_window
AFTER INSERT ON vanta_retrieval_feedback BEGIN
    DELETE FROM vanta_retrieval_feedback WHERE rowid IN (
        SELECT rowid FROM vanta_retrieval_feedback WHERE memory_id = NEW.memory_id
        ORDER BY rowid DESC LIMIT -1 OFFSET 32
    );
END;

CREATE TABLE IF NOT EXISTS vanta_memory_links (
    memory_id   TEXT NOT NULL,
    target_kind TEXT NOT NULL,
    target_id   TEXT NOT NULL,
    relation    TEXT NOT NULL,
    PRIMARY KEY (memory_id, target_kind, target_id, relation)
);
CREATE INDEX IF NOT EXISTS idx_vanta_memory_links_target
    ON vanta_memory_links(target_kind, target_id);

-- Commit-able, code-attached notes. The markdown under `.vanta/notes` is the
-- review surface; this table is the authority for identity and staleness.
CREATE TABLE IF NOT EXISTS vanta_notes (
    id           INTEGER PRIMARY KEY,
    kind         TEXT NOT NULL DEFAULT 'note',
    file         TEXT NOT NULL,
    symbol       TEXT,
    revision     INTEGER NOT NULL DEFAULT 0,
    evidence     TEXT NOT NULL DEFAULT '',
    author       TEXT NOT NULL DEFAULT '',
    confidence   REAL NOT NULL DEFAULT 0,
    body         TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    file_hash    TEXT NOT NULL,
    status       TEXT NOT NULL DEFAULT 'active',
    path         TEXT NOT NULL,
    updated_ms   INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_vanta_notes_file ON vanta_notes(file);
CREATE INDEX IF NOT EXISTS idx_vanta_notes_status ON vanta_notes(status);

-- Pins on graph nodes, written by both the person in the Graph panel and the
-- agent through `vanta op=graph_note`. Subject fields are denormalised: a note
-- must still name its node when the node falls outside the bounded graph slice.
CREATE TABLE IF NOT EXISTS vanta_graph_notes (
    id         INTEGER PRIMARY KEY,
    node_id    TEXT NOT NULL,
    label      TEXT NOT NULL DEFAULT '',
    file       TEXT,
    line       INTEGER,
    kind       TEXT NOT NULL DEFAULT 'note',
    body       TEXT NOT NULL,
    author     TEXT NOT NULL DEFAULT 'user',
    status     TEXT NOT NULL DEFAULT 'open',
    created_ms INTEGER NOT NULL DEFAULT 0,
    updated_ms INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_vanta_graph_notes_node ON vanta_graph_notes(node_id);
CREATE INDEX IF NOT EXISTS idx_vanta_graph_notes_status ON vanta_graph_notes(status);

-- Advisory file/symbol reservations. A crashed agent must not hold a file
-- forever, so expiry is a wall-clock TTL in milliseconds rather than a revision,
-- and an expired row is ignored by every read here.
CREATE TABLE IF NOT EXISTS vanta_claims (
    agent       TEXT NOT NULL,
    resource    INTEGER NOT NULL,
    path        TEXT,
    reason      TEXT,
    acquired_ms INTEGER NOT NULL DEFAULT 0,
    expires_ms  INTEGER,
    PRIMARY KEY (agent, resource)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_vanta_claims_resource ON vanta_claims(resource);
CREATE INDEX IF NOT EXISTS idx_vanta_claims_expires ON vanta_claims(expires_ms);
CREATE INDEX IF NOT EXISTS idx_vanta_claims_agent ON vanta_claims(agent);

-- Scoped constraints the world observes and reports but never enforces. `detail`
-- is a free-form parameter whose meaning is the rule kind's (a tool allow-list, a
-- test command, a file count), so it is TEXT and not a number.
CREATE TABLE IF NOT EXISTS vanta_rules (
    kind       TEXT NOT NULL,
    scope      TEXT NOT NULL,
    detail     TEXT,
    created_ms INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (kind, scope)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_vanta_rules_scope ON vanta_rules(scope);

-- The durable tail of the in-memory EventLog. `seq` is the log's own monotonic
-- sequence, not a rowid, so an event that aged out of the ring is still
-- distinguishable from one that never happened. `is_fact` is 0 for the three
-- judgement events (classified / context_reused / context_invalidated) because
-- a wrong fact corrupts derived state while a wrong judgement is merely unhelpful.
CREATE TABLE IF NOT EXISTS vanta_events (
    seq         INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    revision    INTEGER,
    is_fact     INTEGER NOT NULL DEFAULT 1,
    payload_json TEXT NOT NULL DEFAULT '{}',
    recorded_ms INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_vanta_events_name ON vanta_events(name);
CREATE INDEX IF NOT EXISTS idx_vanta_events_revision ON vanta_events(revision);

-- Decaying per-directory activity. Lives here rather than in config.toml, which
-- is app-global and has previously grown to 160 MB - not a place for counters
-- that change on every keystroke. Column names are vanta_core::ActivityScore's
-- field names so the round trip is a field-for-field read.
CREATE TABLE IF NOT EXISTS vanta_activity (
    path         TEXT PRIMARY KEY,
    opens        INTEGER NOT NULL DEFAULT 0,
    edits        INTEGER NOT NULL DEFAULT 0,
    queries      INTEGER NOT NULL DEFAULT 0,
    agent_reads  INTEGER NOT NULL DEFAULT 0,
    dependents   INTEGER NOT NULL DEFAULT 0,
    last_seen_ms INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_vanta_activity_tier ON vanta_activity(agent_reads, edits);
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> Connection {
        Connection::open_in_memory().expect("in-memory connection")
    }

    #[test]
    fn the_world_tables_are_created() {
        let conn = memory();
        ensure_vanta_tables(&conn).expect("ensure");
        for table in [
            "vanta_grammars",
            "vanta_queries",
            "vanta_query_deps",
            "vanta_agents",
            "vanta_tasks",
            "vanta_claims",
            "vanta_rules",
            "vanta_events",
            "vanta_activity",
            "vanta_memories",
            "vanta_memory_links",
            "vanta_notes",
            "vanta_graph_notes",
        ] {
            assert!(
                table_exists(&conn, table).expect("query"),
                "{table} was not created"
            );
        }
    }

    #[test]
    fn the_world_tables_complete_what_vanta_declares() {
        // The list in `vanta_core::tables` is the contract. Everything in it that
        // the index store does not own has to exist here, or the world is memory
        // only and says so nowhere.
        let owned = index_owned_tables();
        let world = world_only_tables();
        assert_eq!(
            world.len(),
            9,
            "9 declared tables have no creator; got {:?}",
            world
        );
        assert!(!owned.contains(&"vanta_agents"));
        assert!(world.contains(&"vanta_claims"));
        assert!(world.contains(&"vanta_rules"));
        assert!(world.contains(&"vanta_events"));
    }

    #[test]
    fn created_tables_do_not_collide_with_the_index_half() {
        // Both halves live in one project database, so an overlapping CREATE
        // would silently redefine the index tables for a fresh workspace.
        let conn = memory();
        ensure_vanta_tables(&conn).expect("ensure");
        let existing = existing_vanta_tables(&conn).expect("list");
        for table in index_owned_tables() {
            assert!(
                !existing.contains(&table.to_string()),
                "{table} belongs to the index store, not the world"
            );
        }
    }

    #[test]
    fn ensure_is_idempotent() {
        // Called on every connection checkout, so a second call must be a no-op
        // rather than an error.
        let conn = memory();
        ensure_vanta_tables(&conn).expect("first");
        ensure_vanta_tables(&conn).expect("second");
        ensure_vanta_tables(&conn).expect("third");
    }

    #[test]
    fn migration_adds_a_column_to_an_older_table() {
        let conn = memory();
        // An earlier build's shape: the policy columns did not exist.
        conn.execute_batch(
            "CREATE TABLE vanta_agents (
                 agent_id TEXT PRIMARY KEY,
                 role TEXT NOT NULL DEFAULT '',
                 lifecycle TEXT NOT NULL DEFAULT 'created'
             ) WITHOUT ROWID",
        )
        .expect("legacy table");
        migrate_vanta(&conn).expect("migrate");
        let columns = table_columns(&conn, "vanta_agents").expect("columns");
        for expected in ["capabilities", "limits_json", "working_dir", "profile_json"] {
            assert!(columns.contains(&expected.to_string()), "{expected}");
        }
    }

    #[test]
    fn migration_is_idempotent_and_leaves_a_fresh_database_alone() {
        let conn = memory();
        init_vanta_tables(&conn).expect("init");
        let before = table_columns(&conn, "vanta_agents").expect("columns");
        init_vanta_tables(&conn).expect("init again");
        let after = table_columns(&conn, "vanta_agents").expect("columns");
        assert_eq!(before, after, "a second migration added a column");
    }

    #[test]
    fn migration_skips_a_table_that_was_never_created() {
        // `migrate_vanta` may be called before `ensure_vanta_tables`; a missing
        // table must not turn into an error.
        let conn = memory();
        migrate_vanta(&conn).expect("migrate on an empty database");
        assert!(!table_exists(&conn, "vanta_agents").expect("query"));
    }

    #[test]
    fn the_claims_index_covers_the_reads_the_service_makes() {
        // `check_conflicts` groups by resource and `expire_claims` scans the
        // expiry; both would be full scans without these.
        let conn = memory();
        ensure_vanta_tables(&conn).expect("ensure");
        let mut stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'vanta_claims'",
            )
            .expect("prepare");
        let names = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("rows");
        assert!(names.contains(&"idx_vanta_claims_resource".to_string()));
        assert!(names.contains(&"idx_vanta_claims_expires".to_string()));
    }

    #[test]
    fn the_memory_index_covers_the_recall_read() {
        // Recall filters on scope/scope_id + status and orders the candidate
        // window by updated_ms; the composite index is what keeps that a range
        // scan instead of a full table sort.
        let conn = memory();
        ensure_vanta_tables(&conn).expect("ensure");
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'vanta_memories'")
            .expect("prepare");
        let names = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query")
            .collect::<rusqlite::Result<Vec<_>>>()
            .expect("rows");
        assert!(names.contains(&"idx_vanta_memories_scope_status".to_string()));
    }

    #[test]
    fn every_declared_world_table_has_a_real_definition() {
        // A name in `vanta_core::tables` that this module never creates is the
        // exact failure this whole file exists to prevent.
        let conn = memory();
        ensure_vanta_tables(&conn).expect("ensure");
        for table in world_only_tables() {
            let found = table_exists(&conn, table).expect("query");
            assert!(found, "{table} is declared but never created");
        }
    }
}
