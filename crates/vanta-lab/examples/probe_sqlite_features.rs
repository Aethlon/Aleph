//! Probe: which rusqlite statements does `extra_check` actually reject?
//!
//! Two things this exists to settle, because both are easy to get wrong:
//!
//! 1. Is `extra_check` compiled in? `cfg!(feature = "extra_check")` printed from
//!    `vanta-lab` answers **false** and means nothing: the feature is requested
//!    by `haru`, and cargo unifies the *resolved feature set* without
//!    re-exporting the feature name to dependent crates' `cfg`. So this probes
//!    behaviour instead - `execute_batch("SELECT 1")` is the tell.
//! 2. Which statements does it reject? `pragma_update` is `execute_batch`, and
//!    `PRAGMA journal_mode = WAL` returns a row, which is why
//!    `Store::open` cannot use it.
//!
//! ```text
//! cargo run -p vanta-lab --example probe_sqlite_features
//! ```

fn main() {
    let dir = std::env::temp_dir().join(format!("vanta-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("probe.db");
    let path = path.to_string_lossy().to_string();

    let conn = rusqlite::Connection::open(&path).unwrap();

    let wal = conn.pragma_update(None, "journal_mode", "WAL");
    println!("pragma_update(journal_mode=WAL)      -> {wal:?}");

    let locking = conn.pragma_update(None, "locking_mode", "exclusive");
    println!("pragma_update(locking_mode=exclusive)-> {locking:?}");

    let sel = conn.execute_batch("SELECT 1");
    println!("execute_batch(\"SELECT 1\")             -> {sel:?}");

    let exec = conn.execute("SELECT 1", []);
    println!("execute(\"SELECT 1\")                  -> {:?}", exec.err());

    let tail = conn.execute_batch("CREATE TABLE a(x); CREATE TABLE a(x)");
    println!("execute_batch(two CREATEs)           -> {tail:?}");

    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    println!("actual journal_mode                  -> {mode}");

    let _ = std::fs::remove_dir_all(&dir);
}
