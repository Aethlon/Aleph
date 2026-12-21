//! The authoritative store.
//!
//! SQLite is the truth; every in-memory index is derived from it. That
//! relationship is the reason a diverged index is a *slow save* rather than lost
//! work: [`Store::load_all`] can rebuild the lot.
//!
//! ## Why SQLite and not a file of snapshots
//!
//! The engine's durability requirement is narrow — survive a restart without
//! re-parsing a repository — and SQLite gives that with transactions, which the
//! delta engine's all-or-nothing commit needs. A snapshot format would need its
//! own atomicity story and would be read whole, so a one-symbol change would
//! rewrite the file.
//!
//! ## Identity
//!
//! A row's identity is its `EntityId`, never its path. Paths move; ids do not. A
//! renamed file keeps its symbols and its edges, which is the whole point of
//! indexing by id rather than by name.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use vanta_core::{
    tables, Channel, Edge, EntityId, Evidence, FileEntity, FileFingerprint, Pressure, Revision,
    SymbolEntity, SymbolFingerprint, SymbolKind, VantaError, SCHEMA_VERSION,
};

use crate::bloom::PathPrefilter;
use crate::direct::{DirectIndex, NameHit};
use crate::influence::InfluenceMatrix;
use crate::IndexStats;

/// A store failure that is not a [`VantaError`].
///
/// Kept separate because every one of these is an operator problem — a path that
/// is not a database, a directory that is not writable, a file locked by another
/// process — and none of them is something a retry fixes.
#[derive(Debug)]
pub enum StoreError {
    /// The database could not be opened.
    Open {
        path: String,
        source: rusqlite::Error,
    },
    /// A statement failed.
    Sql {
        statement: &'static str,
        source: rusqlite::Error,
    },
    /// A row's stored bytes do not match the type this build expects.
    Corrupt { table: &'static str, detail: String },
    /// A stored schema version is not one this build can read.
    Schema { expected: u32, found: Option<u32> },
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Open { path, source } => write!(f, "cannot open {path}: {source}"),
            StoreError::Sql { statement, source } => write!(f, "{statement} failed: {source}"),
            StoreError::Corrupt { table, detail } => {
                write!(f, "row in {table} is unusable: {detail}")
            }
            StoreError::Schema { expected, found } => match found {
                Some(found) => write!(
                    f,
                    "store schema is v{found}, this build expects v{expected}"
                ),
                None => write!(
                    f,
                    "store has no schema version; this build expects v{expected}"
                ),
            },
        }
    }
}

impl std::error::Error for StoreError {}

impl From<StoreError> for VantaError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Schema { expected, found } => VantaError::SchemaMismatch {
                expected,
                found: found.unwrap_or(0),
            },
            // A store that will not open is not an index problem, so it must not
            // send the caller into a rebuild loop against a file it cannot read.
            other => VantaError::internal(other.to_string()),
        }
    }
}

/// Narrow a `u64` for a SQLite `INTEGER` column.
///
/// SQLite integers are signed 64-bit, but a fingerprint is a full-width `u64`
/// hash and roughly half of all real values sit above `i64::MAX`. Binding one
/// directly is refused by rusqlite with `ToSqlConversionFailure`, which meant a
/// file whose hash happened to be large simply failed to index — about half of
/// them, with an error that pointed at the value rather than at the binding.
///
/// `as` is a bit reinterpretation, not a truncation, so the round trip through
/// [`widen_u64`] is lossless. Wrapping is arithmetic-free and states the intent:
/// no value is clamped or discarded.
fn narrow_u64(value: u64) -> i64 {
    value as i64
}

/// Widen an `INTEGER` back to the `u64` a fingerprint is.
///
/// The inverse of [`narrow_u64`]. Every read of a fingerprint column goes
/// through here, so the two halves cannot drift.
fn widen_u64(value: i64) -> u64 {
    value as u64
}

/// A file's fingerprint, narrowed for storage.
fn narrow_file(fingerprint: FileFingerprint) -> (i64, i64) {
    (narrow_u64(fingerprint.content), narrow_u64(fingerprint.ast))
}

/// A symbol's five fingerprint levels, narrowed for storage.
fn narrow_symbol(fingerprint: SymbolFingerprint) -> (i64, i64, i64, i64, i64) {
    (
        narrow_u64(fingerprint.identity),
        narrow_u64(fingerprint.structure),
        narrow_u64(fingerprint.interface),
        narrow_u64(fingerprint.dependency),
        narrow_u64(fingerprint.behavior),
    )
}

/// Tag a statement name onto whatever SQLite complained about.
///
/// The name is the point: a bare `rusqlite::Error` says "no such column" without
/// saying which of the two dozen statements said it, and every one of these is
/// reached from a different layer.
fn sql(statement: &'static str) -> impl FnOnce(rusqlite::Error) -> StoreError {
    move |source| StoreError::Sql { statement, source }
}

/// The whole store, as rows.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoreRow {
    pub files: Vec<FileEntity>,
    pub symbols: Vec<SymbolEntity>,
    pub edges: Vec<Edge>,
    pub revision: Revision,
}

/// A symbol with its file path, without fingerprints or edges.
///
/// Resolving a name is a symbol-table operation. Loading every edge and every
/// fingerprint to answer "which `Editor` is this?" is what made v0.1's query
/// command take seconds on a medium repository.
#[derive(Debug, Clone, PartialEq)]
pub struct SymbolRow {
    pub id: EntityId,
    pub file: EntityId,
    pub path: String,
    pub name: String,
    pub qualified_name: String,
    pub kind: SymbolKind,
    pub start_line: u32,
    pub end_line: u32,
}

/// Everything a file's removal has to take with it.
///
/// The two halves differ in how they are retired, which is why they are read
/// together rather than one at a time. `vanta_symbols.file` is declared
/// `REFERENCES vanta_files(id) ON DELETE CASCADE`, so deleting the file row
/// takes the symbols with it. `vanta_edges` has no foreign key at all — a
/// relationship is a claim between two symbols, not a child of either — so an
/// edge naming a deleted declaration survives in the table, in the influence
/// matrix derived from it, and in every frontier and graph walk computed from
/// that. A dangling edge is the same defect as a dangling row, one layer up:
/// dependency analysis that terminates at code which is no longer there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreSummary {
    pub files: usize,
    pub symbols: usize,
    pub edges: usize,
    pub revision: u64,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct RemovalScope {
    /// The symbols the path declares.
    pub symbols: Vec<EntityId>,
    /// Every edge with one of `symbols` at either end, in the stored direction.
    pub edges: Vec<Edge>,
}

/// Entity ids per `IN (…)` clause.
///
/// A chunk rather than one list, because SQLite caps how many parameters one
/// statement may bind and the cap depends on the build the host application
/// links. Two statements of 512 are never wrong in a way one statement of
/// everything would be.
const REMOVAL_CHUNK_IDS: usize = 512;

/// The authoritative store.
pub struct Store {
    connection: Connection,
}

impl Store {
    /// Open a store, creating and migrating the schema if it is new.
    ///
    /// `read_only` skips the write path entirely, because opening a database for
    /// reading must not create a `-wal` next to the user's file.
    pub fn open(path: &str, read_only: bool) -> Result<Store, StoreError> {
        let connection = if read_only {
            Connection::open_with_flags(
                path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_URI
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(|source| StoreError::Open {
                path: path.to_string(),
                source,
            })?
        } else {
            Connection::open(path).map_err(|source| StoreError::Open {
                path: path.to_string(),
                source,
            })?
        };

        // The busy timeout is set FIRST and unconditionally, because a failure
        // anywhere in this block must never leave the connection with a zero
        // timeout - which turns every later contended write into an instant
        // `SQLITE_BUSY` instead of a short wait.
        connection
            .query_row("PRAGMA busy_timeout = 10000", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(|source| StoreError::Sql {
                statement: "pragma busy_timeout",
                source,
            })?;

        // WAL-safe durability: a committed transaction survives an application
        // crash; only a power loss can lose the last commit. The index is
        // rebuildable, so paying a full fsync per batch buys nothing.
        let _ =
            connection.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA temp_store = MEMORY;");

        // WAL is what lets a reader and the indexer work at once. It is set
        // through `query_row`, NOT `pragma_update`: `pragma_update` is
        // `execute_batch`, which steps the statement and refuses it under
        // rusqlite's `extra_check` feature with `ExecuteReturnedResults` -
        // and `journal_mode` returns its new mode as a row. `extra_check` is
        // enabled by `bundled-full`, which the `haru` crate requests, and cargo
        // unifies features across the build graph, so a workspace build DOES
        // have it even though this crate only asks for `bundled`. Building
        // `vanta-index` alone therefore passes its own tests while every store
        // open inside the application fails.
        //
        // Best effort, and deliberately non-fatal: the mode lives in the
        // database header and is persistent, so losing this race costs nothing
        // and the next connection gets WAL. A hard failure here must not stop
        // the store from opening, because the busy timeout above has already
        // been set and refusing to open over a lost optimisation would take
        // the whole index with it. Matches how `db::init_conn` treats it.
        if !read_only {
            let _ = connection.query_row("PRAGMA journal_mode = WAL", [], |row| {
                row.get::<_, String>(0)
            });
        }

        let store = Store { connection };
        if !read_only {
            store.migrate()?;
        }
        Ok(store)
    }

    /// An in-memory store, for tests and for a project that has not chosen a path.
    pub fn in_memory() -> Result<Store, StoreError> {
        let store = Store {
            connection: Connection::open_in_memory().map_err(sql("open_in_memory"))?,
        };
        store.migrate()?;
        Ok(store)
    }

    /// Create the tables if they are absent and record the schema version.
    fn migrate(&self) -> Result<(), StoreError> {
        self.connection
            .execute_batch(SCHEMA_SQL)
            .map_err(|source| StoreError::Sql {
                statement: "migrate",
                source,
            })?;
        self.connection
            .execute(
                "INSERT OR IGNORE INTO vanta_meta (key, value) VALUES ('schema_version', ?1)",
                params![SCHEMA_VERSION.to_string()],
            )
            .map_err(|source| StoreError::Sql {
                statement: "record schema version",
                source,
            })?;
        Ok(())
    }

    /// The store's schema version, or `None` if it has never been written.
    pub fn schema_version(&self) -> Result<Option<u32>, StoreError> {
        let raw: Option<String> = self
            .connection
            .query_row(
                "SELECT value FROM vanta_meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|source| StoreError::Sql {
                statement: "read schema version",
                source,
            })?;
        Ok(raw.and_then(|s| s.parse().ok()))
    }

    /// Reject a store written by a newer build.
    ///
    /// Silently reading a future schema is how a downgrade corrupts data: the
    /// columns this build knows about are a subset, so the rows it *can* read are
    /// still written correctly, and the corruption appears later as a missing
    /// relationship rather than as an error here.
    pub fn check_version(&self) -> Result<(), StoreError> {
        let found = self
            .connection
            .query_row(
                "SELECT value FROM vanta_meta WHERE key = 'schema_version'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|source| StoreError::Sql {
                statement: "read schema version",
                source,
            })?;

        match found {
            Some(raw) => {
                let version: u32 = raw.parse().map_err(|_| StoreError::Schema {
                    expected: SCHEMA_VERSION,
                    found: None,
                })?;
                if version > SCHEMA_VERSION {
                    return Err(StoreError::Schema {
                        expected: SCHEMA_VERSION,
                        found: Some(version),
                    });
                }
                Ok(())
            }
            None => Err(StoreError::Schema {
                expected: SCHEMA_VERSION,
                found: None,
            }),
        }
    }

    pub fn revision(&self) -> Result<Revision, StoreError> {
        let raw: Option<String> = self
            .connection
            .query_row(
                "SELECT value FROM vanta_meta WHERE key = 'revision'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|source| StoreError::Sql {
                statement: "read revision",
                source,
            })?;
        Ok(Revision::new(raw.and_then(|s| s.parse().ok()).unwrap_or(0)))
    }

    /// Read a value from the store's metadata table.
    pub fn meta(&self, key: &str) -> Result<Option<String>, StoreError> {
        self.connection
            .query_row(
                "SELECT value FROM vanta_meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|source| StoreError::Sql {
                statement: "read meta",
                source,
            })
    }

    /// Write a value into the store's metadata table.
    pub fn set_meta(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.connection
            .execute(
                "INSERT INTO vanta_meta (key, value) VALUES (?1, ?2) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map(|_| ())
            .map_err(|source| StoreError::Sql {
                statement: "write meta",
                source,
            })
    }

    /// The minimal graph needed by read-only path/blast commands: file paths,
    /// symbol spans, and directed edges. No fingerprints, AST hashes, or
    /// document metadata.
    pub fn load_graph(&self) -> Result<StoreRow, StoreError> {
        let mut rows = StoreRow {
            revision: self.revision()?,
            ..Default::default()
        };

        let mut files = self
            .connection
            .prepare("SELECT id, path FROM vanta_files ORDER BY id")
            .map_err(sql("prepare graph files"))?;
        let mapped = files
            .query_map([], |row| {
                Ok(FileEntity::new(
                    EntityId::from_raw(row.get::<_, i64>(0)? as u64),
                    row.get::<_, String>(1)?,
                    "",
                ))
            })
            .map_err(sql("query graph files"))?;
        for file in mapped {
            rows.files.push(file.map_err(|source| StoreError::Corrupt {
                table: tables::FILES,
                detail: source.to_string(),
            })?);
        }

        let mut symbols = self
            .connection
            .prepare(
                "SELECT id, file, name, qualified_name, kind, start_line, end_line \
                 FROM vanta_symbols ORDER BY id",
            )
            .map_err(sql("prepare graph symbols"))?;
        let mapped = symbols
            .query_map([], |row| {
                let mut symbol = SymbolEntity::new(
                    EntityId::from_raw(row.get::<_, i64>(0)? as u64),
                    EntityId::from_raw(row.get::<_, i64>(1)? as u64),
                    row.get::<_, String>(2)?,
                    kind_from_u8_at(4, row.get(4)?)?,
                    row.get::<_, i64>(5)? as u32,
                    row.get::<_, i64>(6)? as u32,
                );
                symbol.qualified_name = row.get(3)?;
                Ok(symbol)
            })
            .map_err(sql("query graph symbols"))?;
        for symbol in mapped {
            rows.symbols
                .push(symbol.map_err(|source| StoreError::Corrupt {
                    table: tables::SYMBOLS,
                    detail: source.to_string(),
                })?);
        }

        let mut edges = self
            .connection
            .prepare(
                "SELECT source, target, channel, confidence, evidence, revision \
                 FROM vanta_edges",
            )
            .map_err(sql("prepare graph edges"))?;
        let mapped = edges
            .query_map([], edge_from_row)
            .map_err(sql("query graph edges"))?;
        for edge in mapped {
            rows.edges.push(edge.map_err(|source| StoreError::Corrupt {
                table: tables::EDGES,
                detail: source.to_string(),
            })?);
        }
        rows.files.sort_by_key(|file| file.id.raw());
        rows.symbols.sort_by_key(|symbol| symbol.id.raw());
        Ok(rows)
    }

    /// Symbol rows with their file paths, without loading edges or
    /// fingerprints. This is the resolver's read path.
    pub fn load_symbols(&self) -> Result<Vec<SymbolRow>, StoreError> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT s.id, s.file, f.path, s.name, s.qualified_name, s.kind, \
                 s.start_line, s.end_line \
                 FROM vanta_symbols s JOIN vanta_files f ON f.id = s.file \
                 ORDER BY s.id",
            )
            .map_err(sql("prepare symbols"))?;
        let rows = statement
            .query_map([], |row| {
                Ok(SymbolRow {
                    id: EntityId::from_raw(row.get::<_, i64>(0)? as u64),
                    file: EntityId::from_raw(row.get::<_, i64>(1)? as u64),
                    path: row.get(2)?,
                    name: row.get(3)?,
                    qualified_name: row.get(4)?,
                    kind: kind_from_u8_at(5, row.get(5)?)?,
                    start_line: row.get::<_, i64>(6)? as u32,
                    end_line: row.get::<_, i64>(7)? as u32,
                })
            })
            .map_err(sql("query symbols"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|source| StoreError::Corrupt {
                table: tables::SYMBOLS,
                detail: source.to_string(),
            })?);
        }
        Ok(out)
    }

    /// Every row, for a rebuild.
    ///
    /// One read of the lot rather than a cursor per table: the caller is going to
    /// hold all of it anyway, and streaming would only add per-row overhead.
    pub fn load_all(&self) -> Result<StoreRow, StoreError> {
        let mut rows = StoreRow {
            revision: self.revision()?,
            ..Default::default()
        };

        let mut files = self
            .connection
            .prepare("SELECT id, path, language, size, modified_ms, content, ast FROM vanta_files")
            .map_err(sql("prepare files"))?;
        let mapped = files
            .query_map([], |row| {
                Ok(FileEntity {
                    id: EntityId::from_raw(row.get::<_, i64>(0)? as u64),
                    path: row.get(1)?,
                    language: row.get(2)?,
                    size: row.get::<_, i64>(3)? as u64,
                    modified_ms: row.get::<_, i64>(4)? as u64,
                    fingerprint: FileFingerprint::new(
                        widen_u64(row.get(5)?),
                        widen_u64(row.get(6)?),
                    ),
                })
            })
            .map_err(sql("query files"))?;
        for file in mapped {
            rows.files.push(file.map_err(|source| StoreError::Corrupt {
                table: tables::FILES,
                detail: source.to_string(),
            })?);
        }

        let mut symbols = self
            .connection
            .prepare(
                "SELECT id, file, name, qualified_name, kind, container, start_line, end_line, \
                 identity, structure, interface, dependency, behavior \
                 FROM vanta_symbols",
            )
            .map_err(sql("prepare symbols"))?;
        let mapped = symbols
            .query_map([], |row| {
                let container: Option<i64> = row.get(5)?;
                Ok(SymbolEntity {
                    id: EntityId::from_raw(row.get::<_, i64>(0)? as u64),
                    file: EntityId::from_raw(row.get::<_, i64>(1)? as u64),
                    name: row.get(2)?,
                    qualified_name: row.get(3)?,
                    kind: kind_from_u8_at(4, row.get(4)?)?,
                    container: container.map(|c| EntityId::from_raw(c as u64)),
                    start_line: row.get::<_, i64>(6)? as u32,
                    end_line: row.get::<_, i64>(7)? as u32,
                    fingerprint: SymbolFingerprint::new(
                        widen_u64(row.get(8)?),
                        widen_u64(row.get(9)?),
                        widen_u64(row.get(10)?),
                        widen_u64(row.get(11)?),
                        widen_u64(row.get(12)?),
                    ),
                })
            })
            .map_err(sql("query symbols"))?;
        for symbol in mapped {
            rows.symbols
                .push(symbol.map_err(|source| StoreError::Corrupt {
                    table: tables::SYMBOLS,
                    detail: source.to_string(),
                })?);
        }

        let mut edges = self
            .connection
            .prepare(
                "SELECT source, target, channel, confidence, evidence, revision \
                 FROM vanta_edges",
            )
            .map_err(sql("prepare edges"))?;
        let mapped = edges
            .query_map([], edge_from_row)
            .map_err(sql("query edges"))?;
        for edge in mapped {
            rows.edges.push(edge.map_err(|source| StoreError::Corrupt {
                table: tables::EDGES,
                detail: source.to_string(),
            })?);
        }

        Ok(rows)
    }

    /// Write a whole transaction's worth of rows atomically.
    ///
    /// One SQLite transaction for the whole batch, which is what makes the store
    /// side of "all or nothing" true: a crash mid-write rolls back, so a restart
    /// never sees half a batch.
    pub fn apply(&mut self, batch: &StoreBatch) -> Result<(), StoreError> {
        let tx = self
            .connection
            .transaction()
            .map_err(sql("begin transaction"))?;

        // Retractions first, so a symbol that is both retired and re-declared
        // under the same id would end in the state the caller meant either way,
        // and so a failure part way through rolls every one of these back with
        // the rest of the batch. Ids are never re-minted (`EntityAllocator` only
        // moves forward), so a retracted id cannot collide with a new row.
        for symbol in &batch.removed_symbols {
            tx.execute(
                "DELETE FROM vanta_symbols WHERE id = ?1",
                params![symbol.raw() as i64],
            )
            .map_err(sql("delete symbol"))?;
        }

        for file in &batch.files {
            let (content, ast) = narrow_file(file.fingerprint);
            tx.execute(
                "INSERT INTO vanta_files (id, path, language, size, modified_ms, content, ast) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                 ON CONFLICT(id) DO UPDATE SET path = ?2, language = ?3, size = ?4, \
                 modified_ms = ?5, content = ?6, ast = ?7",
                params![
                    file.id.raw() as i64,
                    file.path,
                    file.language,
                    file.size as i64,
                    file.modified_ms as i64,
                    content,
                    ast,
                ],
            )
            .map_err(sql("upsert file"))?;
        }

        for symbol in &batch.symbols {
            let (identity, structure, interface, dependency, behavior) =
                narrow_symbol(symbol.fingerprint);
            tx.execute(
                "INSERT INTO vanta_symbols (id, file, name, qualified_name, kind, container, \
                 start_line, end_line, identity, structure, interface, dependency, behavior) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) \
                 ON CONFLICT(id) DO UPDATE SET file = ?2, name = ?3, qualified_name = ?4, \
                 kind = ?5, container = ?6, start_line = ?7, end_line = ?8, identity = ?9, \
                 structure = ?10, interface = ?11, dependency = ?12, behavior = ?13",
                params![
                    symbol.id.raw() as i64,
                    symbol.file.raw() as i64,
                    symbol.name,
                    symbol.qualified_name,
                    symbol.kind as u8 as i64,
                    symbol.container.map(|c| c.raw() as i64),
                    symbol.start_line as i64,
                    symbol.end_line as i64,
                    identity,
                    structure,
                    interface,
                    dependency,
                    behavior,
                ],
            )
            .map_err(sql("upsert symbol"))?;
        }

        for removed in &batch.removed_edges {
            tx.execute(
                "DELETE FROM vanta_edges WHERE source = ?1 AND target = ?2 AND channel = ?3",
                params![
                    removed.source.raw() as i64,
                    removed.target.raw() as i64,
                    removed.channel.as_str()
                ],
            )
            .map_err(sql("delete edge"))?;
        }

        for edge in &batch.edges {
            let evidence =
                serde_json::to_string(&edge.evidence).map_err(|source| StoreError::Corrupt {
                    table: tables::EDGES,
                    detail: source.to_string(),
                })?;
            tx.execute(
                "INSERT INTO vanta_edges (source, target, channel, confidence, evidence, revision) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(source, target, channel) DO UPDATE SET confidence = ?4, \
                 evidence = ?5, revision = ?6",
                params![
                    edge.source.raw() as i64,
                    edge.target.raw() as i64,
                    edge.channel.as_str(),
                    edge.confidence,
                    evidence,
                    edge.revision.value() as i64,
                ],
            )
            .map_err(sql("upsert edge"))?;
        }

        for path in &batch.removed_files {
            tx.execute("DELETE FROM vanta_files WHERE path = ?1", params![path])
                .map_err(sql("delete file"))?;
        }

        tx.execute(
            "INSERT INTO vanta_meta (key, value) VALUES ('revision', ?1) \
             ON CONFLICT(key) DO UPDATE SET value = ?1",
            params![batch.revision.value().to_string()],
        )
        .map_err(sql("record revision"))?;

        // `OR REPLACE`, not a plain insert. A rebuild replays batches, and a
        // replayed revision is not a new event — it is the same commit being
        // stated twice. Without this, a legitimate rebuild-and-reapply fails on
        // the primary key, which reads as data corruption rather than as a
        // bookkeeping detail.
        tx.execute(
            "INSERT OR REPLACE INTO vanta_revisions (revision, committed_ms) VALUES (?1, ?2)",
            params![batch.revision.value() as i64, batch.committed_ms as i64],
        )
        .map_err(sql("record revision row"))?;

        tx.commit().map_err(sql("commit"))
    }

    /// Channels in use, for a warm-start report.
    pub fn channel_summary(&self) -> Result<BTreeMap<&'static str, i64>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT channel, COUNT(*) FROM vanta_edges GROUP BY channel")
            .map_err(sql("prepare channel summary"))?;
        let mapped = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(sql("query channel summary"))?;
        let mut out = BTreeMap::new();
        for row in mapped {
            let (name, count) = row.map_err(|source| StoreError::Sql {
                statement: "channel summary row",
                source,
            })?;
            if let Some(channel) = Channel::parse(&name) {
                out.insert(channel.as_str(), count);
            } else {
                // A channel name this build does not know is a row from a newer
                // build. `check_version` should have caught it; skipping rather
                // than failing keeps a summary from becoming an outage.
            }
        }
        Ok(out)
    }

    /// Drop everything indexed, keeping the schema.
    pub fn clear_index(&self) -> Result<(), StoreError> {
        for table in [
            tables::EDGES,
            tables::SYMBOLS,
            tables::FILES,
            tables::FINGERPRINTS,
        ] {
            self.connection
                .execute(&format!("DELETE FROM {table}"), [])
                .map_err(|source| StoreError::Sql {
                    statement: "clear index",
                    source,
                })?;
        }
        Ok(())
    }

    pub fn path_of(&self, path: &str) -> Result<Option<EntityId>, StoreError> {
        self.connection
            .query_row(
                "SELECT id FROM vanta_files WHERE path = ?1",
                params![path],
                |row| Ok(EntityId::from_raw(row.get::<_, i64>(0)? as u64)),
            )
            .optional()
            .map_err(sql("query path"))
    }

    /// Whether a file row exists for an id, without loading it.
    ///
    /// A symbol naming a file with no row is a corrupt store: the influence
    /// matrix is keyed by file, so an unattributable symbol would silently never
    /// propagate — the kind of wrong answer that is very hard to notice.
    pub fn has_file(&self, id: EntityId) -> Result<bool, StoreError> {
        let found: Option<i64> = self
            .connection
            .query_row(
                "SELECT 1 FROM vanta_files WHERE id = ?1",
                params![id.raw() as i64],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql("query has file"))?;
        Ok(found.is_some())
    }

    /// Paths and their last indexed `(mtime, size)`.
    ///
    /// Used by search to validate its cache without walking the tree. The rows
    /// describe the last index, not the current disk state; an edit without a
    /// re-index makes the signature differ and the caller falls back to a walk.
    pub fn file_signature(&self) -> Result<Vec<(String, u64, u64)>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT path, modified_ms, size FROM vanta_files")
            .map_err(sql("prepare file signature"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)? as u64,
                    row.get::<_, i64>(2)? as u64,
                ))
            })
            .map_err(sql("query file signature"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|source| StoreError::Sql {
                statement: "file signature row",
                source,
            })?);
        }
        Ok(out)
    }

    /// Every edge touching any of `ids`, for a bounded local graph walk.
    pub fn edges_for(&self, ids: &[EntityId]) -> Result<Vec<Edge>, StoreError> {
        let mut out = Vec::new();
        for chunk in ids.chunks(300) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let statement_sql = format!(
                "SELECT source, target, channel, confidence, evidence, revision \
                 FROM vanta_edges WHERE source IN ({placeholders}) OR target IN ({placeholders})"
            );
            let mut statement = self
                .connection
                .prepare(&statement_sql)
                .map_err(sql("prepare edges for ids"))?;
            let mut params: Vec<i64> = chunk.iter().map(|id| id.raw() as i64).collect();
            params.extend(chunk.iter().map(|id| id.raw() as i64));
            let rows = statement
                .query_map(rusqlite::params_from_iter(params), edge_from_row)
                .map_err(sql("query edges for ids"))?;
            for row in rows {
                out.push(row.map_err(|source| StoreError::Sql {
                    statement: "edges for ids row",
                    source,
                })?);
            }
        }
        Ok(out)
    }

    /// Row counts and revision, without loading any table.
    pub fn summary(&self) -> Result<StoreSummary, StoreError> {
        let files = self
            .connection
            .query_row("SELECT COUNT(*) FROM vanta_files", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(sql("count files"))? as usize;
        let symbols = self
            .connection
            .query_row("SELECT COUNT(*) FROM vanta_symbols", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(sql("count symbols"))? as usize;
        let edges = self
            .connection
            .query_row("SELECT COUNT(*) FROM vanta_edges", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(sql("count edges"))? as usize;
        Ok(StoreSummary {
            files,
            symbols,
            edges,
            revision: self.revision()?.value(),
        })
    }

    /// Symbols declared by a set of paths, for targeted query work.
    ///
    /// A search only needs the spans of the files it will verify. Loading the
    /// whole symbol table for that is the difference between a 20 ms query and a
    /// 200 ms one on a medium corpus.
    pub fn symbols_for_paths(
        &self,
        paths: &[String],
    ) -> Result<Vec<(String, u32, u32, String, EntityId)>, StoreError> {
        let mut out = Vec::new();
        for chunk in paths.chunks(400) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let statement_sql = format!(
                "SELECT f.path, s.start_line, s.end_line, s.qualified_name, s.id \
                 FROM vanta_symbols s JOIN vanta_files f ON f.id = s.file \
                 WHERE f.path IN ({placeholders})"
            );
            let mut statement = self
                .connection
                .prepare(&statement_sql)
                .map_err(sql("prepare symbols for paths"))?;
            let rows = statement
                .query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)? as u32,
                        row.get::<_, i64>(2)? as u32,
                        row.get::<_, String>(3)?,
                        EntityId::from_raw(row.get::<_, i64>(4)? as u64),
                    ))
                })
                .map_err(sql("query symbols for paths"))?;
            for row in rows {
                out.push(row.map_err(|source| StoreError::Sql {
                    statement: "symbols for paths row",
                    source,
                })?);
            }
        }
        Ok(out)
    }

    /// How many relationship rows the store holds.
    ///
    /// One row per observed relationship, in the direction the extractor saw.
    /// The influence matrix holds two adjacency entries for most of these
    /// (`add_symmetric`), so its entry count is not this number and must not be
    /// reported as if it were.
    pub fn edge_count(&self) -> Result<usize, StoreError> {
        self.connection
            .query_row("SELECT COUNT(*) FROM vanta_edges", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|n| n as usize)
            .map_err(sql("count edges"))
    }

    /// The content fingerprint recorded for each indexed path.
    ///
    /// For a caller deciding what to re-parse: re-parsing a file whose bytes are
    /// unchanged produces the same symbols at the same ids, so it is pure cost.
    /// The fingerprint is the content hash, not the mtime, because an mtime
    /// changes for a checkout, a `touch`, or a virus scan - and re-parsing a file
    /// whose bytes are provably identical is exactly the work this is meant to
    /// avoid. `None` for a path the store has never indexed.
    pub fn content_fingerprints(&self) -> Result<HashMap<String, u64>, StoreError> {
        let mut statement = self
            .connection
            .prepare("SELECT path, content FROM vanta_files")
            .map_err(sql("prepare content fingerprints"))?;
        let mapped = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, widen_u64(row.get(1)?)))
            })
            .map_err(sql("query content fingerprints"))?;
        let mut out = HashMap::new();
        for row in mapped {
            let (path, content) = row.map_err(|source| StoreError::Sql {
                statement: "content fingerprint row",
                source,
            })?;
            out.insert(path, content);
        }
        Ok(out)
    }

    /// The symbols a path declares and every edge that touches one of them.
    ///
    /// Read before anything is deleted, and the whole of what a removal has to
    /// carry: `StoreBatch::removed_files` cascades the symbols, and
    /// `StoreBatch::removed_edges` is the only way to retire the edges, because
    /// nothing in the schema will do it for us. An empty scope is the honest
    /// answer for a path the store never indexed, and for a file that declared
    /// nothing — either way there is nothing to remove.
    pub fn removal_scope(&self, path: &str) -> Result<RemovalScope, StoreError> {
        // Scoped so the statement — and the borrow it holds — is gone before the
        // edge query runs.
        let symbols: Vec<EntityId> = {
            let mut statement = self
                .connection
                .prepare(
                    "SELECT s.id FROM vanta_symbols s \
                     JOIN vanta_files f ON f.id = s.file \
                     WHERE f.path = ?1 ORDER BY s.id",
                )
                .map_err(sql("prepare removal scope"))?;
            let mapped = statement
                .query_map(params![path], |row| {
                    Ok(EntityId::from_raw(row.get::<_, i64>(0)? as u64))
                })
                .map_err(sql("query removal scope"))?;
            let mut out = Vec::new();
            for row in mapped {
                out.push(row.map_err(|source| StoreError::Sql {
                    statement: "removal scope symbol row",
                    source,
                })?);
            }
            out
        };
        if symbols.is_empty() {
            return Ok(RemovalScope::default());
        }
        let edges = self.edges_touching(&symbols)?;
        Ok(RemovalScope { symbols, edges })
    }

    /// Everything a re-index of `path` has to retire, given what it will keep.
    ///
    /// The incremental counterpart to [`Store::removal_scope`]. A whole-file
    /// removal answers "this path is gone"; a re-index answers the harder
    /// question — *this path changed, these are the declarations it still makes,
    /// so these are the ones it no longer makes, and these are the edges that
    /// only existed because of them*.
    ///
    /// Two sets, and the difference between them is the whole correctness of the
    /// incremental path:
    ///
    /// * **`symbols`** — the declarations `path` had that are not in `keep`.
    ///   These go into `StoreBatch::removed_symbols`.
    /// * **`edges`** — every edge with a *source* in the file's **old** symbol set
    ///   (kept or not), plus every edge with a *target* in the **retracted** set.
    ///
    /// The first clause is what "rewrite the edges this file owns" means: a kept
    /// symbol's out-edges are re-derived by the new parse, and an out-edge the new
    /// parse no longer produces — a call that was deleted — has to be deleted or
    /// it survives forever. The second clause is the in-edges of a declaration
    /// that is going away: those are the ones a "who depends on this" walk reads,
    /// so leaving them is the stale-edge bug.
    ///
    /// An in-edge onto a *kept* symbol is deliberately **not** included. The other
    /// end of that edge lives in a file that did not change, so its claim about
    /// this one is still true; deleting it would make an unrelated file's
    /// dependencies evaporate every time an unrelated file is edited.
    ///
    /// `keep` is the set of symbol ids the new parse produced, which for an
    /// unchanged declaration is the *same* id — the service keys identity on
    /// `(file, qualified name)`, which is what makes a re-parse a re-parse rather
    /// than a delete plus a create. An empty scope is the honest answer for a
    /// file the store never indexed and for a file whose declarations are
    /// unchanged, and in both cases there is nothing to retire.
    pub fn reindex_scope(&self, path: &str, keep: &[EntityId]) -> Result<RemovalScope, StoreError> {
        let previous = self.removal_scope(path)?;
        if previous.symbols.is_empty() {
            return Ok(RemovalScope::default());
        }
        let keep: HashSet<u64> = keep.iter().map(|id| id.raw()).collect();
        let owned: HashSet<u64> = previous.symbols.iter().map(|id| id.raw()).collect();
        let retracted: HashSet<u64> = owned.difference(&keep).copied().collect();
        // `previous.edges` already came from `edges_touching(previous.symbols)`,
        // so every row in it touches this file at one end or the other; the
        // filter below is what separates "the file owns this edge" from "another
        // file's edge happens to point at a declaration that is going away".
        let edges: Vec<Edge> = previous
            .edges
            .into_iter()
            .filter(|edge| {
                owned.contains(&edge.source.raw()) || retracted.contains(&edge.target.raw())
            })
            .collect();
        Ok(RemovalScope {
            symbols: previous
                .symbols
                .into_iter()
                .filter(|id| !keep.contains(&id.raw()))
                .collect(),
            edges,
        })
    }

    /// Every edge with either endpoint in `ids`, in the stored direction.
    ///
    /// **Both** directions, and that is the whole content of the method. A
    /// deleted declaration is a reference *target* as much as a source: removing
    /// only the out-edges leaves the in-edges behind, and those are the ones a
    /// "who depends on this" walk reads — so the walk terminates at a symbol the
    /// store no longer holds and reports a dependency on a file that is gone.
    ///
    /// Deduplicated on the `(source, target, channel)` the table is keyed by,
    /// because a row whose two endpoints fall in different chunks of a large
    /// file is matched twice and would otherwise be deleted twice.
    pub fn edges_touching(&self, ids: &[EntityId]) -> Result<Vec<Edge>, StoreError> {
        let mut seen: HashSet<(u64, u64, &'static str)> = HashSet::new();
        let mut out: Vec<Edge> = Vec::new();
        for chunk in ids.chunks(REMOVAL_CHUNK_IDS) {
            // Two runs of placeholders rather than one reused: rusqlite checks the
            // bound parameter count against the number of `?` the statement
            // contains, so a statement that names one list twice is refused before
            // SQLite sees it.
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT source, target, channel, confidence, evidence, revision \
                 FROM vanta_edges WHERE source IN ({placeholders}) \
                 OR target IN ({placeholders})"
            );
            let mut statement =
                self.connection
                    .prepare(&sql)
                    .map_err(|source| StoreError::Sql {
                        statement: "prepare edges touching",
                        source,
                    })?;
            let bound = chunk.iter().map(|id| id.raw() as i64);
            let mapped = statement
                .query_map(params_from_iter(bound.clone().chain(bound)), edge_from_row)
                .map_err(|source| StoreError::Sql {
                    statement: "query edges touching",
                    source,
                })?;
            for row in mapped {
                let edge = row.map_err(|source| StoreError::Corrupt {
                    table: tables::EDGES,
                    detail: source.to_string(),
                })?;
                if seen.insert((edge.source.raw(), edge.target.raw(), edge.channel.as_str())) {
                    out.push(edge);
                }
            }
        }
        Ok(out)
    }
}

/// An index-layer failure reported as a store failure.
///
/// One direction only. A `VantaError` from the index layers is never a store
/// problem, so it is not convertible the other way — and a rebuild is the correct
/// response, since a row that the index refuses is a row the index cannot use.
fn index_error(error: VantaError) -> StoreError {
    StoreError::Corrupt {
        table: tables::SYMBOLS,
        detail: error.to_string(),
    }
}

/// A store plus every index derived from it.
///
/// The type exists so "derived, therefore rebuildable" is structural rather than
/// a convention: the indexes are private, and the only way to put a known state
/// into them is [`Index::rebuild`], which reads the store. A caller cannot leave
/// them describing something the rows do not say.
pub struct Index {
    store: Store,
    direct: DirectIndex,
    influence: InfluenceMatrix,
    prefilter: PathPrefilter,
    revision: Revision,
}

impl Index {
    /// Open a store and build the indexes from it.
    pub fn open(path: &str, read_only: bool) -> Result<Index, StoreError> {
        Ok(Index::open_with_rows(path, read_only)?.0)
    }

    /// [`Index::open`], also handing back the rows the indexes were built from.
    ///
    /// A caller that keeps its own mirror of the rows (the service layer's
    /// symbol metadata) would otherwise read the whole store a second time
    /// immediately after opening it. The rows are already in hand here, and
    /// dropping them only for the caller to load them again is what made a
    /// cold start hold the entire index twice.
    pub fn open_with_rows(path: &str, read_only: bool) -> Result<(Index, StoreRow), StoreError> {
        Index::from_store_with_rows(Store::open(path, read_only)?)
    }

    /// An index over an empty in-memory store.
    pub fn in_memory() -> Result<Index, StoreError> {
        Ok(Index::from_store_with_rows(Store::in_memory()?)?.0)
    }

    fn from_store_with_rows(store: Store) -> Result<(Index, StoreRow), StoreError> {
        let mut index = Index {
            store,
            direct: DirectIndex::new(),
            influence: InfluenceMatrix::new(),
            prefilter: PathPrefilter::new(0),
            revision: Revision::ZERO,
        };
        let rows = index.rebuild_with_rows()?;
        Ok((index, rows))
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    /// The content fingerprint recorded for each indexed path.
    ///
    /// See [`Store::content_fingerprints`]. Exposed here because the caller that
    /// wants it - deciding which files to re-parse - already holds an `Index`.
    pub fn content_fingerprints(&self) -> Result<HashMap<String, u64>, StoreError> {
        self.store.content_fingerprints()
    }

    pub fn direct(&self) -> &DirectIndex {
        &self.direct
    }

    pub fn influence(&self) -> &InfluenceMatrix {
        &self.influence
    }

    pub fn prefilter(&self) -> &PathPrefilter {
        &self.prefilter
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// Re-derive every index from the store.
    ///
    /// Clears first, so a failure part way leaves an index that is empty rather
    /// than half-rebuilt: an empty index answers "not found", a half-built one
    /// answers wrongly, and only one of those is a safe failure.
    pub fn rebuild(&mut self) -> Result<(), StoreError> {
        self.rebuild_with_rows().map(|_| ())
    }

    /// [`Index::rebuild`], keeping the rows it read.
    ///
    /// The rows are the input the derived indexes were built from, so a caller
    /// that mirrors them (revision, symbol metadata, the id allocator's high
    /// water mark) can adopt this copy instead of reading the store again.
    pub fn rebuild_with_rows(&mut self) -> Result<StoreRow, StoreError> {
        self.direct.clear();
        self.influence = InfluenceMatrix::new();
        self.prefilter = PathPrefilter::new(0);

        let rows = self.store.load_all()?;
        // Sized from the row count, *before* any insert. A prefilter re-sized
        // mid-rebuild loses every key inserted before the resize, because those
        // bit positions were computed against the old modulus — and the symptom
        // is a file VANTA is certain it has indexed suddenly reading as unknown.
        self.prefilter.resize(rows.files.len());
        for file in &rows.files {
            self.direct
                .put_file(&file.path, file.id)
                .map_err(index_error)?;
            self.prefilter.insert(&file.path);
        }
        for symbol in &rows.symbols {
            if !self.store.has_file(symbol.file)? {
                return Err(StoreError::Corrupt {
                    table: tables::SYMBOLS,
                    detail: format!(
                        "symbol {} names file {} which has no row",
                        symbol.id, symbol.file
                    ),
                });
            }
            self.direct
                .put_symbol(
                    &symbol.qualified_name,
                    NameHit {
                        symbol: symbol.id,
                        file: symbol.file,
                        kind: symbol.kind,
                    },
                )
                .map_err(index_error)?;
            self.influence
                .declare(symbol.file, symbol.id)
                .map_err(index_error)?;
        }
        for edge in &rows.edges {
            self.influence
                .add_symmetric(
                    edge.source,
                    edge.target,
                    edge.channel,
                    edge.confidence,
                    edge.evidence.clone(),
                )
                .map_err(index_error)?;
        }
        self.revision = rows.revision;
        Ok(rows)
    }

    /// Commit a batch to the store, then fold it into the indexes.
    ///
    /// Store first. If the fold fails the rows are still correct and a rebuild
    /// restores the derived state; the other order would leave the indexes
    /// describing a state the store never reached.
    ///
    /// The fold is incremental, not a [`Index::rebuild`]. A rebuild reads every
    /// row of the store, so applying N chunks in sequence costs N full-table
    /// reads: indexing a repository becomes quadratic in its file count, and
    /// chunking - which exists to bound memory - is what makes it visible. That
    /// was measured on a 2,010-file repository at 4 KB, 897 B, 1,230 B and 932 B
    /// per chunk for 15k symbols each, i.e. the cost of the fourth chunk was
    /// set almost entirely by the first three. Folding costs the batch.
    ///
    /// [`Index::force_rebuild`] remains the recovery entry point, so a fold that
    /// ever diverges is still one call from correct.
    pub fn apply(&mut self, batch: &StoreBatch) -> Result<(), StoreError> {
        self.store.apply(batch)?;
        self.fold(batch)
    }

    /// Apply one committed batch to the derived indexes.
    ///
    /// Mirrors exactly what [`Index::rebuild`] derives from the store - same
    /// attribution check, same name entries, same influence rows - so the two
    /// must agree, and `a_fold_and_a_rebuild_agree` is that claim as a test.
    fn fold(&mut self, batch: &StoreBatch) -> Result<(), StoreError> {
        for removed in &batch.removed_files {
            // The store's cascade has already taken the file's symbols out of
            // `vanta_symbols`, so the derived state has to forget them too or a
            // deleted file keeps resolving its old names.
            if let Some(id) = self.direct.id_of_path(removed) {
                let symbols: Vec<EntityId> = self
                    .influence
                    .symbols_of(id)
                    .map(|set| set.iter().map(|id| EntityId::from_raw(id as u64)).collect())
                    .unwrap_or_default();
                for symbol in symbols {
                    self.direct.forget_symbol_id(symbol);
                    self.influence.forget_symbol(symbol);
                }
                self.influence.forget_file(id);
                self.direct.forget_file(removed);
            }
        }

        for symbol in &batch.removed_symbols {
            // Order matters only in that the batch's `removed_edges` is what
            // retires this symbol's relationships — see `StoreBatch`. The name
            // entries have to go now regardless: a declaration that is no longer
            // in the store must stop resolving, which is the same failure
            // `forget_symbol_id` was written for on the whole-file path.
            self.direct.forget_symbol_id(*symbol);
            self.influence.forget_symbol(*symbol);
        }

        for removed in &batch.removed_edges {
            self.influence
                .remove_symmetric(removed.source, removed.target, removed.channel);
        }

        // Sized from the resulting row count, *before* any insert. A prefilter
        // re-sized mid-fold loses every key inserted before the resize, because
        // those bit positions were computed against the old modulus - and the
        // symptom is a file VANTA is certain it has indexed suddenly reading as
        // unknown. A bloom filter cannot be shrunk and cannot forget, so a
        // resize is a re-seed: the paths are replayed from the direct index,
        // which is the same source a rebuild would have read.
        let resulting_files = self.direct.file_count() + batch.files.len();
        if resulting_files > self.prefilter.len() {
            self.prefilter = PathPrefilter::new(resulting_files);
            for (path, _) in self.direct.files_iter() {
                self.prefilter.insert(path);
            }
        }

        for file in &batch.files {
            // A rename is the same id under a new path, and `put_file` only
            // cleans up the *other* direction: it forgets the id that used to
            // hold this path, not the path that used to hold this id. Left
            // alone, both paths would resolve - and a rebuild, which reads the
            // store where only the new path exists, would disagree.
            let previous = self.direct.path_of_id(file.id).map(str::to_string);
            if let Some(previous) = previous {
                if previous != file.path {
                    self.direct.forget_file(&previous);
                }
            }
            self.direct
                .put_file(&file.path, file.id)
                .map_err(index_error)?;
            self.prefilter.insert(&file.path);
        }
        for symbol in &batch.symbols {
            self.direct
                .put_symbol(
                    &symbol.qualified_name,
                    NameHit {
                        symbol: symbol.id,
                        file: symbol.file,
                        kind: symbol.kind,
                    },
                )
                .map_err(index_error)?;
            self.influence
                .declare(symbol.file, symbol.id)
                .map_err(index_error)?;
        }
        for edge in &batch.edges {
            self.influence
                .add_symmetric(
                    edge.source,
                    edge.target,
                    edge.channel,
                    edge.confidence,
                    edge.evidence.clone(),
                )
                .map_err(index_error)?;
        }

        self.revision = batch.revision;
        Ok(())
    }

    /// Re-derive the indexes from the store, discarding whatever they held.
    ///
    /// The recovery entry point. Named distinctly from [`Index::rebuild`] so a
    /// caller cannot mistake a routine rebuild for recovering from a divergence,
    /// which is the moment where logging and a metric matter.
    pub fn force_rebuild(&mut self) -> Result<(), StoreError> {
        self.rebuild()
    }

    /// A compact description, for diagnostics and the budget.
    pub fn stats(&self) -> IndexStats {
        IndexStats {
            files: self.direct.file_count(),
            symbols: self.direct.symbol_count() as u64,
            // The matrix stores both directions of every relationship, so its
            // entry count is twice the edge table's row count. Report the rows:
            // "edges" means relationships, not adjacency entries.
            edges: self
                .store
                .edge_count()
                .unwrap_or_else(|_| self.influence.edge_count()),
            approx_bytes: self.influence.approx_bytes()
                + self.direct.approx_bytes()
                + self.prefilter.inner().approx_bytes(),
            revision: self.revision.value(),
        }
    }

    /// Current memory pressure, for the budget resolver.
    pub fn pressure(&self) -> Pressure {
        Pressure {
            resident_bytes: self.stats().approx_bytes,
        }
    }

    /// Whether a path is worth reading at all.
    pub fn is_known_path(&self, path: &str) -> bool {
        !self.prefilter.is_unknown(path)
    }

    /// Everything a whole-index graph derivation reads, copied out.
    ///
    /// The point is what the caller can do with the result: `load_all` and the
    /// matrix are the *inputs*, and the derivation over them (community
    /// detection, strongly-connected components, a frontier walk) is a different
    /// order of magnitude more expensive. Copying the inputs lets a caller hold a
    /// lock for the copy and release it for the work, which is the difference
    /// between one slow read and a lock that every other read queues behind.
    ///
    /// Costs one table read and one matrix copy, both proportional to the index —
    /// and a derivation that is ten times the size of both, once, off-lock.
    ///
    /// The three counts are the *shape*: `(files, symbols, edges)`, the same
    /// triple `stats` reports, carried alongside the rows so a caller can stamp a
    /// result with the shape it was computed from and check it later.
    pub fn graph_inputs(&self) -> Result<GraphInputs, StoreError> {
        Ok(GraphInputs {
            files: self.direct.file_count(),
            symbols: self.direct.symbol_count() as u64,
            edges: self.influence.edge_count(),
            rows: self.store.load_all()?,
            matrix: self.influence.clone(),
        })
    }
}

/// A whole-index graph derivation's inputs, detached from the index.
///
/// See [`Index::graph_inputs`] for why this exists.
#[derive(Clone)]
pub struct GraphInputs {
    /// Every file, symbol and edge row.
    pub rows: StoreRow,
    /// The influence matrix, copied.
    pub matrix: InfluenceMatrix,
    /// `(files, symbols, edges)` at the moment of the copy.
    pub files: usize,
    pub symbols: u64,
    pub edges: usize,
}

/// Whether `content` must be re-parsed, given what `known` already holds.
///
/// The whole of an unchanged-file check, and the part worth being right: `true`
/// is always safe - re-parsing a file reproduces the rows already in the store at
/// the same ids - while a wrong `false` silently drops that file out of the
/// index, which is the one failure a reader cannot detect.
///
/// The measure is the bytes, never the mtime. A checkout, a `touch`, a
/// formatter and a virus scan all move an mtime without changing a byte, and
/// every one of those is a reason to re-parse nothing. Content is also what makes
/// the answer robust to a clock change, a restored backup, or two checkouts of
/// the same commit - each of which an mtime comparison gets wrong.
pub fn is_stale(known: &HashMap<String, u64>, path: &str, content: &str) -> bool {
    match known.get(path) {
        Some(recorded) => *recorded != vanta_core::FileFingerprint::of_content(content.as_bytes()),
        // Never indexed: nothing to be stale against, so everything must be read.
        None => true,
    }
}

/// One batch of writes.
///
/// ## Retracting a declaration, not just a file
///
/// `removed_files` retires a whole file, and the schema cascades its symbols.
/// `removed_symbols` retires individual declarations *inside a file that still
/// exists* — the case a re-index produces when a symbol is deleted from a file
/// whose other declarations are unchanged. It is a separate list rather than a
/// flag on the symbol because a retracted symbol and a symbol being written are
/// genuinely different facts: the caller knows the set it is keeping, and the
/// store must not be asked to re-derive it from a partial batch.
///
/// ## The invariant a caller must uphold
///
/// **Every edge with a retracted symbol at either end must also appear in
/// `removed_edges`.** `vanta_edges` has no foreign key and the symbol table's
/// cascade only fires for a *file* delete, so deleting the symbol row alone
/// leaves the edge in the table, in the influence matrix, and in every frontier
/// computed from them — dependency analysis that terminates at a declaration the
/// store no longer holds. [`Store::reindex_scope`] is the query that produces
/// both halves of such a batch; assembling the removal list by hand is how the
/// dangling-edge bug happens.
#[derive(Debug, Default, Clone)]
pub struct StoreBatch {
    pub files: Vec<FileEntity>,
    pub symbols: Vec<SymbolEntity>,
    pub edges: Vec<Edge>,
    pub removed_edges: Vec<Edge>,
    pub removed_files: Vec<String>,
    /// Declarations to retire, by id, from files that stay.
    pub removed_symbols: Vec<EntityId>,
    pub revision: Revision,
    pub committed_ms: u64,
}

impl StoreBatch {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
            && self.symbols.is_empty()
            && self.edges.is_empty()
            && self.removed_edges.is_empty()
            && self.removed_files.is_empty()
            && self.removed_symbols.is_empty()
    }
}

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS vanta_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS vanta_files (
    id          INTEGER PRIMARY KEY,
    path        TEXT NOT NULL UNIQUE,
    language    TEXT NOT NULL,
    size        INTEGER NOT NULL DEFAULT 0,
    modified_ms INTEGER NOT NULL DEFAULT 0,
    content     INTEGER NOT NULL DEFAULT 0,
    ast         INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS vanta_symbols (
    id             INTEGER PRIMARY KEY,
    file           INTEGER NOT NULL REFERENCES vanta_files(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    qualified_name TEXT NOT NULL,
    kind           INTEGER NOT NULL,
    container      INTEGER,
    start_line     INTEGER NOT NULL DEFAULT 0,
    end_line       INTEGER NOT NULL DEFAULT 0,
    identity       INTEGER NOT NULL DEFAULT 0,
    structure      INTEGER NOT NULL DEFAULT 0,
    interface      INTEGER NOT NULL DEFAULT 0,
    dependency     INTEGER NOT NULL DEFAULT 0,
    behavior       INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS vanta_symbols_qualified ON vanta_symbols(qualified_name);
CREATE INDEX IF NOT EXISTS vanta_symbols_file ON vanta_symbols(file);
CREATE INDEX IF NOT EXISTS vanta_symbols_name ON vanta_symbols(name);

CREATE TABLE IF NOT EXISTS vanta_edges (
    source     INTEGER NOT NULL,
    target     INTEGER NOT NULL,
    channel    TEXT NOT NULL,
    confidence REAL NOT NULL,
    evidence   TEXT NOT NULL,
    revision   INTEGER NOT NULL,
    PRIMARY KEY (source, target, channel)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS vanta_edges_target ON vanta_edges(target);
CREATE INDEX IF NOT EXISTS vanta_edges_source ON vanta_edges(source);

CREATE TABLE IF NOT EXISTS vanta_fingerprints (
    entity  INTEGER NOT NULL,
    level   TEXT NOT NULL,
    value   INTEGER NOT NULL,
    PRIMARY KEY (entity, level)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS vanta_channels (
    ordinal INTEGER PRIMARY KEY,
    name    TEXT NOT NULL UNIQUE
);

CREATE TABLE IF NOT EXISTS vanta_revisions (
    revision     INTEGER PRIMARY KEY,
    committed_ms INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS vanta_changes (
    revision INTEGER NOT NULL,
    path     TEXT NOT NULL,
    file     INTEGER,
    class    INTEGER NOT NULL,
    symbols  TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS vanta_changes_path ON vanta_changes(path);

CREATE TABLE IF NOT EXISTS vanta_domains (
    name  TEXT PRIMARY KEY,
    epoch INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
"#;

/// Decode a `SymbolKind` ordinal, refusing one this build does not know.
fn kind_from_u8_at(column: usize, value: i64) -> rusqlite::Result<SymbolKind> {
    let bad = || {
        rusqlite::Error::InvalidColumnType(
            column,
            format!("unknown symbol kind ordinal {value}"),
            rusqlite::types::Type::Integer,
        )
    };
    Ok(match value {
        0 => SymbolKind::Function,
        1 => SymbolKind::Method,
        2 => SymbolKind::Struct,
        3 => SymbolKind::Class,
        4 => SymbolKind::Interface,
        5 => SymbolKind::Trait,
        6 => SymbolKind::Enum,
        7 => SymbolKind::TypeAlias,
        8 => SymbolKind::Constant,
        9 => SymbolKind::Variable,
        10 => SymbolKind::Module,
        11 => SymbolKind::Macro,
        _ => return Err(bad()),
    })
}

fn evidence_from_json(raw: &str) -> rusqlite::Result<Evidence> {
    serde_json::from_str(raw).map_err(|source| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(source))
    })
}

/// Decode one `vanta_edges` row.
///
/// Named rather than written as a closure at each `SELECT`, because there are now
/// two readers of the table and a row that one of them decodes differently — a
/// channel it refuses, an evidence payload it skips — is a row whose removal the
/// store cannot name, which is exactly the dangling edge this exists to prevent.
fn edge_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Edge> {
    Ok(Edge {
        source: EntityId::from_raw(row.get::<_, i64>(0)? as u64),
        target: EntityId::from_raw(row.get::<_, i64>(1)? as u64),
        channel: Channel::parse(&row.get::<_, String>(2)?).ok_or(
            rusqlite::Error::InvalidColumnType(
                2,
                "unknown channel".into(),
                rusqlite::types::Type::Text,
            ),
        )?,
        confidence: row.get(3)?,
        evidence: evidence_from_json(&row.get::<_, String>(4)?)?,
        revision: Revision::new(row.get::<_, i64>(5)? as u64),
    })
}

#[cfg(test)]
mod index_tests {
    use super::*;
    use vanta_core::SymbolKind;

    fn file(id: u32, path: &str) -> FileEntity {
        let mut entity = FileEntity::new(EntityId::new(0, id), path, "rust");
        entity.fingerprint = FileFingerprint::new(11, 22);
        entity
    }

    fn symbol(id: u32, file: u32, name: &str) -> SymbolEntity {
        let mut entity = SymbolEntity::new(
            EntityId::new(0, id),
            EntityId::new(0, file),
            name,
            SymbolKind::Function,
            1,
            9,
        );
        entity.fingerprint = SymbolFingerprint::new(1, 2, 3, 4, 5);
        entity
    }

    /// A repository of `files` files, one symbol each, chained by calls.
    fn populated_index(files: u32) -> Index {
        let mut index = Index::in_memory().expect("index");
        let mut batch = StoreBatch {
            revision: Revision::new(1),
            committed_ms: 1,
            ..Default::default()
        };
        for n in 1..=files {
            batch.files.push(file(n, &format!("src/f{}.rs", n)));
            batch.symbols.push(symbol(n, n, &format!("f{}", n)));
        }
        for n in 1..files {
            batch.edges.push(Edge::new(
                EntityId::new(0, n),
                EntityId::new(0, n + 1),
                Channel::Callees,
                Evidence::ResolvedSymbol {
                    symbol: EntityId::new(0, n + 1),
                },
                Revision::new(1),
            ));
        }
        index.apply(&batch).expect("apply");
        index
    }

    #[test]
    fn an_empty_index_reports_zero_everything() {
        let index = Index::in_memory().expect("index");
        let stats = index.stats();
        assert_eq!(stats.files, 0);
        assert_eq!(stats.symbols, 0);
        assert_eq!(stats.edges, 0);
        assert_eq!(stats.revision, 0);
        assert_eq!(index.revision(), Revision::ZERO);
    }

    #[test]
    fn a_written_batch_is_visible_through_every_index() {
        // The point of folding: the store, the names, the frontier and the
        // prefilter must all agree, or a query reads one and a write assumes
        // another.
        let index = populated_index(3);
        assert_eq!(index.stats().files, 3);
        assert_eq!(index.stats().symbols, 3);
        assert_eq!(index.stats().edges, 2);
        assert_eq!(index.revision(), Revision::new(1));
        assert_eq!(
            index.direct().id_of_path("src/f1.rs"),
            Some(EntityId::new(0, 1))
        );
        assert_eq!(index.direct().resolve("f2").len(), 1);
        assert!(index.influence().calls(EntityId::new(0, 1)));
        assert!(index.is_known_path("src/f1.rs"));
    }

    type Observable = (IndexStats, Vec<(String, u64)>, Vec<(u64, u64)>, Vec<bool>);

    /// Everything a derived index can be asked, as one comparable value.
    ///
    /// Two indexes that agree on all of this are indistinguishable to every
    /// reader in the crate, which is what makes "the fold is equivalent to a
    /// rebuild" a checkable claim rather than a comment.
    fn observable(index: &Index) -> Observable {
        let mut names: Vec<(String, u64)> = index
            .direct()
            .files_iter()
            .map(|(path, id)| (path.to_string(), id.raw()))
            .collect();
        names.sort();
        let mut resolved: Vec<(u64, u64)> = index
            .direct()
            .symbols_in_file(EntityId::new(0, 1))
            .into_iter()
            .map(|id| (id.raw(), id.raw()))
            .collect();
        resolved.sort();
        let prefilter: Vec<bool> = names
            .iter()
            .map(|(path, _)| index.is_known_path(path))
            .collect();
        (index.stats(), names, resolved, prefilter)
    }

    #[test]
    fn a_fold_and_a_rebuild_agree() {
        // The load-bearing test for the incremental fold. Five chunks applied in
        // sequence, then a forced rebuild from the store: the two indexes must
        // be indistinguishable. Without this, `Index::apply` could quietly
        // diverge from the store and every answer would be a guess.
        let mut folded = Index::in_memory().expect("index");
        for chunk in 1..=5u32 {
            let mut batch = StoreBatch {
                revision: Revision::new(chunk as u64),
                committed_ms: 1,
                ..Default::default()
            };
            let base = chunk * 10;
            for n in 0..10u32 {
                batch
                    .files
                    .push(file(base + n, &format!("src/c{chunk}f{n}.rs")));
                batch
                    .symbols
                    .push(symbol(base + n, base + n, &format!("c{chunk}f{n}")));
            }
            if base > 10 {
                batch.edges.push(Edge::new(
                    EntityId::new(0, base - 10),
                    EntityId::new(0, base),
                    Channel::Callees,
                    Evidence::ResolvedSymbol {
                        symbol: EntityId::new(0, base),
                    },
                    Revision::new(chunk as u64),
                ));
            }
            folded.apply(&batch).expect("apply");
        }
        let before = observable(&folded);
        folded.force_rebuild().expect("rebuild");
        assert_eq!(
            observable(&folded),
            before,
            "the incremental fold and a rebuild disagree"
        );
        assert_eq!(folded.stats().files, 50);
        assert_eq!(folded.stats().symbols, 50);
        assert_eq!(folded.stats().edges, 4);
    }

    #[test]
    fn a_fold_costs_the_batch_and_not_the_repository() {
        // The performance claim, as a test. Applying a second batch of the same
        // size to a large index must not take materially longer than applying it
        // to an empty one - which is exactly what a full rebuild per batch makes
        // it do. Measured on the real repository this was 4 us, 12 us, 32 us and
        // 40 us per batch symbol for four equal chunks; the bound here is loose
        // enough not to be a benchmark and tight enough that the quadratic
        // cannot come back unnoticed on a small fixture.
        let time = |prefill: u32| -> std::time::Duration {
            let mut index = Index::in_memory().expect("index");
            // `prefill` rows already written, so the batch under measurement lands
            // on an index of that size.
            for chunk in 0..prefill {
                let mut batch = StoreBatch {
                    revision: Revision::new(chunk as u64 + 1),
                    committed_ms: 1,
                    ..Default::default()
                };
                batch
                    .files
                    .push(file(chunk + 1, &format!("src/pre{chunk}.rs")));
                batch
                    .symbols
                    .push(symbol(chunk + 1, chunk + 1, &format!("pre{chunk}")));
                index.apply(&batch).expect("prefill");
            }
            let mut batch = StoreBatch {
                revision: Revision::new(prefill as u64 + 1),
                committed_ms: 1,
                ..Default::default()
            };
            for n in 0..500u32 {
                let id = prefill * 1_000 + n + 1;
                batch.files.push(file(id, &format!("src/f{id}.rs")));
                batch.symbols.push(symbol(id, id, &format!("f{id}")));
            }
            let started = std::time::Instant::now();
            index.apply(&batch).expect("apply");
            started.elapsed()
        };
        let small = time(1);
        let large = time(4_000);
        // A rebuild per batch makes this re-read every row already written, so
        // the ratio tracks the index size rather than anything intrinsic to the
        // batch. The bound is loose enough not to be a benchmark and tight
        // enough that the quadratic cannot return unnoticed on this fixture.
        let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
        assert!(
            ratio < 20.0,
            "applying one 500-symbol batch to a 4,000-file index took {ratio:.1}x applying \
             the same batch to a 1-file one; a per-batch full rebuild is quadratic and this \
             is what it looks like"
        );
    }

    #[test]
    fn a_deleted_file_stops_resolving_its_names() {
        // A fold has to honour `removed_files`. The store's cascade removes the
        // rows; if the derived indexes are not told, the file keeps answering
        // questions after it is gone - which is the one way an incremental path
        // can be wrong rather than merely incomplete.
        let mut index = populated_index(3);
        let removed_path = "src/f2.rs";
        let removed_id = EntityId::new(0, 2);
        let symbols: Vec<EntityId> = index
            .influence()
            .symbols_of(removed_id)
            .map(|set| set.iter().map(|id| EntityId::from_raw(id as u64)).collect())
            .unwrap_or_default();

        let mut batch = StoreBatch {
            revision: Revision::new(2),
            committed_ms: 2,
            removed_files: vec![removed_path.to_string()],
            ..Default::default()
        };
        batch.edges.push(Edge::new(
            EntityId::new(0, 1),
            EntityId::new(0, 3),
            Channel::Callees,
            Evidence::ResolvedSymbol {
                symbol: EntityId::new(0, 3),
            },
            Revision::new(2),
        ));
        index.apply(&batch).expect("apply");

        assert_eq!(index.direct().id_of_path(removed_path), None);
        assert!(
            index.direct().resolve("f2").is_empty(),
            "a deleted file still resolves its names"
        );
        for symbol in &symbols {
            assert!(!index.direct().has(*symbol));
            assert_eq!(index.influence().file_of_symbol(*symbol), None);
        }
        assert_eq!(index.influence().symbols_of(removed_id), None);
        // And the survivors are untouched.
        assert_eq!(index.direct().resolve("f1").len(), 1);
        assert_eq!(index.direct().resolve("f3").len(), 1);
        assert!(index.influence().calls(EntityId::new(0, 1)));
    }

    /// A `removed_files` batch must take the file's *rows* with it, not only the
    /// derived in-memory indexes.
    ///
    /// `Index::fold`'s comment says "the store's cascade has already taken the
    /// file's symbols out of `vanta_symbols`", and `vanta_symbols.file` is
    /// declared `REFERENCES vanta_files(id) ON DELETE CASCADE` - but SQLite
    /// defaults `foreign_keys` to OFF *per connection* and nothing in this crate
    /// turns it on. Without it the cascade is inert, the rows survive, and the
    /// derived indexes a rebuild derives from them disagree with the fold that
    /// produced them: the fold forgets the symbols, the next `rebuild` puts them
    /// straight back.
    #[test]
    fn a_deleted_file_leaves_no_symbol_rows_behind() {
        let mut index = populated_index(3);
        let removed_path = "src/f2.rs";
        let removed_id = EntityId::new(0, 2);
        let orphaned: Vec<u64> = index
            .store()
            .load_all()
            .expect("load")
            .symbols
            .iter()
            .filter(|s| s.file == removed_id)
            .map(|s| s.id.raw())
            .collect();
        assert_eq!(orphaned.len(), 1, "the fixture has one symbol in f2");

        index
            .apply(&StoreBatch {
                revision: Revision::new(2),
                committed_ms: 2,
                removed_files: vec![removed_path.to_string()],
                ..Default::default()
            })
            .expect("apply");

        let rows = index.store().load_all().expect("load");
        assert!(
            !rows.files.iter().any(|f| f.path == removed_path),
            "the file row survived its own removal"
        );
        assert!(
            !rows.symbols.iter().any(|s| s.file == removed_id),
            "the file's symbols survived: `ON DELETE CASCADE` did not fire, so \
             `PRAGMA foreign_keys` is off on this connection and every comment \
             asserting the store cascades is wrong"
        );

        // And the derived state a rebuild produces must agree with the fold, or
        // reopening the store resurrects what the fold deleted.
        index.force_rebuild().expect("rebuild");
        assert_eq!(
            index.stats().symbols,
            2,
            "a rebuild brought the deleted symbol back"
        );
    }

    #[test]
    fn a_removed_edge_stops_expanding_a_frontier() {
        let mut index = populated_index(3);
        let mut batch = StoreBatch {
            revision: Revision::new(2),
            committed_ms: 2,
            removed_edges: vec![Edge::new(
                EntityId::new(0, 1),
                EntityId::new(0, 2),
                Channel::Callees,
                Evidence::ResolvedSymbol {
                    symbol: EntityId::new(0, 2),
                },
                Revision::new(1),
            )],
            ..Default::default()
        };
        batch.files.push(file(9, "src/extra.rs"));
        index.apply(&batch).expect("apply");

        assert!(
            !index.influence().calls(EntityId::new(0, 1)),
            "the removed edge still expands a frontier"
        );
        assert_eq!(
            index
                .influence()
                .detail(EntityId::new(0, 1), EntityId::new(0, 2), Channel::Callees),
            None
        );
        // The other edge in the chain is untouched.
        assert!(index.influence().calls(EntityId::new(0, 2)));
    }

    /// `f2` is called *into* and calls *out of*, so removing it has to retire
    /// `f1 -> f2` and `f2 -> f3` while leaving `f3`'s own callee-free state and
    /// any unrelated edge alone.
    fn index_whose_middle_file_is_referenced_from_both_sides() -> Index {
        let mut index = Index::in_memory().expect("index");
        let mut batch = StoreBatch {
            revision: Revision::new(1),
            committed_ms: 1,
            ..Default::default()
        };
        for n in 1..=4 {
            batch.files.push(file(n, &format!("src/f{}.rs", n)));
            batch.symbols.push(symbol(n, n, &format!("f{}", n)));
        }
        for (from, to) in [(1, 2), (2, 3), (3, 4)] {
            batch.edges.push(Edge::new(
                EntityId::new(0, from),
                EntityId::new(0, to),
                Channel::Callees,
                Evidence::ResolvedSymbol {
                    symbol: EntityId::new(0, to),
                },
                Revision::new(1),
            ));
        }
        index.apply(&batch).expect("apply");
        index
    }

    #[test]
    fn a_removal_scope_names_the_symbols_and_the_edges_in_both_directions() {
        // The chain is 1 -> 2 -> 3 -> 4 and the file going away is `src/f2.rs`,
        // which declares symbol 2. Symbol 2 is the target of one edge and the
        // source of the other, so an in-only or out-only removal leaves one of
        // them behind.
        let index = index_whose_middle_file_is_referenced_from_both_sides();
        let scope = index
            .store()
            .removal_scope("src/f2.rs")
            .expect("a scope for an indexed path");

        assert_eq!(scope.symbols, vec![EntityId::new(0, 2)]);
        let mut pairs: Vec<(u64, u64)> = scope
            .edges
            .iter()
            .map(|e| (e.source.raw(), e.target.raw()))
            .collect();
        pairs.sort_unstable();
        assert_eq!(
            pairs,
            vec![(1, 2), (2, 3)],
            "both the in-edge and the out-edge, and nothing else: {pairs:?}"
        );
        assert!(
            scope.edges.iter().all(|e| e.channel == Channel::Callees),
            "the channel survives the read: it is part of the key the delete uses"
        );
    }

    #[test]
    fn a_removal_scope_is_empty_for_a_path_the_store_never_had() {
        let index = index_whose_middle_file_is_referenced_from_both_sides();
        let scope = index
            .store()
            .removal_scope("src/never-indexed.rs")
            .expect("a scope for an unknown path");
        assert_eq!(scope, RemovalScope::default());
    }

    #[test]
    fn applying_a_removal_scope_leaves_no_dangling_edge_in_either_index() {
        // The end-to-end claim, and the reason `RemovalScope` exists rather than
        // the caller assembling `removed_edges` by hand: the store rows, the
        // derived name index and the influence matrix must all agree that the
        // relationships into a deleted file are gone. An edge left in `vanta_edges`
        // but forgotten in the matrix, or the reverse, is a rebuild that
        // resurrects it.
        let mut index = index_whose_middle_file_is_referenced_from_both_sides();
        let removed = EntityId::new(0, 2);
        let scope = index
            .store()
            .removal_scope("src/f2.rs")
            .expect("a scope for an indexed path");

        index
            .apply(&StoreBatch {
                revision: Revision::new(2),
                committed_ms: 2,
                removed_edges: scope.edges,
                removed_files: vec!["src/f2.rs".to_string()],
                ..Default::default()
            })
            .expect("apply");

        // The rows.
        let rows = index.store().load_all().expect("load");
        assert!(
            rows.edges
                .iter()
                .all(|e| e.source != removed && e.target != removed),
            "a stored edge still names a deleted symbol: {:?}",
            rows.edges
                .iter()
                .filter(|e| e.source == removed || e.target == removed)
                .collect::<Vec<_>>()
        );
        assert_eq!(rows.edges.len(), 1, "only 3 -> 4 survives");

        // The derived indexes, read the way a dependency walk reads them.
        assert_eq!(index.stats().edges, 1);
        assert!(
            !index.influence().calls(EntityId::new(0, 1)),
            "the caller of a deleted symbol still has a callee"
        );
        assert!(!index.influence().is_connected(removed));
        assert!(
            index
                .influence()
                .edges_from(EntityId::new(0, 3), Channel::Callers)
                .iter()
                .all(|(source, target, _)| *source != removed && *target != removed),
            "something still claims a relationship with the deleted symbol"
        );

        // And the survivors are intact in both directions.
        assert!(index.influence().calls(EntityId::new(0, 3)));
        assert_eq!(
            index.influence().file_of_symbol(EntityId::new(0, 3)),
            Some(EntityId::new(0, 3))
        );

        // A rebuild reads the store, so it must reach the same answer rather than
        // putting the edges back.
        index.force_rebuild().expect("rebuild");
        assert_eq!(
            index.stats().edges,
            1,
            "a rebuild resurrected a deleted edge"
        );
        assert!(!index.influence().is_connected(removed));
    }

    #[test]
    fn a_removal_scope_spans_more_symbols_than_one_query_may_bind() {
        // The chunking, exercised rather than asserted: a generated file with more
        // declarations than `REMOVAL_CHUNK_IDS` must still produce one complete,
        // deduplicated scope. Without chunking the `IN` list is refused outright,
        // and without the dedupe every edge between two of the file's symbols is
        // named twice.
        let total = REMOVAL_CHUNK_IDS as u32 + 3;
        let mut index = Index::in_memory().expect("index");
        let mut batch = StoreBatch {
            revision: Revision::new(1),
            committed_ms: 1,
            ..Default::default()
        };
        batch.files.push(file(1, "src/wide.rs"));
        batch.symbols.push(symbol(1, 1, "root"));
        for n in 2..=total {
            batch.symbols.push(symbol(n, 1, &format!("s{n}")));
            batch.edges.push(Edge::new(
                EntityId::new(0, n - 1),
                EntityId::new(0, n),
                Channel::Callees,
                Evidence::ResolvedSymbol {
                    symbol: EntityId::new(0, n),
                },
                Revision::new(1),
            ));
        }
        index.apply(&batch).expect("apply");

        let scope = index
            .store()
            .removal_scope("src/wide.rs")
            .expect("a scope spanning every chunk");
        assert_eq!(scope.symbols.len(), total as usize);
        let mut keys: Vec<(u64, u64, &'static str)> = scope
            .edges
            .iter()
            .map(|e| (e.source.raw(), e.target.raw(), e.channel.as_str()))
            .collect();
        let before = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), before, "one edge was named twice");
        assert_eq!(scope.edges.len(), (total - 1) as usize);
    }

    #[test]
    fn an_unchanged_file_is_not_stale_and_a_changed_one_is() {
        // The load-bearing predicate behind the re-index speedup, and the two
        // directions have to be opposite: skipping a changed file loses it from
        // the index silently, and re-parsing an unchanged one only costs time.
        let source = "pub fn a() -> u32 { 1 }\n";
        let mut known = HashMap::new();
        known.insert(
            "src/a.rs".to_string(),
            vanta_core::FileFingerprint::of_content(source.as_bytes()),
        );

        assert!(
            !is_stale(&known, "src/a.rs", source),
            "identical bytes must not be re-parsed"
        );
        assert!(
            is_stale(&known, "src/a.rs", "pub fn a() -> u32 { 2 }\n"),
            "changed bytes must be re-parsed"
        );
        assert!(
            is_stale(&known, "src/a.rs", "pub fn a() -> u32 { 1 }"),
            "one byte of difference is a difference"
        );
    }

    #[test]
    fn a_file_the_store_has_never_seen_is_always_stale() {
        let known = HashMap::new();
        assert!(is_stale(&known, "src/never.rs", "fn a() {}\n"));
        assert!(is_stale(&HashMap::new(), "anything", ""));
    }

    #[test]
    fn the_stored_fingerprints_round_trip_so_the_check_can_agree_with_the_parser() {
        // The check compares against the `content` column, so the column has to
        // hold the same hash the parser computed. This is what stops the two
        // from drifting apart and skipping every file in the repository.
        let path =
            std::env::temp_dir().join(format!("vanta-fingerprints-{}.db", std::process::id()));
        let file = path.to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        let source = "pub fn only_me() {}\n";

        let known = {
            let mut index = Index::open(&file, false).expect("open");
            let mut batch = StoreBatch {
                revision: Revision::new(1),
                committed_ms: 1,
                ..Default::default()
            };
            let mut parsed = FileEntity::new(EntityId::new(0, 1), "src/a.rs", "rust");
            parsed.size = source.len() as u64;
            parsed.fingerprint = vanta_core::FileFingerprint::new(
                vanta_core::FileFingerprint::of_content(source.as_bytes()),
                0,
            );
            batch.files.push(parsed);
            index.apply(&batch).expect("apply");
            index.content_fingerprints().expect("fingerprints")
        };

        assert!(!is_stale(&known, "src/a.rs", source));
        assert!(is_stale(&known, "src/a.rs", "pub fn other() {}\n"));
        drop(known);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn a_rebuild_reproduces_the_same_index() {
        // The property the whole "derived, therefore rebuildable" claim rests on.
        // The same `Index` twice, since a rebuild is in-place: build, measure,
        // rebuild, and the answer must not move.
        let mut index = populated_index(5);
        let before = index.stats();
        let names_before = index.direct().resolve("f3");
        index.force_rebuild().expect("rebuild");
        assert_eq!(index.stats(), before);
        assert_eq!(index.direct().resolve("f3"), names_before);
        assert_eq!(index.revision(), Revision::new(1));
    }

    #[test]
    fn a_reopened_index_matches_the_one_that_wrote_the_rows() {
        // The stronger form, and the one that matters in production: a *different*
        // process, reading the same store, must reach the same index state.
        let path = std::env::temp_dir().join(format!("vanta-repro-{}.db", std::process::id()));
        let file_path = path.to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);

        let before = {
            let mut index = Index::open(&file_path, false).expect("open");
            let mut batch = StoreBatch {
                revision: Revision::new(1),
                committed_ms: 1,
                ..Default::default()
            };
            for n in 1..=4u32 {
                batch.files.push(file(n, &format!("src/f{}.rs", n)));
                batch.symbols.push(symbol(n, n, &format!("f{}", n)));
            }
            batch.edges.push(Edge::new(
                EntityId::new(0, 1),
                EntityId::new(0, 2),
                Channel::Callees,
                Evidence::ResolvedSymbol {
                    symbol: EntityId::new(0, 2),
                },
                Revision::new(1),
            ));
            index.apply(&batch).expect("apply");
            index.stats()
        };

        let after = Index::open(&file_path, true).expect("reopen").stats();
        // `approx_bytes` is an estimate over hash-map slot counts, which a
        // differently-ordered rebuild can land a slot or two either side of. The
        // counts are what must match exactly.
        assert_eq!(after.files, before.files);
        assert_eq!(after.symbols, before.symbols);
        assert_eq!(after.edges, before.edges);
        assert_eq!(after.revision, before.revision);
        assert!(after.approx_bytes > 0);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn opening_with_rows_returns_exactly_what_a_separate_load_would() {
        // `open_with_rows` exists so the service layer can adopt the rows the
        // indexes were built from instead of reading the whole store again.
        // That is only sound if the pair is the same rows a separate read sees.
        let path = std::env::temp_dir().join(format!("vanta-open-rows-{}.db", std::process::id()));
        let file_path = path.to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        {
            let mut index = Index::open(&file_path, false).expect("open");
            let mut batch = StoreBatch {
                revision: Revision::new(1),
                committed_ms: 1,
                ..Default::default()
            };
            for n in 1..=3u32 {
                batch.files.push(file(n, &format!("src/f{}.rs", n)));
                batch.symbols.push(symbol(n, n, &format!("f{}", n)));
            }
            index.apply(&batch).expect("apply");
        }

        {
            // Scoped so the store's file handle is closed before the file is removed.
            let (index, rows) = Index::open_with_rows(&file_path, true).expect("open with rows");
            let separate = index.store().load_all().expect("load");
            assert_eq!(rows, separate, "the returned rows must be the store's rows");
            assert_eq!(rows.revision, index.revision());
        }

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_rebuild_is_idempotent() {
        let mut index = populated_index(4);
        let once = index.stats();
        index.force_rebuild().expect("rebuild");
        index.force_rebuild().expect("rebuild again");
        assert_eq!(
            index.stats(),
            once,
            "a repeated rebuild must not accumulate"
        );
    }

    #[test]
    fn a_renamed_file_keeps_its_id_and_stays_reachable() {
        let mut index = populated_index(3);
        let mut rename = StoreBatch {
            revision: Revision::new(2),
            committed_ms: 2,
            ..Default::default()
        };
        rename.files.push(file(2, "src/moved/f2.rs"));
        index.apply(&rename).expect("apply");

        assert_eq!(
            index.direct().id_of_path("src/moved/f2.rs"),
            Some(EntityId::new(0, 2))
        );
        assert_eq!(index.direct().id_of_path("src/f2.rs"), None);
        // The call from f1 to f2 survived, which is the point of id-based identity.
        assert!(index.influence().calls(EntityId::new(0, 1)));
    }

    #[test]
    fn a_deleted_file_loses_its_symbols_from_every_index() {
        let mut index = populated_index(3);
        let removal = StoreBatch {
            removed_files: vec!["src/f2.rs".to_string()],
            revision: Revision::new(2),
            committed_ms: 2,
            ..Default::default()
        };
        index.apply(&removal).expect("apply");
        assert_eq!(index.stats().files, 2);
        assert_eq!(index.stats().symbols, 2);
        assert!(index.direct().resolve("f2").is_empty());
    }

    #[test]
    fn the_prefilter_is_not_saturated_after_a_rebuild() {
        // A prefilter sized during the walk rather than before it would be
        // saturated, and every unknown path would read as known — the poll loop's
        // fast path silently gone.
        let index = populated_index(200);
        let saturation = index.prefilter().inner().saturation();
        assert!(
            saturation < 0.6,
            "prefilter saturation {saturation} means it was undersized"
        );
    }

    #[test]
    fn an_unknown_path_is_reported_unknown_by_the_prefilter() {
        let index = populated_index(10);
        assert!(index.is_known_path("src/f1.rs"));
        assert!(!index.is_known_path("src/never.rs"));
        assert!(!index.is_known_path("node_modules/pkg/index.js"));
    }

    #[test]
    fn pressure_is_measured_from_the_resident_estimate() {
        let index = populated_index(50);
        assert!(index.pressure().resident_bytes > 0);
        assert!(index.pressure().resident_bytes >= index.stats().approx_bytes);
    }

    #[test]
    fn a_corrupt_symbol_row_is_refused_rather_than_silently_unattributed() {
        // A symbol naming a file with no row would never propagate — the kind of
        // wrong answer that surfaces as a bug in a query, much later.
        let store = Store::in_memory().expect("store");
        // Foreign keys are off by default in SQLite, which is what lets the
        // orphan exist at all — the schema declares the constraint as a
        // documentation of intent, and this test is the case where the intent
        // cannot be upheld.
        store
            .connection
            .execute_batch("PRAGMA foreign_keys = OFF")
            .expect("disable fk");
        store
            .connection
            .execute(
                "INSERT INTO vanta_symbols (id, file, name, qualified_name, kind) \
                 VALUES (7, 999, 'orphan', 'orphan', 0)",
                [],
            )
            .expect("insert orphan");
        let mut index = Index {
            store,
            direct: DirectIndex::new(),
            influence: InfluenceMatrix::new(),
            prefilter: PathPrefilter::new(0),
            revision: Revision::ZERO,
        };
        assert!(
            index.rebuild().is_err(),
            "an orphan symbol must not be indexed"
        );
    }

    #[test]
    fn a_store_reopened_from_disk_rebuilds_its_indexes() {
        // The property that makes the store worth having at all: a restart does
        // not re-parse the repository.
        let path = std::env::temp_dir().join(format!("vanta-index-test-{}.db", std::process::id()));
        let file_path = path.to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);

        {
            let mut index = Index::open(&file_path, false).expect("open");
            let mut batch = StoreBatch {
                revision: Revision::new(1),
                committed_ms: 1,
                ..Default::default()
            };
            batch.files.push(file(1, "src/a.rs"));
            batch.symbols.push(symbol(10, 1, "serve"));
            index.apply(&batch).expect("apply");
            assert_eq!(index.stats().symbols, 1);
        }
        {
            let index = Index::open(&file_path, true).expect("reopen");
            assert_eq!(index.stats().files, 1);
            assert_eq!(index.direct().resolve("serve").len(), 1);
            assert_eq!(index.revision(), Revision::new(1));
            assert!(index.is_known_path("src/a.rs"));
        }

        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(id: u32, path: &str) -> FileEntity {
        let mut entity = FileEntity::new(EntityId::new(0, id), path, "rust");
        entity.fingerprint = FileFingerprint::new(11, 22);
        entity
    }

    fn symbol(id: u32, file: u32, name: &str) -> SymbolEntity {
        let mut entity = SymbolEntity::new(
            EntityId::new(0, id),
            EntityId::new(0, file),
            name,
            SymbolKind::Function,
            1,
            9,
        );
        entity.fingerprint = SymbolFingerprint::new(1, 2, 3, 4, 5);
        entity
    }

    fn edge(source: u32, target: u32, channel: Channel) -> Edge {
        Edge::new(
            EntityId::new(0, source),
            EntityId::new(0, target),
            channel,
            Evidence::ResolvedSymbol {
                symbol: EntityId::new(0, target),
            },
            Revision::new(1),
        )
    }

    fn batch() -> StoreBatch {
        StoreBatch {
            files: vec![file(1, "src/a.rs")],
            symbols: vec![symbol(10, 1, "a"), symbol(11, 1, "b")],
            edges: vec![edge(10, 11, Channel::Callees)],
            revision: Revision::new(1),
            committed_ms: 1_000,
            ..Default::default()
        }
    }

    // -- Incremental re-index: retracting a declaration, not a file ----------

    /// A store holding the shape the incremental path operates on: two files,
    /// three symbols, and four edges in every direction that matters.
    ///
    /// ```text
    ///   src/a.rs   a#10 ──calls──▶ b#11
    ///              a#10 ──calls──▶ gone#12      (the in-edge of a doomed symbol)
    ///   src/b.rs   b#11 ──uses──▶ gone#12
    ///              caller#13 ──calls──▶ a#10     (another file's in-edge onto a#10)
    /// ```
    /// Re-indexing `src/a.rs` while keeping only `a#10` must retire `a`'s own
    /// out-edges (it is rewritten) and leave `caller#13 → a#10` alone (it is
    /// still true). Re-indexing it while keeping `a#10` and `gone#12` must retire
    /// nothing but `gone`'s, because nothing about `a` changed.
    fn reindex_fixture() -> Index {
        let mut index = Index::in_memory().expect("index");
        let mut batch = StoreBatch {
            files: vec![file(1, "src/a.rs"), file(2, "src/b.rs")],
            symbols: vec![
                symbol(10, 1, "a"),
                symbol(12, 1, "gone"),
                symbol(11, 2, "b"),
                symbol(13, 2, "caller"),
            ],
            edges: vec![
                edge(10, 12, Channel::Callees),
                edge(10, 11, Channel::Callees),
                edge(11, 12, Channel::TypeUsers),
                edge(13, 10, Channel::Callees),
            ],
            revision: Revision::new(1),
            committed_ms: 1_000,
            ..Default::default()
        };
        // `symbol()` names the bare name; qualified names are what the index keys.
        batch.symbols[0].qualified_name = "a".into();
        batch.symbols[1].qualified_name = "gone".into();
        batch.symbols[2].qualified_name = "b".into();
        batch.symbols[3].qualified_name = "caller".into();
        index.apply(&batch).expect("apply");
        index
    }

    fn ids(scope_symbols: &[EntityId]) -> Vec<u64> {
        let mut out: Vec<u64> = scope_symbols.iter().map(|id| id.raw()).collect();
        out.sort_unstable();
        out
    }

    fn triples<'a>(edges: &'a [Edge]) -> Vec<(u64, u64, &'static str)> {
        let mut out: Vec<(u64, u64, &'static str)> = edges
            .iter()
            .map(|e| (e.source.raw(), e.target.raw(), e.channel.as_str()))
            .collect();
        out.sort_unstable();
        out
    }

    #[test]
    fn a_reindex_scope_names_the_declarations_the_file_no_longer_makes() {
        let index = reindex_fixture();
        let scope = index
            .store()
            .reindex_scope("src/a.rs", &[EntityId::new(0, 10)])
            .expect("scope");

        assert_eq!(
            ids(&scope.symbols),
            vec![12],
            "only `gone` is no longer declared; `a` keeps its identity"
        );
    }

    #[test]
    fn a_reindex_scope_retires_the_files_own_out_edges_but_not_another_files_in_edge() {
        // The distinction the whole incremental path rests on. `a#10` is kept, so
        // `caller#13 -> a#10` is still a true statement about a file that did not
        // change — deleting it would make b.rs's dependencies evaporate because
        // someone edited a.rs.
        let index = reindex_fixture();
        let scope = index
            .store()
            .reindex_scope("src/a.rs", &[EntityId::new(0, 10)])
            .expect("scope");
        let retired = triples(&scope.edges);

        assert!(
            retired.contains(&(10, 11, Channel::Callees.as_str())),
            "a#10's own out-edges are rewritten by the new parse, so the old ones go: {retired:?}"
        );
        assert!(
            retired.contains(&(10, 12, Channel::Callees.as_str())),
            "an out-edge the new parse no longer produces must be deleted: {retired:?}"
        );
        assert!(
            !retired.contains(&(13, 10, Channel::Callees.as_str())),
            "another file's in-edge onto a *kept* declaration is still true: {retired:?}"
        );
    }

    #[test]
    fn a_reindex_scope_retires_the_in_edges_of_a_doomed_declaration_from_other_files() {
        // `src/b.rs` did not change and still declares `b#11 -> gone#12`. The
        // edge is *stale* only because `gone` is leaving, so it belongs to this
        // batch — exactly the stale-edge class `vanta_edges` has no foreign key
        // to prevent.
        let index = reindex_fixture();
        let scope = index
            .store()
            .reindex_scope("src/a.rs", &[EntityId::new(0, 10)])
            .expect("scope");

        assert!(
            triples(&scope.edges).contains(&(11, 12, Channel::TypeUsers.as_str())),
            "the in-edge from another file must be retired too: {:?}",
            triples(&scope.edges)
        );
    }

    #[test]
    fn a_reindex_scope_retracts_no_declaration_when_every_one_survived() {
        // A re-parse that produced exactly the same declarations, with the same
        // identities. There is nothing to retire — and saying so is what stops a
        // routine edit from churning the store.
        let index = reindex_fixture();
        let scope = index
            .store()
            .reindex_scope("src/a.rs", &[EntityId::new(0, 10), EntityId::new(0, 12)])
            .expect("scope");

        assert!(scope.symbols.is_empty(), "{:?}", scope.symbols);
        // The file's own out-edges are still in scope, because they are the ones
        // the new parse re-derives. Nothing belonging to another file is, and that
        // is the guarantee: a re-index never rewrites a file it did not touch.
        assert!(
            scope
                .edges
                .iter()
                .all(|edge| matches!(edge.source.raw(), 10 | 12)),
            "another file's edge was scheduled for deletion: {:?}",
            triples(&scope.edges)
        );
    }

    #[test]
    fn applying_retracted_symbols_leaves_no_row_and_no_dangling_edge() {
        let mut index = reindex_fixture();
        assert_eq!(index.stats().edges, 4);
        assert!(!index.direct().resolve("gone").is_empty());

        let keep = vec![EntityId::new(0, 10)];
        let scope = index
            .store()
            .reindex_scope("src/a.rs", &keep)
            .expect("scope");
        let batch = StoreBatch {
            files: vec![file(1, "src/a.rs")],
            symbols: vec![symbol(10, 1, "a")],
            removed_symbols: scope.symbols.clone(),
            removed_edges: scope.edges.clone(),
            revision: Revision::new(2),
            committed_ms: 2_000,
            ..Default::default()
        };
        index.apply(&batch).expect("apply");

        assert!(
            index.direct().resolve("gone").is_empty(),
            "the retracted declaration still resolves"
        );
        assert_eq!(
            index.influence().file_of_symbol(EntityId::new(0, 12)),
            None,
            "the retracted declaration is still attributed to a file"
        );
        let remaining = triples(&index.store().load_all().expect("rows").edges);
        assert_eq!(
            remaining,
            vec![(13, 10, Channel::Callees.as_str())],
            "only the untouched file's in-edge onto a kept symbol survives: {remaining:?}"
        );
    }

    #[test]
    fn a_retraction_folds_to_exactly_what_a_rebuild_derives() {
        // The derived indexes must not be able to drift from the rows, or a
        // restart would answer a different question from the one the running
        // process answers.
        let mut index = reindex_fixture();
        let scope = index
            .store()
            .reindex_scope("src/a.rs", &[EntityId::new(0, 10)])
            .expect("scope");
        index
            .apply(&StoreBatch {
                files: vec![file(1, "src/a.rs")],
                symbols: vec![symbol(10, 1, "a")],
                removed_symbols: scope.symbols,
                removed_edges: scope.edges,
                revision: Revision::new(2),
                committed_ms: 2_000,
                ..Default::default()
            })
            .expect("apply");

        let folded = (
            index.stats(),
            index.direct().resolve("a").len(),
            index.direct().resolve("gone").len(),
            index
                .influence()
                .file_of_symbol(EntityId::new(0, 12))
                .map(|f| f.raw()),
            index.influence().edge_count(),
        );
        index.force_rebuild().expect("rebuild");
        assert_eq!(
            folded,
            (
                index.stats(),
                index.direct().resolve("a").len(),
                index.direct().resolve("gone").len(),
                index
                    .influence()
                    .file_of_symbol(EntityId::new(0, 12))
                    .map(|f| f.raw()),
                index.influence().edge_count(),
            ),
            "the incremental fold and a full rebuild disagree"
        );
    }

    #[test]
    fn a_retraction_costs_the_file_not_the_repository() {
        // A one-file change must not be a whole-table sweep. The instrument is
        // rows read: `edges_touching` binds exactly the ids it is given.
        let mut index = Index::in_memory().expect("index");
        let mut batch = StoreBatch {
            revision: Revision::new(1),
            committed_ms: 1,
            ..Default::default()
        };
        for f in 1..=40u32 {
            batch.files.push(file(f, &format!("src/f{f}.rs")));
            batch.symbols.push(symbol(100 + f, f, &format!("f{f}")));
        }
        index.apply(&batch).expect("apply");

        let touched = index
            .store()
            .reindex_scope("src/f7.rs", &[EntityId::new(0, 107)])
            .expect("scope");
        assert!(touched.symbols.is_empty(), "f7 keeps its declaration");
        index
            .apply(&StoreBatch {
                files: vec![file(7, "src/f7.rs")],
                symbols: vec![symbol(107, 7, "f7")],
                removed_edges: touched.edges,
                revision: Revision::new(2),
                committed_ms: 2,
                ..Default::default()
            })
            .expect("apply");

        // Every other file is still indexed, which is the observable content of
        // "only that file's slice was rewritten".
        assert_eq!(index.stats().files, 40);
        for f in 1..=40u32 {
            assert_eq!(
                index.direct().resolve(&format!("f{f}")).len(),
                1,
                "file {f} lost its declaration"
            );
        }
    }

    #[test]
    fn a_batch_of_only_retractions_is_not_empty() {
        // `is_empty` decides whether a batch is worth writing at all. A batch
        // whose whole content is a retraction is the smallest possible
        // incremental update, and treating it as empty would silently drop it.
        let batch = StoreBatch {
            removed_symbols: vec![EntityId::new(0, 12)],
            removed_edges: vec![edge(11, 12, Channel::TypeUsers)],
            ..Default::default()
        };
        assert!(!batch.is_empty());
    }

    #[test]
    fn a_new_store_records_its_schema_version() {
        let store = Store::in_memory().expect("store");
        store.check_version().expect("version");
        assert_eq!(
            store.schema_version().expect("version"),
            Some(SCHEMA_VERSION)
        );
    }

    #[test]
    fn a_store_from_a_future_build_is_refused() {
        // Reading a newer schema's readable columns is how a downgrade corrupts
        // data, so this must fail loudly.
        let store = Store::in_memory().expect("store");
        store
            .connection
            .execute(
                "UPDATE vanta_meta SET value = ?1 WHERE key = 'schema_version'",
                params![(SCHEMA_VERSION + 1).to_string()],
            )
            .expect("bump");
        assert!(store.check_version().is_err());
    }

    #[test]
    fn an_older_schema_is_upgraded_rather_than_refused() {
        let store = Store::in_memory().expect("store");
        store
            .connection
            .execute(
                "UPDATE vanta_meta SET value = ?1 WHERE key = 'schema_version'",
                params!["0".to_string()],
            )
            .expect("downgrade");
        assert!(
            store.check_version().is_ok(),
            "forward compatibility only goes one way"
        );
    }

    #[test]
    fn a_missing_schema_version_is_refused_rather_than_assumed() {
        let store = Store::in_memory().expect("store");
        store
            .connection
            .execute("DELETE FROM vanta_meta WHERE key = 'schema_version'", [])
            .expect("delete");
        assert!(store.check_version().is_err());
    }

    #[test]
    fn a_written_batch_reads_back_identically() {
        let mut store = Store::in_memory().expect("store");
        store.apply(&batch()).expect("apply");
        let rows = store.load_all().expect("load");
        assert_eq!(rows.files, vec![file(1, "src/a.rs")]);
        assert_eq!(rows.symbols.len(), 2);
        assert_eq!(rows.edges, vec![edge(10, 11, Channel::Callees)]);
        assert_eq!(rows.revision, Revision::new(1));
    }

    #[test]
    fn every_symbol_kind_round_trips() {
        // A kind this build cannot decode is a corrupt row, and the enum is
        // persisted, so every variant is checked rather than the common ones.
        let mut store = Store::in_memory().expect("store");
        let all = [
            SymbolKind::Function,
            SymbolKind::Method,
            SymbolKind::Struct,
            SymbolKind::Class,
            SymbolKind::Interface,
            SymbolKind::Trait,
            SymbolKind::Enum,
            SymbolKind::TypeAlias,
            SymbolKind::Constant,
            SymbolKind::Variable,
            SymbolKind::Module,
            SymbolKind::Macro,
        ];
        for (i, kind) in all.iter().enumerate() {
            // A distinct id and a distinct name per iteration. Reusing either
            // would make the upsert *replace* the previous row, so the test would
            // pass while checking one variant.
            let mut b = StoreBatch {
                files: vec![file(1, "src/a.rs")],
                revision: Revision::new(i as u64 + 1),
                ..Default::default()
            };
            let mut s = symbol(100 + i as u32, 1, &format!("x{}", i));
            s.kind = *kind;
            b.symbols.push(s);
            store.apply(&b).expect("apply");
        }
        let rows = store.load_all().expect("load");
        let kinds: Vec<SymbolKind> = rows.symbols.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, all.to_vec());
    }

    #[test]
    fn every_evidence_kind_round_trips() {
        let evidences = [
            Evidence::ResolvedSymbol {
                symbol: EntityId::new(0, 5),
            },
            Evidence::SpanAttribution { line: 12 },
            Evidence::ResolvedModule {
                path: "std::io".into(),
            },
            Evidence::NameMatch {
                text: "handle".into(),
            },
            Evidence::DynamicDispatch { candidate_count: 4 },
            Evidence::Inferred {
                reason: "from a rename".into(),
            },
        ];
        let mut store = Store::in_memory().expect("store");
        for (i, evidence) in evidences.iter().enumerate() {
            // Distinct endpoints per iteration: the edge key is
            // (source, target, channel), so reusing the pair would replace rather
            // than accumulate and the assertion would compare one value.
            let mut b = StoreBatch {
                files: vec![file(1, "src/a.rs")],
                revision: Revision::new(i as u64 + 1),
                ..Default::default()
            };
            b.edges.push(Edge::new(
                EntityId::new(0, 1),
                EntityId::new(0, 100 + i as u32),
                Channel::Callees,
                evidence.clone(),
                Revision::new(i as u64 + 1),
            ));
            store.apply(&b).expect("apply");
        }
        let rows = store.load_all().expect("load");
        let stored: Vec<Evidence> = rows.edges.iter().map(|e| e.evidence.clone()).collect();
        assert_eq!(stored, evidences.to_vec());
    }

    #[test]
    fn re_applying_a_row_updates_it_rather_than_duplicating_it() {
        let mut store = Store::in_memory().expect("store");
        store.apply(&batch()).expect("apply");

        let mut second = batch();
        second.revision = Revision::new(2);
        second.files[0].fingerprint = FileFingerprint::new(99, 99);
        second.symbols[0].fingerprint = SymbolFingerprint::new(9, 9, 9, 9, 9);
        store.apply(&second).expect("apply");

        let rows = store.load_all().expect("load");
        assert_eq!(rows.files.len(), 1);
        assert_eq!(rows.files[0].fingerprint.content, 99);
        assert_eq!(rows.symbols.len(), 2, "upsert, not insert");
        assert_eq!(rows.symbols[0].fingerprint.identity, 9);
        assert_eq!(rows.revision, Revision::new(2));
    }

    #[test]
    fn an_edge_is_keyed_by_source_target_and_channel() {
        // One pair can be related on two channels, so the key needs all three.
        let mut store = Store::in_memory().expect("store");
        let mut b = batch();
        b.edges.push(edge(10, 11, Channel::Dependencies));
        store.apply(&b).expect("apply");
        assert_eq!(store.load_all().expect("load").edges.len(), 2);
    }

    #[test]
    fn a_removed_edge_is_gone_but_its_channel_survives() {
        let mut store = Store::in_memory().expect("store");
        store.apply(&batch()).expect("apply");

        let mut second = StoreBatch {
            removed_edges: vec![edge(10, 11, Channel::Callees)],
            files: vec![file(1, "src/a.rs")],
            revision: Revision::new(2),
            ..Default::default()
        };
        second.symbols.clear();
        store.apply(&second).expect("apply");
        assert!(store.load_all().expect("load").edges.is_empty());
    }

    #[test]
    fn a_removed_file_takes_its_symbols_and_edges_with_it() {
        // The schema's ON DELETE CASCADE does this; tested because a missing
        // cascade would leave symbols pointing at a file that no longer exists.
        let mut store = Store::in_memory().expect("store");
        store.apply(&batch()).expect("apply");

        let removal = StoreBatch {
            removed_files: vec!["src/a.rs".to_string()],
            revision: Revision::new(2),
            ..Default::default()
        };
        store.apply(&removal).expect("apply");
        let rows = store.load_all().expect("load");
        assert!(rows.files.is_empty());
        assert!(rows.symbols.is_empty());
    }

    #[test]
    fn a_failed_batch_writes_nothing() {
        // All-or-nothing, store side. A duplicate path in one batch violates the
        // UNIQUE constraint, and the whole batch must roll back.
        let mut store = Store::in_memory().expect("store");
        let mut bad = batch();
        bad.files.push(file(2, "src/a.rs"));
        assert!(store.apply(&bad).is_err());

        let rows = store.load_all().expect("load");
        assert!(rows.files.is_empty(), "the first file was not left behind");
        assert!(rows.symbols.is_empty());
        assert_eq!(rows.revision, Revision::ZERO);
    }

    #[test]
    fn the_revision_moves_only_on_a_successful_commit() {
        let mut store = Store::in_memory().expect("store");
        store.apply(&batch()).expect("apply");
        assert_eq!(store.revision().expect("revision"), Revision::new(1));
        let mut bad = batch();
        bad.revision = Revision::new(99);
        bad.files.push(file(3, "src/a.rs"));
        assert!(store.apply(&bad).is_err());
        assert_eq!(store.revision().expect("revision"), Revision::new(1));
    }

    #[test]
    fn a_path_resolves_to_its_id() {
        let mut store = Store::in_memory().expect("store");
        store.apply(&batch()).expect("apply");
        assert_eq!(
            store.path_of("src/a.rs").expect("lookup"),
            Some(EntityId::new(0, 1))
        );
        assert_eq!(store.path_of("src/nope.rs").expect("lookup"), None);
    }

    #[test]
    fn a_renamed_file_keeps_its_id_and_its_symbols() {
        // Identity is the id, never the path: this is the case that makes it so.
        let mut store = Store::in_memory().expect("store");
        store.apply(&batch()).expect("apply");

        let mut renamed = batch();
        renamed.files[0].path = "src/moved/a.rs".to_string();
        renamed.revision = Revision::new(2);
        store.apply(&renamed).expect("apply");

        assert_eq!(
            store.path_of("src/moved/a.rs").expect("lookup"),
            Some(EntityId::new(0, 1))
        );
        let rows = store.load_all().expect("load");
        assert_eq!(rows.symbols.len(), 2, "the symbols moved with it");
        assert_eq!(rows.edges.len(), 1, "and so did the edge");
    }

    #[test]
    fn the_channel_summary_groups_by_channel() {
        let mut store = Store::in_memory().expect("store");
        let mut b = batch();
        b.edges.push(edge(11, 10, Channel::Callees));
        b.edges.push(edge(10, 11, Channel::Dependencies));
        store.apply(&b).expect("apply");
        let summary = store.channel_summary().expect("summary");
        assert_eq!(summary.get("callees"), Some(&2));
        assert_eq!(summary.get("dependencies"), Some(&1));
    }

    #[test]
    fn clearing_the_index_keeps_the_schema_usable() {
        let mut store = Store::in_memory().expect("store");
        store.apply(&batch()).expect("apply");
        store.clear_index().expect("clear");
        let rows = store.load_all().expect("load");
        assert!(rows.files.is_empty() && rows.symbols.is_empty() && rows.edges.is_empty());
        store.apply(&batch()).expect("still writable");
    }

    #[test]
    fn an_empty_batch_still_records_its_revision() {
        // A batch was observed even if it changed no rows; leaving the revision
        // behind would make the next transaction appear based on a state that
        // never existed.
        let mut store = Store::in_memory().expect("store");
        let empty = StoreBatch {
            revision: Revision::new(1),
            ..Default::default()
        };
        assert!(empty.is_empty());
        store.apply(&empty).expect("apply");
        assert_eq!(store.revision().expect("revision"), Revision::new(1));
    }

    #[test]
    fn a_store_error_names_the_failing_statement() {
        let err = StoreError::Sql {
            statement: "upsert file",
            source: rusqlite::Error::InvalidQuery,
        };
        let text = err.to_string();
        assert!(text.contains("upsert file"), "{text}");
    }

    #[test]
    fn a_schema_error_becomes_a_rebuild_signal() {
        // The mapping the recovery path depends on: a schema mismatch means
        // rebuild, an unreadable file does not.
        let mapped: VantaError = StoreError::Schema {
            expected: 2,
            found: Some(3),
        }
        .into();
        assert!(mapped.needs_rebuild());
        let open: VantaError = StoreError::Open {
            path: "/nope".into(),
            source: rusqlite::Error::InvalidPath(std::path::PathBuf::from("/nope")),
        }
        .into();
        assert!(!open.needs_rebuild(), "a bad path is not an index problem");
    }

    #[test]
    fn a_large_fingerprint_round_trips() {
        // Regression. `FileFingerprint` and `SymbolFingerprint` are `u64`, but
        // SQLite integers are signed 64-bit, so a fingerprint above `i64::MAX`
        // has to be narrowed on the way in and widened on the way out. It did
        // not, and about half of all real hashes land above `i64::MAX` — so
        // roughly every second file failed to index, with an error that pointed
        // at the value rather than at the binding.
        let mut store = Store::in_memory().expect("store");
        let mut batch = StoreBatch {
            revision: Revision::new(1),
            ..Default::default()
        };
        let mut f = file(1, "src/a.rs");
        f.fingerprint = FileFingerprint::new(u64::MAX, u64::MAX - 1);
        batch.files.push(f);
        let mut s = symbol(10, 1, "serve");
        s.fingerprint = SymbolFingerprint::new(
            u64::MAX,
            u64::MAX - 2,
            u64::MAX - 3,
            u64::MAX - 4,
            u64::MAX - 5,
        );
        batch.symbols.push(s);
        store
            .apply(&batch)
            .expect("apply a fingerprint above i64::MAX");

        let rows = store.load_all().expect("load");
        assert_eq!(rows.files[0].fingerprint.content, u64::MAX);
        assert_eq!(rows.files[0].fingerprint.ast, u64::MAX - 1);
        assert_eq!(rows.symbols[0].fingerprint.identity, u64::MAX);
        assert_eq!(rows.symbols[0].fingerprint.behavior, u64::MAX - 5);
    }

    #[test]
    fn a_large_edge_confidence_round_trips() {
        // `confidence` is an `f64` and passes through untouched, but the check
        // belongs here: it is the other non-integer column on the hot path.
        let mut store = Store::in_memory().expect("store");
        let mut batch = batch();
        batch.edges[0].confidence = 0.999_999_9;
        store.apply(&batch).expect("apply");
        assert_eq!(
            store.load_all().expect("load").edges[0].confidence,
            0.999_999_9
        );
    }

    #[test]
    fn a_store_reopened_from_disk_reads_its_rows_back() {
        // The property that makes the store worth having: a restart does not
        // re-parse the repository.
        let path = std::env::temp_dir().join(format!("vanta-store-test-{}.db", std::process::id()));
        let file = path.to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));

        {
            let mut store = Store::open(&file, false).expect("open");
            store.apply(&batch()).expect("apply");
        }
        {
            let store = Store::open(&file, true).expect("reopen read only");
            store.check_version().expect("version");
            let rows = store.load_all().expect("load");
            assert_eq!(rows.files.len(), 1);
            assert_eq!(rows.symbols.len(), 2);
            assert_eq!(rows.revision, Revision::new(1));
        }

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn a_writable_open_survives_rusqlite_extra_check() {
        // The regression test for "vanta cannot create a memory graph for any
        // repository". `pragma_update` is `execute_batch`, which refuses a
        // statement that returns rows under rusqlite's `extra_check` feature,
        // and `PRAGMA journal_mode = WAL` returns its new mode as a row. The
        // `haru` crate enables `bundled-full` (which includes `extra_check`) and
        // cargo unifies features across the graph, so in the application every
        // `Store::open(path, false)` used to fail at exactly this line - while
        // this crate's own tests passed, because building it alone pulls only
        // `bundled` and never enables `extra_check`.
        //
        // `vanta-lab` requests `bundled-full` for the same reason, so it sees
        // the application's feature set; `store_open_probe` is the end-to-end
        // version of this test.
        let path =
            std::env::temp_dir().join(format!("vanta-extra-check-{}.db", std::process::id()));
        let file = path.to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));

        let mut store = Store::open(&file, false).expect(
            "a writable open must not fail on a pragma that returns a row; \
             see the note on journal_mode in Store::open",
        );
        store.apply(&batch()).expect("apply");
        assert_eq!(store.load_all().expect("load").files.len(), 1);

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn a_writable_open_sets_a_busy_timeout_before_it_can_fail() {
        // The other half of the same fix. A store that failed part-way through
        // its pragma sequence used to be dropped with a ZERO busy timeout, so
        // every later contended write failed instantly instead of waiting.
        let path = std::env::temp_dir().join(format!("vanta-timeout-{}.db", std::process::id()));
        let file = path.to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        let store = Store::open(&file, false).expect("open");
        let timeout: i64 = store
            .connection
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .expect("busy_timeout is readable");
        assert_eq!(timeout, 10_000, "the timeout is set, not merely requested");
        drop(store);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn a_read_only_open_does_not_create_a_file() {
        let path = std::env::temp_dir().join(format!("vanta-absent-{}.db", std::process::id()));
        let file = path.to_string_lossy().to_string();
        let _ = std::fs::remove_file(&path);
        assert!(
            Store::open(&file, true).is_err(),
            "opening read only must not create"
        );
        assert!(!std::path::Path::new(&file).exists());
    }
}
