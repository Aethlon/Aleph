//! Load, concurrency and restart tests for the memory stores.
//!
//! These run against a real file-backed SQLite database (a temp directory per
//! test, WAL + busy_timeout exactly like the app's connection init) with a
//! realistic corpus, because the failure modes they guard against -
//! full-table decrypts, missing indexes, connection starvation, lost writes -
//! only show up with more than a handful of rows.
//!
//! The latency assertions are deliberately generous (an order of magnitude
//! above what the machine measures) so they catch a complexity regression -
//! an O(n) decrypt of the whole store - without failing on a slow CI box.
//! The measured numbers are printed with `cargo test -- --nocapture`.

use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// L2 records in the corpus.
const ARK_CORPUS: usize = 6_000;
/// KV facts in the corpus.
const KV_CORPUS: usize = 2_000;
/// Code-aware memories in the corpus (the Vanta store, read through L3).
const VANTA_CORPUS: usize = 1_000;
/// A project root used inside the temp directory.
const PROJECT: &str = "C:/haru-load/project";

/// A temp directory holding one SQLite database. Cleaned up on drop.
struct TempDb {
    dir: PathBuf,
}

impl TempDb {
    fn new(tag: &str) -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir = std::env::temp_dir().join(format!(
            "haru-memory-load-{tag}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self { dir }
    }

    fn path(&self) -> PathBuf {
        self.dir.join("haru.db")
    }

    /// Open a connection with the app's production pragmas and schema.
    fn conn(&self) -> Connection {
        open(&self.path())
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn open(path: &Path) -> Connection {
    let conn = Connection::open(path).expect("open db");
    conn.query_row("PRAGMA busy_timeout = 10000", [], |row| {
        row.get::<_, i64>(0)
    })
    .expect("busy timeout");
    conn.query_row("PRAGMA journal_mode = WAL", [], |row| {
        row.get::<_, String>(0)
    })
    .expect("wal");
    conn.pragma_update(None, "synchronous", "NORMAL")
        .expect("synchronous");
    crate::db::schema::initialize_all_tables(&conn).expect("schema");
    crate::memory::layers::ensure_memory_layer_tables(&conn).expect("memory schema");
    conn
}

fn seed_ark(conn: &Connection, count: usize, project_root: &str) {
    let project = crate::db::hash_path(project_root);
    let tx = conn.unchecked_transaction().expect("tx");
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO ark_memory_records
                    (id, content_hash, kind, scope, scope_id, project_id, project_root, text,
                     source, source_ref, session_id, tool_call_id, confidence, status,
                     valid_from_ms, valid_until_ms, supersedes, corroboration, created_ms,
                     updated_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'agent', NULL, NULL, NULL, ?9,
                         'active', ?10, NULL, NULL, 1, ?10, ?10)",
            )
            .expect("prepare ark seed");
        for i in 0..count {
            let scope = match i % 10 {
                0..=6 => "repo",
                7..=8 => "user",
                _ => "workspace",
            };
            let project_scoped = scope != "user";
            // Every 40th record is a large note, so the corpus also exercises
            // decrypting big blobs.
            let text = if i % 40 == 0 {
                format!("large note {i}: {}", "lorem ipsum dolor ".repeat(200))
            } else {
                format!(
                    "fact {i}: the parser handles chunk {i} in module {} and session {}",
                    i % 97,
                    i % 13
                )
            };
            stmt.execute(params![
                format!("am_{i:032x}"),
                format!("{i:064x}"),
                if i % 7 == 0 { "lesson" } else { "fact" },
                scope,
                if project_scoped { project_root } else { "user" },
                if project_scoped {
                    project.clone()
                } else {
                    String::new()
                },
                if project_scoped { project_root } else { "" },
                crate::db::encrypt_content(&text),
                0.5 + (i % 5) as f64 / 10.0,
                i as i64,
            ])
            .expect("insert ark seed");
        }
    }
    tx.commit().expect("commit ark seed");
}

fn seed_kv(conn: &Connection, count: usize) {
    let tx = conn.unchecked_transaction().expect("tx");
    for i in 0..count {
        let key = if i % 50 == 0 {
            format!("preference:user:user:style")
        } else {
            format!("topic_{i}")
        };
        let value = if i % 25 == 0 {
            format!("large knowledge note {i}: {}", "detail ".repeat(400))
        } else {
            format!(
                "knowledge {i} about module {} and deploy target {i}",
                i % 31
            )
        };
        crate::memory::knowledge::upsert_fact(
            &tx,
            &key,
            &value,
            0.5 + (i % 5) as f64 / 10.0,
            Some("agent"),
            None,
            i as i64,
        )
        .expect("seed kv");
    }
    tx.commit().expect("commit kv seed");
}

fn seed_vanta(conn: &Connection, count: usize, project_root: &str) {
    for i in 0..count {
        crate::vanta::memory::remember(
            conn,
            crate::vanta::memory::NewMemory {
                text: format!(
                    "vanta fact {i}: the queue drains batch {i} in worker {}",
                    i % 17
                ),
                kind: if i % 5 == 0 { "lesson" } else { "fact" }.to_string(),
                scope: "repo".to_string(),
                source: "agent".to_string(),
                source_ref: Some(format!("src/module_{}.rs", i % 41)),
                confidence: 0.9,
                links: Vec::new(),
            },
            project_root,
            1,
        )
        .expect("seed vanta");
    }
}

fn median(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    samples[samples.len() / 2]
}

fn max(samples: &[Duration]) -> Duration {
    samples.iter().copied().max().unwrap_or_default()
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

/// One seeded database shared by the read-latency test.
fn seeded_db(tag: &str) -> (TempDb, Connection) {
    let db = TempDb::new(tag);
    let conn = db.conn();
    seed_ark(&conn, ARK_CORPUS, PROJECT);
    seed_kv(&conn, KV_CORPUS);
    seed_vanta(&conn, VANTA_CORPUS, PROJECT);
    (db, conn)
}

#[test]
fn recall_latency_stays_sane_on_a_realistic_corpus() {
    let (_db, conn) = seeded_db("latency");

    // ── ARK L2 search (bounded scan + index on the ordering column) ──────
    let filter = crate::memory::layers::RecallFilter::default();
    let mut l2_samples = Vec::new();
    let mut l2_hits = 0usize;
    for i in 0..15 {
        let query = format!("parser chunk {} module", i * 7);
        let started = Instant::now();
        let hits = crate::memory::layers::l2_search(&conn, &query, PROJECT, &filter, 8)
            .expect("l2 search");
        l2_samples.push(started.elapsed());
        l2_hits += hits.len();
        assert!(
            hits.len() <= 8,
            "a recall result set is bounded by its limit"
        );
    }
    // ── Knowledge search over the KV store ──────────────────────────────
    let mut knowledge_samples = Vec::new();
    for i in 0..15 {
        let query = format!("module {} deploy", i * 3);
        let started = Instant::now();
        let hits =
            crate::memory::knowledge::search_by_query(&conn, &query, 10).expect("knowledge search");
        knowledge_samples.push(started.elapsed());
        assert!(hits.len() <= 10);
    }
    // ── Raw KV scan path (pilot_memory) ──────────────────────────────────
    let mut kv_samples = Vec::new();
    for i in 0..10 {
        let query = format!("deploy target {}", i * 5);
        let started = Instant::now();
        let hits = crate::db::chat::search_memory_in(&conn, &query, 10).expect("kv search");
        kv_samples.push(started.elapsed());
        assert!(hits.len() <= 10, "the KV search is bounded too");
    }
    // ── Code-aware store (Vanta) recall, read through L3 ────────────────
    let mut vanta_samples = Vec::new();
    for i in 0..5 {
        let query = format!("queue batch {} worker", i * 9);
        let started = Instant::now();
        let hits =
            crate::memory::layers::l3_recall(&conn, PROJECT, &query, 8, 1).expect("vanta recall");
        vanta_samples.push(started.elapsed());
        assert!(hits.len() <= 8);
    }

    let l2_max = max(&l2_samples);
    let l2_median = median(l2_samples);
    let knowledge_median = median(knowledge_samples.clone());
    let kv_median = median(kv_samples.clone());
    let vanta_median = median(vanta_samples.clone());
    let vanta_max = max(&vanta_samples);

    println!(
        "load: ark={} kv={} vanta={} rows | L2 median {:.1}ms max {:.1}ms ({} hits) | \
         knowledge median {:.1}ms | pilot_memory median {:.1}ms | vanta median {:.1}ms max {:.1}ms",
        ARK_CORPUS,
        KV_CORPUS,
        VANTA_CORPUS,
        ms(l2_median),
        ms(l2_max),
        l2_hits,
        ms(knowledge_median),
        ms(kv_median),
        ms(vanta_median),
        ms(vanta_max),
    );

    // Generous ceilings: a full-table decrypt of this corpus is far slower
    // than any of these, so a regression that removes the bound fails here.
    assert!(
        l2_median < Duration::from_millis(250),
        "L2 recall median {:.1}ms",
        ms(l2_median)
    );
    assert!(
        l2_max < Duration::from_secs(2),
        "L2 recall max {:.1}ms",
        ms(l2_max)
    );
    assert!(
        knowledge_median < Duration::from_millis(500),
        "knowledge search median {:.1}ms",
        ms(knowledge_median)
    );
    assert!(
        kv_median < Duration::from_millis(500),
        "pilot_memory search median {:.1}ms",
        ms(kv_median)
    );
    assert!(
        vanta_median < Duration::from_secs(2),
        "vanta recall median {:.1}ms",
        ms(vanta_median)
    );
    assert!(
        vanta_max < Duration::from_secs(5),
        "vanta recall max {:.1}ms",
        ms(vanta_max)
    );

    // Close the connection before the temp directory guard runs: on Windows an
    // open database handle blocks removal.
    drop(conn);
}

#[test]
fn working_memory_stays_bounded_under_a_flood() {
    let mut working = crate::memory::layers::WorkingMemory::new(16, 2_000);
    for i in 0..2_000 {
        working.push(crate::memory::layers::MemoryRecord {
            id: format!("wm_{i}"),
            content_hash: format!("{i:064x}"),
            kind: "fact".to_string(),
            scope: crate::memory::layers::MemoryScope::Repo,
            scope_id: PROJECT.to_string(),
            project_id: String::new(),
            text: format!("working set entry {i} {}", "word ".repeat(20)),
            provenance: crate::memory::layers::Provenance {
                source: "agent".to_string(),
                source_ref: None,
                project_root: Some(PROJECT.to_string()),
                session_id: None,
                tool_call_id: None,
            },
            validity: crate::memory::layers::Validity {
                status: crate::memory::layers::MemoryStatus::Active,
                valid_from_ms: 0,
                valid_until_ms: None,
            },
            confidence: 1.0,
            supersedes: None,
            corroboration: 1,
            created_ms: i as i64,
            updated_ms: i as i64,
            layer: crate::memory::layers::MemoryLayer::Working,
            score: 0.0,
        });
    }
    assert!(working.len() <= 16, "L1 is bounded by entries");
    assert!(working.tokens() <= 2_000, "L1 is bounded by tokens");
}

#[test]
fn concurrent_reads_and_writes_finish_without_a_deadlock() {
    let db = TempDb::new("concurrent");
    {
        let conn = db.conn();
        seed_ark(&conn, 500, PROJECT);
        seed_kv(&conn, 200);
    }

    let (tx, rx) = mpsc::channel::<&'static str>();
    let mut handles = Vec::new();
    for thread in 0..4 {
        let path = db.path();
        let done = tx.clone();
        handles.push(std::thread::spawn(move || {
            let conn = open(&path);
            for i in 0..40 {
                if thread % 2 == 0 {
                    // Reader: bounded recall.
                    let _ = crate::memory::layers::l2_search(
                        &conn,
                        &format!("parser chunk {}", i),
                        PROJECT,
                        &crate::memory::layers::RecallFilter::default(),
                        5,
                    )
                    .expect("reader");
                    let _ = crate::db::chat::search_memory_in(&conn, &format!("deploy {}", i), 5)
                        .expect("kv reader");
                } else {
                    // Writer: both stores.
                    crate::memory::layers::l2_remember(
                        &conn,
                        &crate::memory::layers::RememberInput::new(
                            "fact",
                            format!("concurrent writer {thread} item {i}"),
                        ),
                        PROJECT,
                        i as i64,
                    )
                    .expect("writer");
                    crate::db::chat::save_memory_item_in(
                        &conn,
                        PROJECT,
                        &format!("concurrent_{thread}_{i}"),
                        &format!("value {thread} {i}"),
                    )
                    .expect("kv writer");
                }
            }
            done.send("done").expect("send");
        }));
    }
    drop(tx);

    // A deadlock would leave a thread blocked on a lock; the watchdog fails
    // the test instead of hanging the suite.
    for _ in 0..handles.len() {
        rx.recv_timeout(Duration::from_secs(60))
            .expect("a reader/writer thread deadlocked");
    }
    for handle in handles {
        handle.join().expect("thread panicked");
    }
}

#[test]
fn the_store_recovers_after_a_restart() {
    let db = TempDb::new("restart");
    let expected_pref_key = {
        let conn = db.conn();
        seed_ark(&conn, 300, PROJECT);
        seed_kv(&conn, 100);
        let pref = crate::memory::preferences::upsert(
            &conn,
            crate::memory::preferences::PreferenceInput::new(
                crate::memory::preferences::PreferenceKind::Font,
                "Inter",
            )
            .source("user"),
            PROJECT,
            1_000,
        )
        .expect("preference");
        pref.key()
        // connection dropped here
    };

    let conn = db.conn();
    let ark: i64 = conn
        .query_row("SELECT COUNT(*) FROM ark_memory_records", [], |row| {
            row.get(0)
        })
        .expect("count ark");
    assert_eq!(ark, 300, "L2 rows survive a reopen");
    let kv: i64 = conn
        .query_row("SELECT COUNT(*) FROM knowledge_facts", [], |row| row.get(0))
        .expect("count kv");
    // 100 seeded iterations collapse to 99 distinct keys (i = 0 and 50 share
    // one preference-style key), plus the font preference.
    assert_eq!(kv, 100, "KV rows survive a reopen");
    let prefs = crate::memory::preferences::list(
        &conn,
        &crate::memory::preferences::PreferenceFilter::default(),
    )
    .expect("list preferences");
    // The seeded KV corpus also contains one preference-shaped row (style),
    // which the typed view deliberately surfaces; the font record is the one
    // written through `upsert`.
    let font = prefs
        .iter()
        .find(|p| p.kind == crate::memory::preferences::PreferenceKind::Font)
        .expect("font preference survives the reopen");
    assert_eq!(font.key(), expected_pref_key);
    assert_eq!(font.value, "Inter");

    // And the store is still queryable (no lock left behind by the restart).
    let hits = crate::memory::layers::l2_search(
        &conn,
        "parser chunk 5",
        PROJECT,
        &crate::memory::layers::RecallFilter::default(),
        5,
    )
    .expect("search after restart");
    assert!(!hits.is_empty());
}
