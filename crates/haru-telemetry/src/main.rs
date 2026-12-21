//! `haru-telemetry` - read the agentic-loop + Vanta behaviour log.
//!
//! The app writes `telemetry.sqlite`; this binary opens the same file. It never
//! talks to the app, so it works while HARU is closed and from a terminal.
//!
//! ```text
//! haru-telemetry summary --days 7
//! haru-telemetry runs --days 7 --limit 20
//! haru-telemetry errors
//! haru-telemetry tools --days 30
//! haru-telemetry tokens --days 30
//! haru-telemetry export --out telemetry-out
//! haru-telemetry status
//! haru-telemetry disable
//! ```

use haru_telemetry::{
    day_key, days_ago_ms, format_ms, now_ms, ErrorGroup, Event, RunRow, Store, Summary, TokenDay,
    ToolStat, TOOL_CALL,
};
use std::path::{Path, PathBuf};

const APP_ID: &str = "com.aethlon.haru";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" || args[0] == "help" {
        print_help();
        return;
    }
    if args[0] == "--version" || args[0] == "-V" {
        println!("haru-telemetry {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if let Err(error) = run(&args) {
        eprintln!("haru-telemetry: {error}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let command = args[0].as_str();
    let db_path = opt(args, "--db")
        .map(PathBuf::from)
        .unwrap_or_else(default_db_path);
    let store = Store::open(&db_path)?;
    let json = has(args, "--json");
    let days = opt(args, "--days")
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or_else(|| if command == "export" { 30 } else { 7 });
    let since = days_ago_ms(days);
    let project = opt(args, "--project");

    match command {
        "summary" => {
            let summary = store.summary(since, project.as_deref())?;
            if json {
                print_json(&serde_json::json!({ "summary": summary, "db": db_path }))?;
            } else {
                print_summary(&summary, &db_path, days, project.as_deref(), &store);
            }
        }
        "runs" => {
            let limit = opt(args, "--limit")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(20);
            let rows = store.runs(since, project.as_deref(), limit)?;
            if json {
                print_json(&rows)?;
            } else {
                print_runs(&rows, days);
            }
        }
        "errors" => {
            let limit = opt(args, "--limit")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(30);
            let mut groups = store.error_groups(since, project.as_deref())?;
            groups.truncate(limit);
            if json {
                print_json(&groups)?;
            } else {
                print_errors(&groups, days);
            }
        }
        "tools" => {
            let stats = store.tool_stats(since, project.as_deref())?;
            if json {
                print_json(&stats)?;
            } else {
                print_tools(&stats, days);
            }
        }
        "tokens" => {
            let daily = store.daily_tokens(since, project.as_deref())?;
            if json {
                print_json(&daily)?;
            } else {
                print_tokens(&daily, days);
            }
        }
        "recent" => {
            let limit = opt(args, "--limit")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(40);
            let events = store.recent(limit, opt(args, "--kind").as_deref())?;
            if json {
                print_json(&events)?;
            } else {
                print_recent(&events);
            }
        }
        "export" => {
            let out = opt(args, "--out")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("telemetry-out"));
            let export = store.export(since, project.as_deref())?;
            let summary: Summary = serde_json::from_value(export["summary"].clone())
                .map_err(|e| format!("export summary: {e}"))?;
            let runs: Vec<RunRow> = serde_json::from_value(export["runs"].clone())
                .map_err(|e| format!("export runs: {e}"))?;
            let tools: Vec<ToolStat> = serde_json::from_value(export["tools"].clone())
                .map_err(|e| format!("export tools: {e}"))?;
            let errors: Vec<ErrorGroup> = serde_json::from_value(export["errors"].clone())
                .map_err(|e| format!("export errors: {e}"))?;
            let daily: Vec<TokenDay> = serde_json::from_value(export["daily"].clone())
                .map_err(|e| format!("export daily: {e}"))?;
            std::fs::create_dir_all(&out).map_err(|e| format!("create {}: {e}", out.display()))?;
            let stamp = stamp(now_ms());
            let json_path = out.join(format!("telemetry-{stamp}.json"));
            let md_path = out.join(format!("telemetry-{stamp}.md"));
            let text =
                serde_json::to_string_pretty(&export).map_err(|e| format!("encode json: {e}"))?;
            std::fs::write(&json_path, &text).map_err(|e| format!("write json: {e}"))?;
            let report = markdown_report(&summary, &runs, &tools, &errors, &daily, days, &db_path);
            std::fs::write(&md_path, &report).map_err(|e| format!("write markdown: {e}"))?;
            // A stable name makes the newest report one path in an editor.
            let _ = std::fs::copy(&json_path, out.join("latest.json"));
            let _ = std::fs::copy(&md_path, out.join("latest.md"));
            if json {
                print_json(&serde_json::json!({ "json": json_path, "markdown": md_path }))?;
            } else {
                println!("wrote {}", json_path.display());
                println!("wrote {}", md_path.display());
                println!("wrote {}", out.join("latest.md").display());
            }
        }
        "status" => {
            let status = store.status()?;
            if json {
                print_json(&serde_json::json!({ "status": status, "db": db_path }))?;
            } else {
                println!("HARU telemetry");
                println!("  database   {}", db_path.display());
                println!("  enabled    {}", if status.enabled { "yes" } else { "no" });
                println!("  events     {}", commas(status.events));
                println!(
                    "  window     {} -> {}",
                    status
                        .first_ms
                        .map(format_ms)
                        .unwrap_or_else(|| "-".to_string()),
                    status
                        .last_ms
                        .map(format_ms)
                        .unwrap_or_else(|| "-".to_string())
                );
                println!("  schema     v{}", status.schema_version);
                println!();
                println!("Scope: agentic loop + Vanta behaviour only. No prompts, file paths,");
                println!("tool arguments or output are stored; ids are salted hashes.");
            }
        }
        "enable" | "disable" => {
            let enabled = command == "enable";
            store.set_enabled(enabled)?;
            if json {
                print_json(&serde_json::json!({ "enabled": enabled }))?;
            } else {
                println!(
                    "telemetry {} for future events (existing rows are kept).",
                    if enabled { "enabled" } else { "disabled" }
                );
            }
        }
        "clear" => {
            if !has(args, "--yes") {
                return Err("clear deletes every telemetry row; pass --yes to confirm".to_string());
            }
            let removed = store.clear()?;
            if json {
                print_json(&serde_json::json!({ "removed": removed }))?;
            } else {
                println!("removed {removed} events.");
            }
        }
        "demo" => {
            // A deterministic sample run so the CLI can be exercised without
            // waiting for the app. It writes to the selected database exactly
            // like the app would, with synthetic hashed ids.
            seed_demo(&store)?;
            println!("wrote a demo run and tool calls to {}", db_path.display());
        }
        other => {
            return Err(format!(
                "unknown command '{other}'. Try `haru-telemetry help`."
            ))
        }
    }
    Ok(())
}

fn print_help() {
    println!(
        "haru-telemetry {}\n\
         \n\
         Behaviour telemetry for the HARU agentic loop and Vanta.\n\
         Reads the same SQLite file the app writes; safe to run while HARU is open.\n\
         \n\
         USAGE\n\
           haru-telemetry <command> [options]\n\
         \n\
         COMMANDS\n\
           summary     Runs, outcomes, corrections, tokens, tool health (default 7d)\n\
           runs        Per-run table: outcome, turns, tools, tokens, duration\n\
           errors      Grouped error classes with source and last seen\n\
           tools       Per-tool calls, failure rate, p50/p95 duration\n\
           tokens      Tokens and verification by day\n\
           recent      Raw recent events (kind, name, status, duration)\n\
           export      Write JSON + Markdown to telemetry-out/ (default 30d)\n\
           status      Database path, enabled flag, event count, schema\n\
           enable      Start recording future events\n\
           disable     Stop recording future events (rows are kept)\n\
           clear       Delete all rows (requires --yes)\n\
           demo        Write a synthetic run for trying the CLI\n\
         \n\
         OPTIONS\n\
           --days N        Window in days (default 7; export 30)\n\
           --limit N       Row cap for runs/errors/recent\n\
           --project PATH  Filter to one project (hashed before it is stored)\n\
           --kind KIND     Filter recent by event kind\n\
           --db PATH       Telemetry database (default: app data)\n\
           --out DIR       Export directory (default: telemetry-out)\n\
           --json          Machine-readable output\n\
           --yes           Confirm destructive commands\n\
         \n\
         PRIVACY\n\
           No prompt text, messages, file contents, paths, tool arguments or tool\n\
           output are recorded. Project/thread/session/run ids are hashed with an\n\
           install-local salt. Correction counts are a labelled heuristic.\n",
        env!("CARGO_PKG_VERSION")
    );
}

// -- paths --------------------------------------------------------------------

fn default_db_path() -> PathBuf {
    if let Ok(path) = std::env::var("HARU_TELEMETRY_DB") {
        if !path.trim().is_empty() {
            return PathBuf::from(path);
        }
    }
    if cfg!(windows) {
        let base = std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        return base.join(APP_ID).join("telemetry.sqlite");
    }
    if cfg!(target_os = "macos") {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        return PathBuf::from(home)
            .join("Library/Application Support")
            .join(APP_ID)
            .join("telemetry.sqlite");
    }
    let base = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            PathBuf::from(home).join(".local/share")
        });
    base.join(APP_ID).join("telemetry.sqlite")
}

// -- printing -----------------------------------------------------------------

fn print_json<T: serde::Serialize>(value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| format!("encode json: {e}"))?;
    println!("{text}");
    Ok(())
}

fn print_summary(summary: &Summary, db: &Path, days: u32, project: Option<&str>, store: &Store) {
    println!(
        "HARU telemetry - last {days} day{} - {}",
        if days == 1 { "" } else { "s" },
        format_ms(summary.since_ms)
    );
    println!("db {}", db.display());
    if let Some(project) = project {
        println!("project hash {}", store.hash(project));
    }
    println!();
    println!("Runs            {}", commas(summary.runs));
    println!(
        "Completed       {} ({})",
        commas(summary.completed),
        pct(summary.completion_rate)
    );
    println!(
        "Verified        {} ({})",
        commas(summary.verified),
        pct(summary.verification_rate)
    );
    println!("Unverified      {}", commas(summary.unverified));
    println!("Failed          {}", commas(summary.failed));
    println!("Cancelled       {}", commas(summary.cancelled));
    println!(
        "Corrected       {} ({})  <- heuristic, next prompt in thread",
        commas(summary.corrected),
        pct(summary.correction_rate)
    );
    if summary.feedback_yes + summary.feedback_no > 0 {
        println!(
            "Feedback        {} yes · {} no ({})",
            commas(summary.feedback_yes),
            commas(summary.feedback_no),
            pct(summary.satisfaction_rate)
        );
    }
    println!();
    println!(
        "Tokens          in {}  out {}  cached {}",
        commas(summary.input_tokens),
        commas(summary.output_tokens),
        commas(summary.cached_tokens)
    );
    println!(
        "Per run         {}   per verified {}",
        commas(summary.tokens_per_run.round() as u64),
        commas(summary.tokens_per_verified.round() as u64)
    );
    println!(
        "Avg turns       {:.1}   avg run {}",
        summary.avg_turns,
        human_duration(summary.avg_duration_ms as i64)
    );
    println!("Vanta indexes   {}", commas(summary.vanta_indexes));
    println!();
    println!(
        "Tool calls      {}   failures {} ({})",
        commas(summary.tool_calls),
        commas(summary.tool_failures),
        pct(summary.tool_failure_rate)
    );
    if !summary.top_tools.is_empty() {
        for tool in &summary.top_tools {
            println!(
                "  {:<24} {:>7} calls  {:>5} fail  p95 {}",
                tool.name,
                commas(tool.calls),
                pct(tool.failure_rate),
                human_duration(tool.p95_ms)
            );
        }
    }
    if !summary.top_errors.is_empty() {
        println!();
        println!("Top errors");
        for error in &summary.top_errors {
            println!(
                "  {:<20} {:>5}  {}",
                error.kind,
                commas(error.count),
                error.source
            );
        }
    }
    println!();
    println!("Corrected = a run whose next prompt in the same thread reads as a correction.");
    println!("Verified = edits were followed by a green programmatic gate.");
}

fn print_runs(rows: &[RunRow], days: u32) {
    println!("Runs - last {days} day{}", if days == 1 { "" } else { "s" });
    if rows.is_empty() {
        println!("  (no runs recorded)");
        return;
    }
    let mut table = vec![vec![
        "when".to_string(),
        "outcome".to_string(),
        "turns".to_string(),
        "tools".to_string(),
        "in/out".to_string(),
        "dur".to_string(),
        "corr".to_string(),
        "model".to_string(),
    ]];
    for row in rows {
        table.push(vec![
            format_ms(row.ts_ms),
            row.outcome.clone(),
            row.turns.to_string(),
            row.tool_calls.to_string(),
            format!(
                "{}/{}",
                compact(row.input_tokens),
                compact(row.output_tokens)
            ),
            human_duration(row.duration_ms),
            if row.corrected {
                "yes".to_string()
            } else {
                "-".to_string()
            },
            row.model.clone(),
        ]);
    }
    print_table(&table);
}

fn print_errors(groups: &[ErrorGroup], days: u32) {
    println!(
        "Errors - last {days} day{}",
        if days == 1 { "" } else { "s" }
    );
    if groups.is_empty() {
        println!("  (no errors recorded)");
        return;
    }
    let mut table = vec![vec![
        "count".to_string(),
        "class".to_string(),
        "source".to_string(),
        "last".to_string(),
    ]];
    for group in groups {
        table.push(vec![
            commas(group.count),
            group.kind.clone(),
            group.source.clone(),
            format_ms(group.last_ms),
        ]);
    }
    print_table(&table);
}

fn print_tools(stats: &[ToolStat], days: u32) {
    println!(
        "Tools - last {days} day{}",
        if days == 1 { "" } else { "s" }
    );
    if stats.is_empty() {
        println!("  (no tool calls recorded)");
        return;
    }
    let mut table = vec![vec![
        "tool".to_string(),
        "calls".to_string(),
        "fail".to_string(),
        "p50".to_string(),
        "p95".to_string(),
        "top error".to_string(),
    ]];
    for stat in stats {
        table.push(vec![
            stat.name.clone(),
            commas(stat.calls),
            pct(stat.failure_rate),
            human_duration(stat.p50_ms),
            human_duration(stat.p95_ms),
            stat.top_error.clone().unwrap_or_else(|| "-".to_string()),
        ]);
    }
    print_table(&table);
}

fn print_tokens(days_rows: &[TokenDay], days: u32) {
    println!(
        "Tokens by day - last {days} day{}",
        if days == 1 { "" } else { "s" }
    );
    if days_rows.is_empty() {
        println!("  (no finished runs recorded)");
        return;
    }
    let mut table = vec![vec![
        "day".to_string(),
        "runs".to_string(),
        "verified".to_string(),
        "input".to_string(),
        "output".to_string(),
        "cached".to_string(),
    ]];
    let mut input = 0u64;
    let mut output = 0u64;
    let mut cached = 0u64;
    for row in days_rows {
        input += row.input_tokens;
        output += row.output_tokens;
        cached += row.cached_tokens;
        table.push(vec![
            row.day.clone(),
            row.runs.to_string(),
            row.verified.to_string(),
            commas(row.input_tokens),
            commas(row.output_tokens),
            commas(row.cached_tokens),
        ]);
    }
    table.push(vec![
        "total".to_string(),
        days_rows.iter().map(|r| r.runs).sum::<u64>().to_string(),
        days_rows
            .iter()
            .map(|r| r.verified)
            .sum::<u64>()
            .to_string(),
        commas(input),
        commas(output),
        commas(cached),
    ]);
    print_table(&table);
}

fn print_recent(events: &[haru_telemetry::RecentEvent]) {
    if events.is_empty() {
        println!("(no events recorded)");
        return;
    }
    let mut table = vec![vec![
        "when".to_string(),
        "kind".to_string(),
        "name".to_string(),
        "status".to_string(),
        "dur".to_string(),
        "error".to_string(),
    ]];
    for event in events {
        table.push(vec![
            format_ms(event.ts_ms),
            event.kind.clone(),
            event.name.clone().unwrap_or_else(|| "-".to_string()),
            event.status.clone().unwrap_or_else(|| "-".to_string()),
            event
                .duration_ms
                .map(human_duration)
                .unwrap_or_else(|| "-".to_string()),
            event.error_kind.clone().unwrap_or_else(|| "-".to_string()),
        ]);
    }
    print_table(&table);
}

fn print_table(rows: &[Vec<String>]) {
    if rows.is_empty() {
        return;
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0usize; columns];
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }
    for (row_index, row) in rows.iter().enumerate() {
        let mut line = String::new();
        for (index, cell) in row.iter().enumerate() {
            if index > 0 {
                line.push_str("  ");
            }
            line.push_str(cell);
            if index + 1 < row.len() {
                let pad = widths[index].saturating_sub(cell.chars().count());
                line.push_str(&" ".repeat(pad));
            }
        }
        println!("{line}");
        if row_index == 0 {
            let total: usize = widths.iter().sum::<usize>() + 2 * (columns.saturating_sub(1));
            println!("{}", "-".repeat(total.min(160)));
        }
    }
}

fn markdown_report(
    summary: &Summary,
    runs: &[RunRow],
    tools: &[ToolStat],
    errors: &[ErrorGroup],
    daily: &[TokenDay],
    days: u32,
    db: &Path,
) -> String {
    let mut out = String::new();
    out.push_str("# HARU behaviour telemetry\n\n");
    out.push_str(&format!(
        "Window: last {} days (since {}). Database: `{}`.\n\n",
        days,
        format_ms(summary.since_ms),
        db.display()
    ));
    out.push_str("## Summary\n\n");
    out.push_str(&format!("| Metric | Value |\n|---|---|\n"));
    out.push_str(&format!("| Runs | {} |\n", commas(summary.runs)));
    out.push_str(&format!(
        "| Completed | {} ({}) |\n",
        commas(summary.completed),
        pct(summary.completion_rate)
    ));
    out.push_str(&format!(
        "| Verified after edits | {} ({}) |\n",
        commas(summary.verified),
        pct(summary.verification_rate)
    ));
    out.push_str(&format!("| Failed | {} |\n", commas(summary.failed)));
    out.push_str(&format!("| Cancelled | {} |\n", commas(summary.cancelled)));
    out.push_str(&format!(
        "| Corrected (heuristic) | {} ({}) |\n",
        commas(summary.corrected),
        pct(summary.correction_rate)
    ));
    out.push_str(&format!(
        "| Tokens in / out / cached | {} / {} / {} |\n",
        commas(summary.input_tokens),
        commas(summary.output_tokens),
        commas(summary.cached_tokens)
    ));
    out.push_str(&format!(
        "| Tokens per run / verified | {} / {} |\n",
        commas(summary.tokens_per_run.round() as u64),
        commas(summary.tokens_per_verified.round() as u64)
    ));
    out.push_str(&format!("| Avg turns / run | {:.1} |\n", summary.avg_turns));
    out.push_str(&format!(
        "| Tool calls / failures | {} / {} ({}) |\n",
        commas(summary.tool_calls),
        commas(summary.tool_failures),
        pct(summary.tool_failure_rate)
    ));
    out.push_str(&format!(
        "| Vanta index passes | {} |\n\n",
        commas(summary.vanta_indexes)
    ));

    if !tools.is_empty() {
        out.push_str("## Tools\n\n| Tool | Calls | Fail | p50 | p95 | Top error |\n|---|---:|---:|---:|---:|---|\n");
        for tool in tools.iter().take(20) {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                tool.name,
                commas(tool.calls),
                pct(tool.failure_rate),
                human_duration(tool.p50_ms),
                human_duration(tool.p95_ms),
                tool.top_error.clone().unwrap_or_else(|| "-".to_string())
            ));
        }
        out.push('\n');
    }

    if !errors.is_empty() {
        out.push_str("## Errors\n\n| Class | Source | Count | Last |\n|---|---|---:|---|\n");
        for error in errors.iter().take(20) {
            out.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                error.kind,
                error.source,
                commas(error.count),
                format_ms(error.last_ms)
            ));
        }
        out.push('\n');
    }

    if !daily.is_empty() {
        out.push_str("## Tokens by day\n\n| Day | Runs | Verified | Input | Output | Cached |\n|---|---:|---:|---:|---:|---:|\n");
        for day in daily {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} |\n",
                day.day,
                day.runs,
                day.verified,
                commas(day.input_tokens),
                commas(day.output_tokens),
                commas(day.cached_tokens)
            ));
        }
        out.push('\n');
    }

    if !runs.is_empty() {
        out.push_str("## Runs\n\n| When | Outcome | Turns | Tools | In/Out | Duration | Corrected | Model |\n|---|---|---:|---:|---|---:|---|---|\n");
        for row in runs.iter().take(60) {
            out.push_str(&format!(
                "| {} | {} | {} | {} | {}/{} | {} | {} | {} |\n",
                format_ms(row.ts_ms),
                row.outcome,
                row.turns,
                row.tool_calls,
                compact(row.input_tokens),
                compact(row.output_tokens),
                human_duration(row.duration_ms),
                if row.corrected { "yes" } else { "-" },
                row.model
            ));
        }
        out.push('\n');
    }

    out.push_str("## What this report does not contain\n\n");
    out.push_str(
        "No prompt text, messages, file contents, paths, tool arguments or tool output. \
         Project/thread/session/run ids are salted hashes. `Corrected` is a heuristic: \
         the next prompt in the same thread matched a weighted correction lexicon.\n",
    );
    out
}

// -- demo ---------------------------------------------------------------------

fn seed_demo(store: &Store) -> Result<(), String> {
    let now = now_ms();
    let project = "C:/demo/haru";
    let thread = "demo-thread";
    for (offset, corrective, outcome, verified_run) in [
        (3_600_000i64, false, "verified", true),
        (1_800_000, true, "done", false),
        (900_000, false, "error", false),
    ] {
        let run_id = format!("demo-run-{offset}");
        let mut start = Event::new(haru_telemetry::RUN_START)
            .run(run_id.clone())
            .thread(thread)
            .session(run_id.clone())
            .project(project)
            .model("demo-model")
            .provider("demo-provider")
            .detail(serde_json::json!({
                "intent": "execute",
                "mode": "build",
                "corrective": corrective,
                "bucket": "m",
            }));
        start.ts_ms = now - offset;
        store.record(&start)?;
        store.record(
            &Event::new(TOOL_CALL)
                .name("read_file")
                .status("ok")
                .duration_ms(24)
                .run(run_id.clone())
                .thread(thread)
                .project(project),
        )?;
        let mut tool = Event::new(TOOL_CALL)
            .name(if verified_run {
                "run_command"
            } else {
                "vanta.graph_notes"
            })
            .status(if verified_run { "ok" } else { "error" })
            .duration_ms(if verified_run { 900 } else { 12 })
            .run(run_id.clone())
            .thread(thread)
            .project(project);
        if !verified_run {
            tool = tool.error_kind("tool_error");
        }
        store.record(&tool)?;
        let mut end = Event::new(haru_telemetry::RUN_END)
            .run(run_id)
            .thread(thread)
            .project(project)
            .status(outcome)
            .duration_ms(12_000)
            .tokens(18_000, 1_400, 6_000)
            .run_counts(6, 14);
        end.ts_ms = now - offset + 11_000;
        store.record(&end)?;
    }
    let mut index = Event::new(haru_telemetry::VANTA_INDEX)
        .project(project)
        .status("ok")
        .duration_ms(740)
        .detail(serde_json::json!({ "files": 320, "symbols": 4_812, "edges": 9_120 }));
    index.ts_ms = now - 60_000;
    store.record(&index)?;
    Ok(())
}

// -- small formatting ---------------------------------------------------------

fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg == flag)
}

fn opt(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

fn commas(value: u64) -> String {
    let raw = value.to_string();
    let mut out = String::with_capacity(raw.len() + raw.len() / 3);
    for (index, ch) in raw.chars().enumerate() {
        if index > 0 && (raw.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn compact(value: i64) -> String {
    let value = value.max(0) as u64;
    if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if value >= 1_000 {
        format!("{:.1}k", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}

fn pct(rate: f64) -> String {
    if rate.is_finite() {
        format!("{:.1}%", rate * 100.0)
    } else {
        "-".to_string()
    }
}

fn human_duration(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    let seconds = ms / 1_000;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    let rest = seconds % 60;
    if minutes < 60 {
        return format!("{minutes}m {rest}s");
    }
    format!("{}h {}m", minutes / 60, minutes % 60)
}

fn stamp(ts_ms: i64) -> String {
    let days = ts_ms.div_euclid(86_400_000);
    let rem = ts_ms.rem_euclid(86_400_000);
    let date = day_key(days * 86_400_000);
    format!(
        "{}-{:02}{:02}",
        date,
        rem / 3_600_000,
        (rem % 3_600_000) / 60_000
    )
}
