//! Single-writer serialisation for the index database.
//!
//! SQLite supports many concurrent readers but exactly **one** write
//! transaction per database file. The indexer legitimately has several writers
//! at once: up to `PARSE_WORKERS` parse threads, the scan thread's tail work,
//! and watcher-triggered deletes / graph refreshes.
//!
//! Every one of those used to open a `BEGIN DEFERRED` transaction and *read*
//! from it before writing. SQLite cannot resolve that by waiting: once a
//! transaction holds a read snapshot and another connection has committed
//! since, the upgrade to writer returns `SQLITE_BUSY_SNAPSHOT` **immediately**
//! and the busy handler is never invoked. So `PRAGMA busy_timeout` — which is
//! set for every connection in `crate::db` — is inert for precisely the case
//! it appears to cover, and each attempt fails instantly with
//! "database is locked". That is the 1.1 MB warning flood from production.
//!
//! Two mechanisms fix it:
//!   1. [`begin_immediate`] opens `BEGIN IMMEDIATE`, taking the write lock
//!      before any read snapshot exists. Losers then block in the busy handler
//!      and proceed, instead of failing.
//!   2. An in-process gate keyed by database file stops the indexer's own
//!      writers from queueing on SQLite at all, which also bounds how long
//!      contention from other subsystems' connections can delay us.
//!
//! The key comes from [`Connection::path`], so no caller threads a key through;
//! any `&Connection` aimed at the index DB is covered automatically.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use rusqlite::{Connection, Transaction, TransactionBehavior};

static WRITE_GATES: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();

/// The in-process write gate for one database file. `parking_lot` mutexes do
/// not poison, so a panic inside a transaction cannot wedge the gate - the
/// `Transaction` drop rolls back and the guard releases.
fn gate_for(key: &str) -> Arc<Mutex<()>> {
    let gates = WRITE_GATES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = gates.lock();
    guard
        .entry(key.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// Normalised gate key for a connection's database file. In-memory and
/// unknown files report `Some("")`, which puts them all on one gate - that is
/// conservative and only affects tests.
fn gate_key(conn: &Connection) -> String {
    conn.path().unwrap_or("").to_string()
}

/// Open a write transaction that takes SQLite's write lock up front.
///
/// Prefer [`with_write_txn`]; this exists for the rare caller that must own
/// the transaction itself.
pub fn begin_immediate(conn: &Connection) -> Result<Transaction<'_>, String> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
        .map_err(|e| format!("BEGIN IMMEDIATE failed: {}", e))
}

/// Run `body` inside a write transaction that is the only in-process writer
/// against this connection's database file for the duration.
///
/// A `body` error is returned to the caller and the transaction rolls back; a
/// successful body is committed. Either way the in-process gate is released.
pub fn with_write_txn<T>(
    conn: &Connection,
    body: impl FnOnce(&Transaction) -> Result<T, String>,
) -> Result<T, String> {
    let gate = gate_for(&gate_key(conn));
    let _gate_guard = gate.lock();

    let txn = begin_immediate(conn)?;
    let value = body(&txn)?;
    txn.commit().map_err(|e| format!("COMMIT failed: {}", e))?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn open_temp(label: &str) -> Connection {
        let path = std::env::temp_dir().join(format!(
            "haru_write_txn_{}_{}.db",
            label,
            std::process::id()
        ));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{}", path.display(), suffix));
        }
        open_conn(&path)
    }

    fn open_pair(label: &str) -> (Connection, Connection) {
        let path = std::env::temp_dir().join(format!(
            "haru_write_txn_{}_{}.db",
            label,
            std::process::id()
        ));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{}", path.display(), suffix));
        }
        (open_conn(&path), open_conn(&path))
    }

    fn open_conn(path: &std::path::Path) -> Connection {
        let conn = Connection::open(path).expect("open temp db");
        // Same pragmas `crate::db::init_conn` applies to every index
        // connection; the regression below depends on busy_timeout being set.
        conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))
            .expect("wal");
        conn.query_row("PRAGMA busy_timeout = 5000", [], |r| r.get::<_, i64>(0))
            .expect("busy timeout");
        crate::db::schema::initialize_all_tables(&conn).expect("init schema");
        conn
    }

    /// Regression guard for the production flood: a DEFERRED transaction that
    /// reads before writing fails with "database is locked" *while another
    /// connection still holds the write lock* — proof that no waiting (and so
    /// no busy_timeout) was involved.
    #[test]
    fn deferred_read_then_write_fails_without_waiting() {
        let (holder, other) = open_pair("deferred");

        let (locked_tx, locked_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();

        std::thread::spawn(move || {
            let txn = holder.unchecked_transaction().expect("deferred begin");
            // Snapshot first, exactly like `db::get_file_by_path` inside the
            // parse worker's transaction.
            txn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get::<_, i64>(0))
                .expect("holder snapshot");
            txn.execute(
                "INSERT INTO files (path, size, modified, language) VALUES ('holder', 1, 1, 'ts')",
                [],
            )
            .expect("holder write");
            locked_tx.send(()).expect("signal lock held");
            // Stay in the transaction so the other side cannot succeed by
            // waiting - it can only fail.
            let _ = done_rx.recv_timeout(Duration::from_secs(10));
            let _ = txn.commit();
        });

        locked_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("lock taken");

        let txn = other.unchecked_transaction().expect("deferred begin");
        txn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get::<_, i64>(0))
            .expect("snapshot");
        let err = txn
            .execute(
                "INSERT INTO files (path, size, modified, language) VALUES ('loser', 1, 1, 'ts')",
                [],
            )
            .expect_err("deferred read-then-write must fail while the writer is live");
        let message = err.to_string();
        let _ = txn.rollback();

        assert!(
            message.contains("locked") || message.contains("busy"),
            "expected a lock/busy error, got: {}",
            message
        );
        done_tx.send(()).expect("release holder");
    }

    /// The fix: with `BEGIN IMMEDIATE` the same workload *waits* for the other
    /// writer and then succeeds. No configuration change, no retry loop.
    #[test]
    fn immediate_write_waits_for_the_other_writer_and_succeeds() {
        let (holder, other) = open_pair("immediate");

        let (locked_tx, locked_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let txn = holder.unchecked_transaction().expect("holder begin");
            txn.execute(
                "INSERT INTO files (path, size, modified, language) VALUES ('holder', 1, 1, 'ts')",
                [],
            )
            .expect("holder write");
            locked_tx.send(()).expect("signal lock held");
            std::thread::sleep(Duration::from_millis(150));
            let _ = txn.commit();
        });

        locked_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("lock taken");

        let started = std::time::Instant::now();
        with_write_txn(&other, |txn| {
            txn.execute(
                "INSERT INTO files (path, size, modified, language) VALUES ('loser', 1, 1, 'ts')",
                [],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .expect("immediate write must wait, then succeed");
        assert!(
            started.elapsed() >= Duration::from_millis(50),
            "expected the writer to block until the holder committed, waited only {:?}",
            started.elapsed()
        );

        let count: i64 = other
            .query_row("SELECT COUNT(*) FROM files WHERE path = 'loser'", [], |r| {
                r.get(0)
            })
            .expect("count");
        assert_eq!(count, 1, "the waited-on write must be durable");
    }

    /// The concurrency contract the indexer depends on: several threads
    /// writing the same index concurrently all succeed, and a rolled-back body
    /// leaves nothing behind.
    #[test]
    fn concurrent_writers_all_succeed_and_failures_roll_back() {
        let primary = open_temp("concurrent");
        let db_path = primary.path().expect("path").to_string();
        drop(primary);

        const THREADS: usize = 4;
        const PER_THREAD: usize = 25;

        let mut handles = Vec::new();
        for t in 0..THREADS {
            let db_path = db_path.clone();
            handles.push(std::thread::spawn(move || {
                let conn = Connection::open(&db_path).expect("open");
                conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get::<_, String>(0))
                    .expect("wal");
                conn.query_row("PRAGMA busy_timeout = 5000", [], |r| r.get::<_, i64>(0))
                    .expect("busy timeout");
                crate::db::schema::initialize_all_tables(&conn).expect("init schema");
                for i in 0..PER_THREAD {
                    let path = format!("t{}-{}", t, i);
                    with_write_txn(&conn, |txn| {
                        // Read-then-write inside the transaction: the exact
                        // shape that used to fail.
                        txn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get::<_, i64>(0))
                            .map_err(|e| e.to_string())?;
                        txn.execute(
                            "INSERT INTO files (path, size, modified, language) VALUES (?1, 1, 1, 'ts')",
                            [&path],
                        )
                        .map_err(|e| e.to_string())?;
                        Ok(())
                    })
                    .unwrap_or_else(|e| panic!("thread {} file {} must not fail: {}", t, i, e));
                }
                conn
            }));
        }
        let conns: Vec<Connection> = handles
            .into_iter()
            .map(|h| h.join().expect("join"))
            .collect();

        let total: i64 = conns[0]
            .query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))
            .expect("count");
        assert_eq!(
            total,
            (THREADS * PER_THREAD) as i64,
            "every concurrent write must land exactly once"
        );

        // A body error must roll the transaction back and release the gate.
        let path = "rolled-back";
        let err: Result<(), String> = with_write_txn(&conns[0], |txn| {
            txn.execute(
                "INSERT INTO files (path, size, modified, language) VALUES (?1, 1, 1, 'ts')",
                [path],
            )
            .map_err(|e| e.to_string())?;
            Err("nope".to_string())
        });
        assert_eq!(err.unwrap_err(), "nope");
        let leaked: i64 = conns[0]
            .query_row("SELECT COUNT(*) FROM files WHERE path = ?1", [path], |r| {
                r.get(0)
            })
            .expect("count");
        assert_eq!(leaked, 0, "a failed body must not commit");

        // The gate must not be wedged by the failure above.
        with_write_txn(&conns[0], |txn| {
            txn.execute(
                "INSERT INTO files (path, size, modified, language) VALUES ('after', 1, 1, 'ts')",
                [],
            )
            .map_err(|e| e.to_string())?;
            Ok(())
        })
        .expect("gate released after a failed body");
    }
}
