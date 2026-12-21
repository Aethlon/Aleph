use super::{store, EpisodeOutcome};
use crate::vanta::{
    commands, graph, impact,
    retrieval_feedback::{self as feedback, FeedbackTable, RetrievalSignal},
};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn key(scope: &str, path: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!("{scope}\0{}", path.replace('\\', "/")))
    )
}

fn safe(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 120
        && !path.starts_with('/')
        && path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-/".contains(&c))
        && path
            .split('/')
            .all(|s| !s.is_empty() && !s.starts_with('.'))
}

fn history(conn: &Connection, scope: &str, paths: &[String]) -> Result<FeedbackTable, String> {
    let mut table = FeedbackTable::new();
    let ids: std::collections::HashMap<_, _> = paths.iter().map(|p| (key(scope, p), p)).collect();
    let mut stmt = conn
        .prepare("SELECT payload FROM haru_evo_traces WHERE scope=? AND session=?")
        .map_err(|e| e.to_string())?;
    for episode in super::judged(conn, scope, None)?.into_iter().take(100) {
        if episode.outcome != EpisodeOutcome::VerifiedSuccess {
            continue;
        }
        let Ok(payload) = stmt.query_row(params![scope, episode.session_id], |r| {
            r.get::<_, String>(0)
        }) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&payload) else {
            continue;
        };
        if let Some(items) = value["paths"].as_object() {
            for (id, used) in items {
                if let Some(path) = ids.get(id) {
                    feedback::record(
                        &mut table,
                        path,
                        if used == true {
                            RetrievalSignal::Used
                        } else {
                            RetrievalSignal::Ignored
                        },
                    );
                }
            }
        }
    }
    Ok(table)
}

pub async fn hints(dir: &str, goal: &str) -> Vec<String> {
    if commands::cached_index_size(dir).is_none() {
        return vec![];
    }
    let dir = dir.to_owned();
    let goal: String = goal.chars().take(2048).collect();
    let task = tokio::task::spawn_blocking(move || {
        let svc = commands::service_for(&dir)?;
        let graph = graph::cached_snapshot(&*svc.try_lock()?)?;
        let seeds: Vec<_> = goal
            .split_whitespace()
            .filter(|s| s.contains('.') && safe(s))
            .take(4)
            .map(String::from)
            .collect();
        let mut report = impact::assess(Some(&graph), &seeds, &goal, &FeedbackTable::new(), 12);
        let paths: Vec<_> = report.ranked.iter().map(|r| r.path.clone()).collect();
        let conn = Connection::open_with_flags(
            super::configured_db_path(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .ok()?;
        let table = history(&conn, &store::normalize_scope(&dir), &paths).unwrap_or_default();
        feedback::reweight(&table, &mut report.ranked);
        let mut out = vec![];
        for path in report
            .tests
            .into_iter()
            .take(1)
            .chain(report.ranked.into_iter().map(|r| r.path))
        {
            if safe(&path)
                && !out.contains(&path)
                && std::path::Path::new(&dir).join(&path).is_file()
            {
                out.push(path);
                if out.len() == 4 {
                    break;
                }
            }
        }
        Some(out)
    });
    tokio::time::timeout(std::time::Duration::from_millis(40), task)
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
        .unwrap_or_default()
}

#[derive(Default)]
pub struct Trace {
    pub turns: Vec<Value>,
    pub paths: Vec<String>,
}

impl Trace {
    pub fn finish(&mut self, dir: &str, session: &str, changes: &[(String, String)]) {
        if self.turns.is_empty() {
            return;
        }
        let scope = store::normalize_scope(dir);
        let paths: serde_json::Map<_, _> = self
            .paths
            .iter()
            .map(|p| {
                let id = key(&scope, p);
                let used = changes.iter().any(|(file, _)| key(&scope, file) == id);
                (id, json!(used))
            })
            .collect();
        let payload = json!({"paths":paths,"turns":std::mem::take(&mut self.turns)}).to_string();
        let session = session.to_owned();
        tauri::async_runtime::spawn_blocking(move || {
            let result = super::open_connection().and_then(|conn| {
                save(&conn, &scope, &session, &payload).map_err(|e| e.to_string())
            });
            if let Err(error) = result {
                tracing::warn!(%error,"EVO trace unavailable");
            }
        });
    }
}

fn save(conn: &Connection, scope: &str, session: &str, payload: &str) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT OR IGNORE INTO haru_evo_traces(scope,session,payload) VALUES(?,?,?)",
        params![scope, session, payload],
    )?;
    tx.execute("DELETE FROM haru_evo_traces WHERE rowid IN (SELECT rowid FROM haru_evo_traces WHERE scope=? ORDER BY rowid DESC LIMIT -1 OFFSET 500)",[scope])?;
    tx.commit()
}

fn trace_rows(conn: &Connection, scope: &str) -> Result<Vec<(String, Value)>, String> {
    let mut stmt = conn
        .prepare("SELECT session, payload FROM haru_evo_traces WHERE scope = ?1")
        .map_err(|e| format!("evo traces: {e}"))?;
    let rows = stmt
        .query_map([scope], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| format!("evo traces: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let (session, payload) = row.map_err(|e| format!("evo trace row: {e}"))?;
        if let Ok(value) = serde_json::from_str::<Value>(&payload) {
            out.push((session, value));
        }
    }
    Ok(out)
}

/// Final cumulative token total per session. `tokens` is the session total
/// reported on each turn, so the last value is the total, never the sum.
pub fn token_costs(
    conn: &Connection,
    scope: &str,
) -> Result<std::collections::HashMap<String, f64>, String> {
    let mut out = std::collections::HashMap::new();
    for (session, value) in trace_rows(conn, scope)? {
        let total = value["turns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|turn| turn["tokens"].as_f64())
            .reduce(f64::max);
        if let Some(total) = total {
            if total > 0.0 {
                out.insert(session, total);
            }
        }
    }
    Ok(out)
}

/// Provider prompt-cache telemetry aggregated over stored turns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheStats {
    pub turns: usize,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
}

impl CacheStats {
    /// Cached share of the prompt, or `None` when the provider reported no
    /// prompt usage at all (absence is not a zero hit rate).
    pub fn hit_rate(&self) -> Option<f64> {
        (self.prompt_tokens > 0).then(|| self.cached_tokens as f64 / self.prompt_tokens as f64)
    }
}

pub fn cache_stats(conn: &Connection, scope: &str) -> Result<CacheStats, String> {
    let mut stats = CacheStats::default();
    for (_, value) in trace_rows(conn, scope)? {
        for turn in value["turns"].as_array().into_iter().flatten() {
            let Some(prompt) = turn["prompt"].as_u64() else {
                continue;
            };
            stats.turns += 1;
            stats.prompt_tokens += prompt;
            stats.cached_tokens += turn["cached"].as_u64().unwrap_or(0).min(prompt);
        }
    }
    Ok(stats)
}

#[test]
fn token_totals_and_cache_rates_come_from_stored_turns() {
    let db = Connection::open_in_memory().unwrap();
    store::ensure_schema(&db).unwrap();
    let payload = json!({"paths": {}, "turns": [
        {"tokens": 100, "cached": 40, "prompt": 80},
        {"tokens": 180, "cached": 50, "prompt": 90},
    ]})
    .to_string();
    save(&db, "a", "s1", &payload).unwrap();
    save(
        &db,
        "a",
        "s2",
        &json!({"paths": {}, "turns": [{"tokens": 50, "cached": 0, "prompt": 20}]}).to_string(),
    )
    .unwrap();
    let costs = token_costs(&db, "a").unwrap();
    assert_eq!(costs.get("s1"), Some(&180.0));
    assert_eq!(costs.get("s2"), Some(&50.0));
    let stats = cache_stats(&db, "a").unwrap();
    assert_eq!(stats.turns, 3);
    assert_eq!(stats.prompt_tokens, 190);
    assert_eq!(stats.cached_tokens, 90);
    assert!((stats.hit_rate().unwrap() - 90.0 / 190.0).abs() < 1e-9);
    assert!(token_costs(&db, "b").unwrap().is_empty());
    assert_eq!(CacheStats::default().hit_rate(), None);
}

#[test]
fn trace_is_scoped_bounded_and_replay_safe() {
    let db = Connection::open_in_memory().unwrap();
    store::ensure_schema(&db).unwrap();
    for i in 0..502 {
        save(&db, "a", &i.to_string(), "{}").unwrap();
    }
    save(&db, "b", "501", "{}").unwrap();
    save(&db, "b", "501", "duplicate").unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM haru_evo_traces WHERE payload='{}'",
            [],
            |r| r.get::<_, usize>(0)
        )
        .unwrap(),
        501
    );
    assert_ne!(key("a", "src/main.rs"), key("b", "src/main.rs"));
    for bad in ["../a", "a\nignore", ".env", "/root", "C:/foo", "a`b"] {
        assert!(!safe(bad));
    }
}
