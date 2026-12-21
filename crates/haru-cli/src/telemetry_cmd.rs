//! `haru telemetry` - local behaviour telemetry and opt-in remote sync.
//!
//! The store is the same SQLite file the desktop and `haru-telemetry` write.
//! Remote sync is explicit: it is off by default, `remote enable` prints what
//! will be sent, and only aggregates described in `docs/TELEMETRY.md` leave the
//! machine. Nothing is sent silently.

use haru_config::GlobalConfig;
use haru_telemetry::{days_ago_ms, format_ms, now_ms, Store};

use crate::ui;

fn open() -> Result<Store, String> {
    Store::open(&haru_telemetry::default_db_path())
}

pub fn status() -> Result<(), String> {
    let store = open()?;
    let status = store.status()?;
    let config = GlobalConfig::load().unwrap_or_default();
    println!(
        "  {} {}",
        ui::dim("database"),
        haru_telemetry::default_db_path().display()
    );
    println!(
        "  {} {}",
        ui::dim("recording"),
        if status.enabled {
            ui::green("on")
        } else {
            ui::yellow("off")
        }
    );
    println!("  {} {}", ui::dim("events"), ui::commas(status.events));
    println!(
        "  {} {} → {}",
        ui::dim("window"),
        status
            .first_ms
            .map(format_ms)
            .unwrap_or_else(|| "-".to_string()),
        status
            .last_ms
            .map(format_ms)
            .unwrap_or_else(|| "-".to_string())
    );
    println!(
        "  {} {}",
        ui::dim("remote"),
        if config.telemetry.remote {
            ui::green(&config.telemetry.endpoint)
        } else {
            ui::dim("off (opt-in: haru telemetry remote enable --url <endpoint>)")
        }
    );
    println!(
        "  {}",
        ui::dim("scope: agentic loop + Vanta; no prompts, paths, arguments or output")
    );
    Ok(())
}

pub fn print_summary(days: u32) -> Result<(), String> {
    let store = open()?;
    let summary = store.summary(days_ago_ms(days), None)?;
    println!();
    println!(
        "  {} {}",
        ui::bold("behaviour"),
        ui::dim(format!(
            "last {days} day{}",
            if days == 1 { "" } else { "s" }
        ))
    );
    println!("{}", ui::rule());
    println!(
        "  {:<14} {:>8}   {}",
        ui::dim("runs"),
        ui::commas(summary.runs),
        ui::dim(format!(
            "{} completed · {} verified · {} corrected",
            ui::commas(summary.completed),
            ui::commas(summary.verified),
            ui::commas(summary.corrected)
        ))
    );
    println!(
        "  {:<14} {:>8}   {}",
        ui::dim("failed"),
        ui::commas(summary.failed),
        ui::dim(format!("{} cancelled", ui::commas(summary.cancelled)))
    );
    println!(
        "  {:<14} {:>8}   {}",
        ui::dim("tokens"),
        ui::commas(summary.input_tokens + summary.output_tokens),
        ui::dim(format!(
            "in {} · out {} · cached {}",
            ui::commas(summary.input_tokens),
            ui::commas(summary.output_tokens),
            ui::commas(summary.cached_tokens)
        ))
    );
    println!(
        "  {:<14} {:>8}   {}",
        ui::dim("tools"),
        ui::commas(summary.tool_calls),
        ui::dim(format!(
            "{} failed ({:.1}%)",
            ui::commas(summary.tool_failures),
            summary.tool_failure_rate * 100.0
        ))
    );
    if summary.feedback_yes + summary.feedback_no > 0 {
        println!(
            "  {:<14} {:>8}   {}",
            ui::dim("feedback"),
            ui::commas(summary.feedback_yes + summary.feedback_no),
            ui::dim(format!(
                "{} yes · {} no · {:.0}% satisfied",
                ui::commas(summary.feedback_yes),
                ui::commas(summary.feedback_no),
                summary.satisfaction_rate * 100.0
            ))
        );
    }
    if !summary.top_tools.is_empty() {
        println!();
        for tool in &summary.top_tools {
            println!(
                "  {} {:>7} calls  {:>5.1}% fail  p95 {}ms",
                ui::accent(format!("{:<22}", tool.name)),
                ui::commas(tool.calls),
                tool.failure_rate * 100.0,
                tool.p95_ms
            );
        }
    }
    if !summary.top_errors.is_empty() {
        println!();
        for error in &summary.top_errors {
            println!(
                "  {} {:>5}  {}",
                ui::red(format!("{:<20}", error.kind)),
                ui::commas(error.count),
                ui::dim(&error.source)
            );
        }
    }
    println!();
    println!(
        "  {}",
        ui::dim("corrected = the next prompt in the thread read as a correction (heuristic)")
    );
    println!();
    Ok(())
}

pub fn enable(url: &str, token: &str, config: &mut GlobalConfig, json: bool) -> Result<(), String> {
    let url = url.trim();
    if url.is_empty() {
        return Err(
            "usage: haru telemetry remote enable --url <https endpoint> [--token ...]".to_string(),
        );
    }
    if !url.starts_with("https://") && !url.starts_with("http://127.0.0.1") {
        return Err(
            "remote telemetry must use https:// (or loopback http://127.0.0.1)".to_string(),
        );
    }
    config.telemetry.remote = true;
    config.telemetry.endpoint = url.to_string();
    config.telemetry.token = token.trim().to_string();
    config.save()?;
    if json {
        // Never echo the token itself, only whether one was stored.
        println!(
            "{}",
            serde_json::json!({
                "remote": true,
                "endpoint": url,
                "token_set": !config.telemetry.token.is_empty(),
            })
        );
        return Ok(());
    }
    println!("  {} {}", ui::green("remote telemetry on"), ui::dim(url));
    println!();
    println!(
        "  {}",
        ui::bold("exactly what is sent, and only after a run:")
    );
    for line in [
        "run start/end: intent, mode, outcome, duration, turns, tool calls",
        "tokens: input/output/cached, model and provider names",
        "tool calls: name, status, duration, error class",
        "verification: pass/fail and cycle count",
        "vanta.index: file/symbol/edge counts and duration",
        "ids are salted hashes; no prompts, paths, arguments or output",
    ] {
        println!("  {} {}", ui::dim("·"), ui::dim(line));
    }
    println!();
    println!(
        "  {}",
        ui::dim("disable any time: haru telemetry remote disable · inspect: haru telemetry status")
    );
    Ok(())
}

pub fn disable(config: &mut GlobalConfig, json: bool) -> Result<(), String> {
    config.telemetry.remote = false;
    config.telemetry.endpoint.clear();
    config.telemetry.token.clear();
    config.save()?;
    if json {
        println!(
            "{}",
            serde_json::json!({ "remote": false, "endpoint": null })
        );
        return Ok(());
    }
    println!(
        "  {}",
        ui::dim("remote telemetry off; local recording is unchanged")
    );
    Ok(())
}

pub fn sync(
    rt: &tokio::runtime::Runtime,
    config: &mut GlobalConfig,
    dry_run: bool,
    json: bool,
) -> Result<(), String> {
    if !config.telemetry.remote || config.telemetry.endpoint.trim().is_empty() {
        return Err("remote telemetry is off".to_string());
    }
    let store = open()?;
    let since = config.telemetry.last_sync_ms.max(0);
    let export = store.export(since, None)?;
    let events = export
        .get("summary")
        .and_then(|summary| summary.get("runs"))
        .and_then(|runs| runs.as_u64())
        .unwrap_or(0);
    let body = serde_json::to_vec(&export).map_err(|e| format!("encode: {e}"))?;
    if dry_run {
        if json {
            println!(
                "{}",
                serde_json::json!({
                    "dry_run": true,
                    "runs": events,
                    "bytes": body.len(),
                    "since_ms": since,
                })
            );
            return Ok(());
        }
        println!(
            "  {} {} · {} bytes · since {}",
            ui::dim("would send"),
            ui::commas(events),
            ui::commas(body.len() as u64),
            format_ms(since)
        );
        return Ok(());
    }
    let endpoint = config.telemetry.endpoint.trim().to_string();
    let token = config.telemetry.token.trim().to_string();
    let result = rt.block_on(async {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| format!("http: {e}"))?;
        let mut request = client
            .post(&endpoint)
            .header("content-type", "application/json")
            .body(body.clone());
        if !token.is_empty() {
            request = request.bearer_auth(&token);
        }
        let response = request.send().await.map_err(|e| {
            crate::client::ApiError::transport("telemetry sync", &e, &[&token]).message
        })?;
        let status = response.status();
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(crate::client::parse_retry_after);
        let text = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(crate::client::classify_http(
                status.as_u16(),
                retry_after,
                &text,
                &[&token],
            )
            .message);
        }
        Ok::<(), String>(())
    })?;
    let _ = result;
    config.telemetry.last_sync_ms = now_ms();
    config.save()?;
    if json {
        println!(
            "{}",
            serde_json::json!({
                "synced": true,
                "runs": events,
                "bytes": body.len(),
                "last_sync_ms": config.telemetry.last_sync_ms,
            })
        );
        return Ok(());
    }
    println!(
        "  {} {} · {} bytes",
        ui::green("synced"),
        ui::commas(events),
        ui::commas(body.len() as u64)
    );
    Ok(())
}

/// `haru telemetry status --json`: one parseable JSON object.
pub fn status_json() -> Result<(), String> {
    let store = open()?;
    let status = store.status()?;
    let config = GlobalConfig::load().unwrap_or_default();
    println!(
        "{}",
        serde_json::json!({
            "database": haru_telemetry::default_db_path().display().to_string(),
            "enabled": status.enabled,
            "events": status.events,
            "first_ms": status.first_ms,
            "last_ms": status.last_ms,
            "schema_version": status.schema_version,
            "remote": config.telemetry.remote,
            "remote_endpoint": if config.telemetry.remote { config.telemetry.endpoint.clone() } else { String::new() },
            "last_sync_ms": config.telemetry.last_sync_ms,
        })
    );
    Ok(())
}

/// `haru telemetry summary --json`: the store's own summary shape.
pub fn print_summary_json(days: u32) -> Result<(), String> {
    let store = open()?;
    let summary = store.summary(days_ago_ms(days), None)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&summary).map_err(|e| format!("encode: {e}"))?
    );
    Ok(())
}

/// Automatic only after the user opted in. Failures are surfaced once, in dim
/// text, so a flaky endpoint cannot break the chat loop.
pub fn maybe_sync(rt: &tokio::runtime::Runtime, config: &mut GlobalConfig) {
    if !config.telemetry.remote || config.telemetry.endpoint.trim().is_empty() {
        return;
    }
    if let Err(error) = sync(rt, config, false, false) {
        ui::note(&format!("telemetry sync: {error}"));
    }
}
