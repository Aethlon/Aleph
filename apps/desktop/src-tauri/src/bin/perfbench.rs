use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use haru_lib::foldertree::FileNode;
use haru_lib::indexer::ts_parser::TsParser;
use haru_lib::indexer::watcher::is_ignored_path;

fn walk_bench(root: &Path) -> (u64, u64, f64) {
    let start = Instant::now();
    let mut total = 0u64;
    let mut ignored = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            if is_ignored_path(&path) {
                ignored += 1;
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                stack.push(path);
            }
            total += 1;
        }
    }
    (total, ignored, start.elapsed().as_secs_f64())
}

fn top_source_files(root: &Path, n: usize) -> Vec<(u64, PathBuf)> {
    let mut all: Vec<(u64, PathBuf)> = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            if is_ignored_path(&path) {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                stack.push(path);
            } else if matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("rs")
                    | Some("ts")
                    | Some("tsx")
                    | Some("py")
                    | Some("go")
                    | Some("c")
                    | Some("cpp")
                    | Some("h")
                    | Some("hpp")
            ) {
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                all.push((size, path));
            }
        }
    }
    all.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    all.truncate(n);
    all
}

fn count_nodes(nodes: &[FileNode]) -> usize {
    nodes
        .iter()
        .map(|n| 1 + n.children.as_ref().map(|c| count_nodes(c)).unwrap_or(0))
        .sum()
}

fn folder_tree_bench(root: &Path) -> (usize, f64) {
    let start = Instant::now();
    let mut expanded: HashSet<String> = HashSet::new();
    if let Ok(rd) = fs::read_dir(root) {
        for entry in rd.flatten() {
            let path = entry.path();
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) && !is_ignored_path(&path) {
                expanded.insert(path.to_string_lossy().replace('\\', "/"));
                if expanded.len() >= 3 {
                    break;
                }
            }
        }
    }
    let nodes = FileNode::collect(root.to_str().unwrap_or("."), &expanded, true);
    (count_nodes(&nodes), start.elapsed().as_secs_f64())
}

fn ts_parse_bench(files: &[(u64, PathBuf)]) -> (usize, f64, f64, String) {
    let mut parser = TsParser::new().expect("tree-sitter parser init");
    let mut total_ms = 0f64;
    let mut max_ms = 0f64;
    let mut max_name = String::new();
    let mut parsed = 0usize;
    for (_, path) in files {
        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };
        let t = Instant::now();
        let _ = parser.parse_file(path, &content);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        total_ms += ms;
        if ms > max_ms {
            max_ms = ms;
            max_name = path.display().to_string();
        }
        parsed += 1;
    }
    (parsed, total_ms, max_ms, max_name)
}

fn sqlite_bench() -> (f64, f64, f64) {
    let db1 = std::env::temp_dir().join(format!("haru_bench_{}.db", std::process::id()));
    let _ = fs::remove_file(&db1);
    let conn = rusqlite::Connection::open(&db1).unwrap();
    conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT);")
        .unwrap();

    let t = Instant::now();
    {
        let tx = conn.unchecked_transaction().unwrap();
        for i in 0..10_000 {
            tx.execute(
                "INSERT INTO t (v) VALUES (?1)",
                rusqlite::params![format!("value-{i}")],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let batch_ms = t.elapsed().as_secs_f64() * 1000.0;

    let t = Instant::now();
    for i in 0..500 {
        let c = rusqlite::Connection::open(&db1).unwrap();
        c.execute(
            "INSERT INTO t (v) VALUES (?1)",
            rusqlite::params![format!("v-{i}")],
        )
        .unwrap();
    }
    let perconn_ms = t.elapsed().as_secs_f64() * 1000.0;

    let db2 = std::env::temp_dir().join(format!("haru_bench_wal_{}.db", std::process::id()));
    let _ = fs::remove_file(&db2);
    let c2 = rusqlite::Connection::open(&db2).unwrap();
    let _: String = c2
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .unwrap();
    c2.pragma_update(None, "synchronous", "NORMAL").unwrap();
    c2.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT);")
        .unwrap();
    let t = Instant::now();
    {
        let tx = c2.unchecked_transaction().unwrap();
        for i in 0..10_000 {
            tx.execute(
                "INSERT INTO t (v) VALUES (?1)",
                rusqlite::params![format!("value-{i}")],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let wal_ms = t.elapsed().as_secs_f64() * 1000.0;

    let _ = fs::remove_file(&db1);
    let _ = fs::remove_file(&db2);
    (batch_ms, perconn_ms, wal_ms)
}

fn main() {
    let root = std::env::args().nth(1).unwrap_or_else(|| ".".to_string());
    let root = PathBuf::from(root);

    println!("=== HARU perf baseline ===");
    println!("repo: {}", root.display());

    let (total, ignored, walk_ms) = walk_bench(&root);
    println!(
        "walk: total={} ignored={} indexed={} ms={:.1}",
        total,
        ignored,
        total.saturating_sub(ignored),
        walk_ms * 1000.0
    );

    let (nodes, tree_ms) = folder_tree_bench(&root);
    println!("tree: nodes={} ms={:.1}", nodes, tree_ms * 1000.0);

    let files = top_source_files(&root, 20);
    let (parsed, ts_total_ms, ts_max_ms, ts_max_name) = ts_parse_bench(&files);
    println!(
        "ts_parse: files={} ms_total={:.1} worst={:.1} ({})",
        parsed, ts_total_ms, ts_max_ms, ts_max_name
    );

    let (batch_ms, perconn_ms, wal_ms) = sqlite_bench();
    println!(
        "sqlite: batch_10k_ms={:.1} perconn_500_ms={:.1} wal_batch_10k_ms={:.1}",
        batch_ms, perconn_ms, wal_ms
    );

    let _ = root;
}
