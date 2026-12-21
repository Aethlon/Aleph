//! `haru-index` — console tooling for testing and inspecting HARU's code
//! indexer without launching the GUI.
//!
//! Usage:
//!   haru-index run <dir>            — run a full index, printing live progress
//!                                     and final per-table counts + timing.
//!   haru-index status <dir>         — show what is currently stored for <dir>.
//!   haru-index search <dir> <query> — hybrid FTS/symbol search.
//!   haru-index clean <dir>          — wipe the index DB for <dir> (force a
//!                                     fresh index on next open).
//!   haru-index verify               — run the 16-check pipeline suite
//!                                     (same as `cargo run --bin verify_pipeline`).

use std::path::PathBuf;
use std::time::Instant;

use tauri::{Listener, Manager};

fn project_db_dir(handle: &tauri::AppHandle, dir: &str) -> Result<PathBuf, String> {
    let app_data = handle.path().app_data_dir().map_err(|e| e.to_string())?;
    let clean = dir.replace('\\', "/");
    let hash = haru_lib::db::hash_path(&clean);
    Ok(app_data.join("projects").join(&hash))
}

fn open_db(handle: &tauri::AppHandle, dir: &str) -> Result<rusqlite::Connection, String> {
    let db_path = project_db_dir(handle, dir)?.join("haru.db");
    if !db_path.exists() {
        return Err(format!("no index DB at {} — run `haru-index run {}` first", db_path.display(), dir));
    }
    rusqlite::Connection::open(&db_path).map_err(|e| e.to_string())
}

fn count(conn: &rusqlite::Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap_or(0)
}

fn cmd_status(handle: &tauri::AppHandle, dir: &str) -> Result<(), String> {
    let conn = open_db(handle, dir)?;
    println!("project : {dir}");
    println!("db      : {}", project_db_dir(handle, dir)?.join("haru.db").display());
    println!("files            {}", count(&conn, "files"));
    println!("symbols          {}", count(&conn, "symbols"));
    println!("imports          {}", count(&conn, "imports"));
    println!("references       {}", count(&conn, "references_table"));
    println!("dependencies     {}", count(&conn, "symbol_dependencies"));
    println!("impact rows      {}", count(&conn, "impact_map"));
    println!("code chunks      {}", count(&conn, "code_chunks"));
    println!("fts entries      {}", count(&conn, "code_fts"));
    println!("summaries        {}", count(&conn, "summaries"));
    println!("memory facts     {}", count(&conn, "knowledge_facts"));
    println!("graph nodes      {}", count(&conn, "graph_nodes"));
    println!("graph edges      {}", count(&conn, "graph_edges"));
    Ok(())
}

fn cmd_search(handle: &tauri::AppHandle, dir: &str, query: &str) -> Result<(), String> {
    let conn = open_db(handle, dir)?;
    let results = haru_lib::indexer::search::execute_search(&conn, query)?;
    if results.is_empty() {
        println!("no results for \"{query}\"");
        return Ok(());
    }
    for (i, r) in results.iter().take(30).enumerate() {
        println!("{:>2}. {:<6} {:<3} {}", i + 1, r.score, r.matches.len(), r.file_path);
    }
    Ok(())
}

fn cmd_clean(handle: &tauri::AppHandle, dir: &str) -> Result<(), String> {
    let db_dir = project_db_dir(handle, dir)?;
    if db_dir.exists() {
        std::fs::remove_dir_all(&db_dir).map_err(|e| e.to_string())?;
        println!("removed {}", db_dir.display());
    } else {
        println!("no index stored for {dir}");
    }
    Ok(())
}

fn cmd_run(handle: &tauri::AppHandle, dir: &str) -> Result<(), String> {
    let dir = dir.trim_end_matches(['/', '\\']).to_string();
    let meta = std::fs::metadata(&dir).map_err(|e| format!("{dir}: {e}"))?;
    if !meta.is_dir() {
        return Err(format!("{dir} is not a directory"));
    }

    let progress_start = std::sync::Arc::new(std::sync::Mutex::new(Instant::now()));
    let last_line = std::sync::Arc::new(std::sync::Mutex::new(String::new()));

    {
        let progress_start = progress_start.clone();
        let last_line = last_line.clone();
        handle.listen::<serde_json::Value, _>("indexing-progress", move |event| {
            let p = event.payload();
            let status = p.get("status").and_then(|v| v.as_str()).unwrap_or("");
            let indexed = p.get("indexed_count").and_then(|v| v.as_u64()).unwrap_or(0);
            let total = p.get("total_count").and_then(|v| v.as_u64()).unwrap_or(0);
            let file = p.get("current_file").and_then(|v| v.as_str()).unwrap_or("");
            let elapsed = progress_start.lock().unwrap().elapsed().as_secs_f32();
            let file_short = std::path::Path::new(file)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            let line = format!(
                "[{elapsed:>7.2}s] {:<20} {indexed:>6}/{:<6} {}",
                status, total, file_short
            );
            let mut guard = last_line.lock().unwrap();
            if *guard != line {
                *guard = line.clone();
                println!("{line}");
            }
        });
    }

    {
        handle.listen::<serde_json::Value, _>("indexing-done", |event| {
            let p = event.payload();
            println!(
                "indexing-done: {} files, {} symbols in {:.2}s",
                p.get("files_indexed").and_then(|v| v.as_u64()).unwrap_or(0),
                p.get("symbols_indexed").and_then(|v| v.as_u64()).unwrap_or(0),
                p.get("duration_ms").and_then(|v| v.as_u64()).unwrap_or(0) as f64 / 1000.0,
            );
        });
    }

    let manager = haru_lib::indexer::manager::get_manager();
    let t0 = Instant::now();
    manager.start_indexing(handle.clone(), dir.clone())?;

    let timeout = std::time::Duration::from_secs(20 * 60);
    while manager.get_status() != "Idle" {
        if t0.elapsed() > timeout {
            return Err("indexing did not finish within 20 minutes".to_string());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    println!(
        "[{:>7.2}s] indexing finished",
        t0.elapsed().as_secs_f32()
    );

    cmd_status(handle, &dir)?;
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let usage = "usage: haru-index <run|status|search|clean> <dir> [query]";

    let Some(cmd) = args.get(1) else {
        println!("{usage}");
        return;
    };

    if cmd == "verify" {
        println!("run `cargo run --bin verify_pipeline` for the 16-check suite");
        return;
    }

    let Some(dir) = args.get(2) else {
        println!("{usage}");
        return;
    };

    let app = tauri::test::mock_app();
    let handle = app.handle();

    let result = match cmd.as_str() {
        "run" => cmd_run(&handle, dir),
        "status" => cmd_status(&handle, dir),
        "search" => {
            let query = args.get(3).map(|s| s.as_str()).unwrap_or("");
            cmd_search(&handle, dir, query)
        }
        "clean" => cmd_clean(&handle, dir),
        _ => {
            println!("{usage}");
            return;
        }
    };

    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
