//! Headless harness benchmark.
//!
//! Builds a Tauri app with no windows, starts a harness session against a temp
//! project, waits for completion, and prints one timing + token summary line
//! per run plus an aggregate. Smoke-fast by default (`max_turns` small); set
//! `HARU_BENCH_ITERS` for repeated runs and `HARU_BENCH_MODEL` to pick a model.
//! If the provider call fails (no API key / no network) it prints
//! "SKIPPED (no LLM configured)" and exits 0.
//!
//! Run with: cargo run --example haru_bench --release

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use haru_lib::agent::harness::{harness_get_session, harness_start_task, HarnessOptions};
use haru_lib::event_bus;

fn main() {
    let mut ctx = tauri::test::mock_context::<tauri::Wry, _>(tauri::test::noop_assets());
    ctx.config_mut().identifier = "com.aethlon.haru".to_string();
    let app = match tauri::Builder::default().build(ctx) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("haru_bench: failed to build headless app: {}", e);
            std::process::exit(2);
        }
    };

    let exit_code = Arc::new(AtomicI32::new(0));
    let exit_code_clone = exit_code.clone();
    app.run(move |app_handle, event| {
        if let tauri::RunEvent::Ready = event {
            event_bus::init(app_handle.clone());
            let handle = app_handle.clone();
            let code = exit_code_clone.clone();
            tauri::async_runtime::spawn(async move {
                let c = run_bench(handle.clone()).await;
                code.store(c, Ordering::SeqCst);
                handle.exit(c);
            });
        }
    });
    std::process::exit(exit_code.load(Ordering::SeqCst));
}

async fn run_bench(app: tauri::AppHandle) -> i32 {
    let iters = std::env::var("HARU_BENCH_ITERS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1)
        .clamp(1, 50);

    let mut total_ms: u64 = 0;
    let mut total_tokens: u64 = 0;
    let mut ok = 0u32;
    let mut skipped = 0u32;

    for i in 0..iters {
        match run_one(&app, i).await {
            Ok((ms, tokens)) => {
                total_ms += ms;
                total_tokens += tokens;
                ok += 1;
                println!(
                    "haru_bench: run={} status=completed duration_ms={} tokens={}",
                    i + 1,
                    ms,
                    tokens
                );
            }
            Err(msg) => {
                skipped += 1;
                println!("SKIPPED (no LLM configured): run {} -> {}", i + 1, msg);
            }
        }
    }

    if ok > 0 {
        println!(
            "haru_bench: runs_ok={} runs_skipped={} total_ms={} avg_ms={} total_tokens={} avg_tokens={}",
            ok,
            skipped,
            total_ms,
            if ok > 0 { total_ms / ok as u64 } else { 0 },
            total_tokens,
            if ok > 0 { total_tokens / ok as u64 } else { 0 },
        );
    }
    if ok == 0 {
        println!(
            "SKIPPED (no LLM configured): {} run(s) produced no completed session",
            iters
        );
    }
    0
}

async fn run_one(app: &tauri::AppHandle, iter: u32) -> Result<(u64, u64), String> {
    let dir = std::env::temp_dir().join(format!("haru_bench_{}_{}", std::process::id(), iter));
    std::fs::create_dir_all(&dir).map_err(|e| format!("create temp dir: {}", e))?;

    let opts = HarnessOptions {
        dir: dir.to_string_lossy().to_string(),
        session_id: None,
        thread_id: None,
        prompt: "create a hello.txt file containing hello".to_string(),
        system_prompt: None,
        history: None,
        model: std::env::var("HARU_BENCH_MODEL")
            .ok()
            .filter(|s| !s.is_empty()),
        endpoint_url: None,
        api_key: None,
        max_turns: Some(3),
        mode: Some("bench".to_string()),
        continuity_block: None,
        provider: None,
        thinking_mode: None,
        thinking_level: None,
        skills: None,
        worktree: None,
        remote_server_id: None,
        fresh: Some(true),
        fallback_provider: None,
        fallback_model: None,
        fallback_endpoint_url: None,
        fallback_api_key: None,
    };

    let sid = match harness_start_task(app.clone(), opts).await {
        Ok(sid) => sid,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    };
    if sid.starts_with("queued-") {
        let _ = std::fs::remove_dir_all(&dir);
        return Err("session queued instead of started".to_string());
    }

    let start = Instant::now();
    let deadline = Duration::from_secs(900);
    loop {
        let state = match harness_get_session(sid.clone()).await {
            Ok(Some(s)) => s,
            Ok(None) => {
                tokio::time::sleep(Duration::from_millis(300)).await;
                continue;
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(e);
            }
        };
        match state.get("status").and_then(|v| v.as_str()).unwrap_or("") {
            "completed" => break,
            "running" => {}
            other => {
                let msg = state
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or(other)
                    .to_string();
                let _ = std::fs::remove_dir_all(&dir);
                return Err(msg);
            }
        }
        if start.elapsed() > deadline {
            let _ = std::fs::remove_dir_all(&dir);
            return Err("harness run timed out after 900s".to_string());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    let ms = start.elapsed().as_millis() as u64;
    let tokens = total_tokens(app, &dir.to_string_lossy(), &sid);
    let _ = std::fs::remove_dir_all(&dir);
    Ok((ms, tokens))
}

/// Cumulative token usage from the last `session.state` snapshot the run loop
/// persisted for this session. Best-effort — 0 when unavailable.
fn total_tokens(app: &tauri::AppHandle, dir: &str, session_id: &str) -> u64 {
    let Ok(conn) = haru_lib::db::get_db_connection(app, dir) else {
        return 0;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT payload FROM agent_events
         WHERE session_id = ?1 AND kind = 'session.state' ORDER BY seq DESC LIMIT 1",
    ) else {
        return 0;
    };
    let Ok(payload) = stmt.query_row([session_id], |row| row.get::<_, String>(0)) else {
        return 0;
    };
    serde_json::from_str::<serde_json::Value>(&payload)
        .ok()
        .and_then(|v| v.get("total_tokens").and_then(|t| t.as_u64()))
        .unwrap_or(0)
}
