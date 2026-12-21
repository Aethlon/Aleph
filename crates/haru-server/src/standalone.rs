//! Standalone ephemeral execution (`run`) and cloud runner (`runner`) modes
//! for `haru-server`.
//!
//! Unlike `serve`, neither mode binds an HTTP listener or requires
//! `HARU_API_TOKEN` / a desktop daemon: a CI job, ephemeral container, or
//! `vanta-origin` autoscaled runner invokes the binary for a single short-lived
//! task (or polls `/api/v1/runner/jobs/claim` with `--once`) and exits as soon
//! as the task completes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use haru_config::GlobalConfig;
use haru_host::Access;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::agent;
use crate::checkpoint;
use crate::gitcmd;
use crate::host::{LocalHost, TaskSink};
use crate::{
    build_artifact, lock_tasks, now_ms, Config, CreateTask, TaskRecord, TaskStore, TaskView,
};

pub const STANDALONE_HELP: &str = "\
haru-server - headless HARU PR, bug-hunt, and edit agent

USAGE
  haru-server serve                    Start authenticated HTTP + SSE daemon (default)
  haru-server run [OPTIONS] [GOAL]     Run one ephemeral task without starting a daemon
  haru-server runner [OPTIONS]         Poll vanta-origin runner queue (supports --once)
  haru-server help | version

RUN OPTIONS
  --kind <pr|bug|edit>       Task mode (default: pr)
  --goal <text>              Task prompt (or pass --goal-file / HARU_TASK_GOAL)
  --goal-file <path>         Read task prompt from a file
  --dir <path>               Local repository directory (default: current directory)
  --repo-url <url>           Clone remote repository into a temporary checkout
  --ref <branch-or-sha>      Branch, tag, or commit to checkout after clone
  --checkout-token <tok>     Git HTTP token (default: ORIGIN_CHECKOUT_TOKEN / GITHUB_TOKEN)
  --apply                    Allow edits (for bug/edit; pr stays read-only unless --apply)
  --verify <cmd>             Verification command after completion (exit non-zero fails)
  --max-turns <n>            Max agent turns (default: 40)
  --timeout-ms <ms>          Task wall-clock budget in milliseconds
  --model <id>               Override provider model (default: env or ~/.haru/cli.toml)
  --endpoint <url>           Override OpenAI-compatible base URL
  --api-key <key>            Override provider API key
  --data-dir <path>          Checkpoints / scratch dir (default: temp dir)
  --out-dir <path>           Markdown artifact dir (default: temp dir or HARU_OUT_DIR)
  --artifact-out <path>      Write final Markdown report to this exact path
  --diff-out <path>          Write unified git checkpoint diff to this exact path
  --json                     Print machine-readable JSON result to stdout

RUNNER OPTIONS (vanta-origin cloud worker)
  --url <origin_url>         Origin coordinator URL (or ORIGIN_URL)
  --token <vor_...>          Runner bearer token (or ORIGIN_TOKEN)
  --once                     Exit after finishing one claimed job (ephemeral container)
  --idle-exit-secs <secs>    With --once, stop waiting for a job after N seconds
  --poll-secs <secs>         Poll interval when idle (default: 3)
  --kind <pr|bug|edit>       Default task kind for AI jobs (default: pr)
  --apply                    Allow file edits for claimed AI jobs
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Help,
    Version,
    Serve,
    Run(Box<RunOptions>),
    Runner(RunnerOptions),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunOptions {
    pub kind: String,
    pub goal: Option<String>,
    pub goal_file: Option<PathBuf>,
    pub dir: Option<PathBuf>,
    pub repo_url: Option<String>,
    pub git_ref: Option<String>,
    pub checkout_token: Option<String>,
    pub apply: bool,
    pub verify_command: Option<String>,
    pub max_turns: Option<u32>,
    pub timeout_ms: Option<u64>,
    pub model: Option<String>,
    pub endpoint: Option<String>,
    pub api_key: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub out_dir: Option<PathBuf>,
    pub artifact_out: Option<PathBuf>,
    pub diff_out: Option<PathBuf>,
    pub json: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunnerOptions {
    pub url: String,
    pub token: String,
    pub once: bool,
    pub poll_secs: u64,
    pub idle_exit_secs: Option<u64>,
    pub work_root: Option<PathBuf>,
    pub kind: String,
    pub apply: bool,
    pub model: Option<String>,
    pub endpoint: Option<String>,
    pub api_key: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct StandaloneResult {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub dir: String,
    pub summary: String,
    pub answer: String,
    pub turns: u32,
    pub tool_calls: u32,
    pub files_changed: u32,
    pub insertions: u32,
    pub deletions: u32,
    pub untracked_files: u32,
    pub artifact_path: PathBuf,
    pub diff_path: Option<PathBuf>,
    pub error: Option<String>,
    pub verification: Option<agent::Verification>,
    pub exit_code: i32,
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn env_truthy(name: &str) -> bool {
    matches!(
        non_empty_env(name).as_deref(),
        Some("1" | "true" | "TRUE" | "yes" | "YES")
    )
}

pub fn parse_cli(args: &[String]) -> Result<CliAction, String> {
    if args
        .first()
        .is_some_and(|a| matches!(a.as_str(), "help" | "--help" | "-h"))
        || args.iter().any(|a| matches!(a.as_str(), "--help" | "-h"))
    {
        return Ok(CliAction::Help);
    }
    if args
        .first()
        .is_some_and(|a| matches!(a.as_str(), "version" | "--version" | "-V"))
    {
        return Ok(CliAction::Version);
    }

    let first = args.first().map(String::as_str);
    if first == Some("serve") {
        return Ok(CliAction::Serve);
    }
    if first == Some("runner") {
        return parse_runner_args(&args[1..]).map(CliAction::Runner);
    }
    if first == Some("run") {
        return parse_run_args(&args[1..]).map(|o| CliAction::Run(Box::new(o)));
    }
    if args.iter().any(|a| a == "--once") {
        return parse_run_args(args).map(|o| CliAction::Run(Box::new(o)));
    }
    // Zero-arg invocation: auto-enter one-shot mode when configured cleanly as an
    // ephemeral task without HARU_API_TOKEN (cloud Job / container invocation).
    if args.is_empty() {
        let has_server_token = non_empty_env("HARU_API_TOKEN").is_some();
        if !has_server_token
            && (non_empty_env("HARU_TASK_GOAL").is_some() || env_truthy("HARU_STANDALONE"))
        {
            return parse_run_args(&[]).map(|o| CliAction::Run(Box::new(o)));
        }
        if !has_server_token
            && non_empty_env("ORIGIN_TOKEN").is_some()
            && non_empty_env("ORIGIN_URL").is_some()
        {
            return parse_runner_args(&[]).map(CliAction::Runner);
        }
        return Ok(CliAction::Serve);
    }
    // Flags passed directly without subcommand (e.g. `haru-server --kind pr --goal "..."`)
    if first.is_some_and(|f| f.starts_with('-')) {
        return parse_run_args(args).map(|o| CliAction::Run(Box::new(o)));
    }
    Err(format!(
        "unknown command '{}'. Run `haru-server --help` for usage.",
        first.unwrap_or("")
    ))
}

fn next_val(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn parse_run_args(args: &[String]) -> Result<RunOptions, String> {
    let mut opts = RunOptions {
        kind: non_empty_env("HARU_TASK_KIND").unwrap_or_else(|| "pr".to_string()),
        goal: non_empty_env("HARU_TASK_GOAL"),
        goal_file: non_empty_env("HARU_TASK_GOAL_FILE").map(PathBuf::from),
        dir: non_empty_env("HARU_PROJECT_DIR").map(PathBuf::from),
        repo_url: non_empty_env("HARU_REPO_URL").or_else(|| non_empty_env("ORIGIN_REPO_URL")),
        git_ref: non_empty_env("HARU_REPO_REF").or_else(|| non_empty_env("ORIGIN_BRANCH")),
        checkout_token: non_empty_env("HARU_CHECKOUT_TOKEN")
            .or_else(|| non_empty_env("ORIGIN_CHECKOUT_TOKEN"))
            .or_else(|| non_empty_env("GITHUB_TOKEN")),
        apply: env_truthy("HARU_TASK_APPLY"),
        verify_command: non_empty_env("HARU_VERIFY_CMD"),
        max_turns: non_empty_env("HARU_MAX_TURNS").and_then(|v| v.parse().ok()),
        timeout_ms: non_empty_env("HARU_TIMEOUT_MS").and_then(|v| v.parse().ok()),
        model: non_empty_env("HARU_PROVIDER_MODEL"),
        endpoint: non_empty_env("HARU_PROVIDER_ENDPOINT"),
        api_key: non_empty_env("HARU_PROVIDER_KEY").or_else(|| non_empty_env("OPENAI_API_KEY")),
        data_dir: non_empty_env("HARU_DATA_DIR").map(PathBuf::from),
        out_dir: non_empty_env("HARU_OUT_DIR").map(PathBuf::from),
        artifact_out: non_empty_env("HARU_ARTIFACT_OUT").map(PathBuf::from),
        diff_out: non_empty_env("HARU_DIFF_OUT").map(PathBuf::from),
        json: env_truthy("HARU_JSON"),
    };

    let mut positional = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--once" | "--standalone" => {}
            "--kind" => opts.kind = next_val(args, &mut i, arg)?,
            "--goal" | "--prompt" | "-p" => opts.goal = Some(next_val(args, &mut i, arg)?),
            "--goal-file" => opts.goal_file = Some(PathBuf::from(next_val(args, &mut i, arg)?)),
            "--dir" => opts.dir = Some(PathBuf::from(next_val(args, &mut i, arg)?)),
            "--repo-url" => opts.repo_url = Some(next_val(args, &mut i, arg)?),
            "--ref" | "--branch" => opts.git_ref = Some(next_val(args, &mut i, arg)?),
            "--checkout-token" => opts.checkout_token = Some(next_val(args, &mut i, arg)?),
            "--apply" => opts.apply = true,
            "--verify" => opts.verify_command = Some(next_val(args, &mut i, arg)?),
            "--max-turns" => {
                opts.max_turns = Some(
                    next_val(args, &mut i, arg)?
                        .parse()
                        .map_err(|_| "--max-turns must be an integer".to_string())?,
                );
            }
            "--timeout-ms" => {
                opts.timeout_ms = Some(
                    next_val(args, &mut i, arg)?
                        .parse()
                        .map_err(|_| "--timeout-ms must be an integer".to_string())?,
                );
            }
            "--model" => opts.model = Some(next_val(args, &mut i, arg)?),
            "--endpoint" => opts.endpoint = Some(next_val(args, &mut i, arg)?),
            "--api-key" => opts.api_key = Some(next_val(args, &mut i, arg)?),
            "--data-dir" => opts.data_dir = Some(PathBuf::from(next_val(args, &mut i, arg)?)),
            "--out-dir" => opts.out_dir = Some(PathBuf::from(next_val(args, &mut i, arg)?)),
            "--artifact-out" => {
                opts.artifact_out = Some(PathBuf::from(next_val(args, &mut i, arg)?));
            }
            "--diff-out" => opts.diff_out = Some(PathBuf::from(next_val(args, &mut i, arg)?)),
            "--json" => opts.json = true,
            other if other.starts_with('-') => {
                return Err(format!("unknown run option '{other}'"));
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }

    if opts.goal.is_none() && !positional.is_empty() {
        opts.goal = Some(positional.join(" "));
    }
    Ok(opts)
}

fn parse_runner_args(args: &[String]) -> Result<RunnerOptions, String> {
    let mut opts = RunnerOptions {
        url: non_empty_env("ORIGIN_URL").unwrap_or_default(),
        token: non_empty_env("ORIGIN_TOKEN").unwrap_or_default(),
        once: env_truthy("HARU_RUNNER_ONCE"),
        poll_secs: non_empty_env("HARU_RUNNER_POLL_SECS")
            .and_then(|v| v.parse().ok())
            .unwrap_or(3),
        idle_exit_secs: non_empty_env("HARU_RUNNER_IDLE_EXIT_SECS").and_then(|v| v.parse().ok()),
        work_root: non_empty_env("HARU_RUNNER_WORK_ROOT").map(PathBuf::from),
        kind: non_empty_env("HARU_TASK_KIND").unwrap_or_else(|| "pr".to_string()),
        apply: env_truthy("HARU_TASK_APPLY"),
        model: non_empty_env("HARU_PROVIDER_MODEL"),
        endpoint: non_empty_env("HARU_PROVIDER_ENDPOINT"),
        api_key: non_empty_env("HARU_PROVIDER_KEY").or_else(|| non_empty_env("OPENAI_API_KEY")),
    };

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--url" => opts.url = next_val(args, &mut i, arg)?,
            "--token" => opts.token = next_val(args, &mut i, arg)?,
            "--once" => opts.once = true,
            "--poll-secs" => {
                opts.poll_secs = next_val(args, &mut i, arg)?
                    .parse()
                    .map_err(|_| "--poll-secs must be an integer".to_string())?;
            }
            "--idle-exit-secs" => {
                opts.idle_exit_secs = Some(
                    next_val(args, &mut i, arg)?
                        .parse()
                        .map_err(|_| "--idle-exit-secs must be an integer".to_string())?,
                );
            }
            "--work-root" => opts.work_root = Some(PathBuf::from(next_val(args, &mut i, arg)?)),
            "--kind" => opts.kind = next_val(args, &mut i, arg)?,
            "--apply" => opts.apply = true,
            "--model" => opts.model = Some(next_val(args, &mut i, arg)?),
            "--endpoint" => opts.endpoint = Some(next_val(args, &mut i, arg)?),
            "--api-key" => opts.api_key = Some(next_val(args, &mut i, arg)?),
            other => return Err(format!("unknown runner option '{other}'")),
        }
        i += 1;
    }
    if opts.url.trim().is_empty() {
        return Err("runner needs --url <origin_url> or ORIGIN_URL".to_string());
    }
    if opts.token.trim().is_empty() {
        return Err("runner needs --token <vor_...> or ORIGIN_TOKEN".to_string());
    }
    Ok(opts)
}

pub fn resolve_provider_config(
    endpoint_override: Option<&str>,
    api_key_override: Option<&str>,
    model_override: Option<&str>,
    data_dir: PathBuf,
    out_dir: PathBuf,
) -> Result<Config, String> {
    let cli_cfg = GlobalConfig::load().ok();

    let endpoint = endpoint_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| non_empty_env("HARU_PROVIDER_ENDPOINT"))
        .or_else(|| {
            cli_cfg
                .as_ref()
                .map(|c| c.provider.endpoint.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "https://api.openai.com/v1".to_string());

    let api_key = api_key_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| non_empty_env("HARU_PROVIDER_KEY"))
        .or_else(|| non_empty_env("OPENAI_API_KEY"))
        .or_else(|| cli_cfg.as_ref().and_then(|c| c.resolved_api_key()))
        .ok_or_else(|| {
            "provider API key missing: set HARU_PROVIDER_KEY, OPENAI_API_KEY, --api-key, or configure ~/.haru/cli.toml with `haru connect`"
                .to_string()
        })?;

    let model = model_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| non_empty_env("HARU_PROVIDER_MODEL"))
        .or_else(|| {
            cli_cfg
                .as_ref()
                .map(|c| c.provider.model.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "gpt-4o-mini".to_string());

    let gateway = haru_gateway::ModelCatalog::single(haru_gateway::ModelSpec {
        id: model.clone(),
        provider: "custom".to_string(),
        model: model.clone(),
        endpoint,
        api_key_env: None,
        tier: haru_gateway::ModelTier::Fast,
        capabilities: vec![
            haru_gateway::Capability::Chat,
            haru_gateway::Capability::Tools,
            haru_gateway::Capability::Coding,
        ],
        context_window: 128_000,
        input_cost_per_mtok: 0.0,
        output_cost_per_mtok: 0.0,
    });

    let models = std::sync::Arc::new(crate::models::ModelRegistry::new(gateway, &data_dir));
    let profile = std::sync::Arc::new(crate::profile::ProfileStore::new(&data_dir));
    let prod = crate::production::ProdSettings::standalone_default();
    let provider_timeout_secs = prod.provider_timeout_secs;

    Ok(Config {
        token: String::new(),
        admin_token: None,
        api_key,
        model,
        models,
        profile,
        data_dir,
        out_dir,
        prod,
        http_client: crate::production::http_client(provider_timeout_secs),
    })
}

/// Encode git `Authorization: Basic ...` header cleanly so checkout tokens are
/// never embedded into `.git/config` URLs.
pub fn encode_git_basic_header(token: &str) -> String {
    let raw = format!("x-access-token:{token}");
    let b64 = base64_encode(raw.as_bytes());
    format!("http.extraHeader=Authorization: Basic {b64}")
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

struct WorkspaceGuard {
    path: PathBuf,
    cleanup: bool,
}

impl Drop for WorkspaceGuard {
    fn drop(&mut self) {
        if self.cleanup {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

async fn prepare_workspace(
    dir: Option<&Path>,
    repo_url: Option<&str>,
    git_ref: Option<&str>,
    checkout_token: Option<&str>,
    work_root: Option<&Path>,
) -> Result<WorkspaceGuard, String> {
    if let Some(url) = repo_url.map(str::trim).filter(|u| !u.is_empty()) {
        let base = work_root
            .map(Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir);
        let dest = base.join(format!("haru-checkout-{}", Uuid::new_v4().simple()));
        tokio::fs::create_dir_all(&dest)
            .await
            .map_err(|e| format!("create checkout dir {}: {e}", dest.display()))?;

        let mut clone = tokio::process::Command::new("git");
        clone
            .arg("-c")
            .arg("safe.directory=*")
            .env("GIT_TERMINAL_PROMPT", "0");
        if let Some(tok) = checkout_token.map(str::trim).filter(|t| !t.is_empty()) {
            clone.arg("-c").arg(encode_git_basic_header(tok));
        }
        clone.args(["clone", "--depth", "20"]);
        clone.arg(url).arg(&dest);
        let out = clone
            .output()
            .await
            .map_err(|e| format!("git clone failed: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("git clone {url} failed: {}", err.trim()));
        }
        if let Some(target_ref) = git_ref.map(str::trim).filter(|r| !r.is_empty()) {
            let mut co = gitcmd::tokio_git(&dest);
            co.args(["checkout", target_ref]);
            let co_out = co
                .output()
                .await
                .map_err(|e| format!("git checkout: {e}"))?;
            if !co_out.status.success() {
                let mut fetch = gitcmd::tokio_git(&dest);
                if let Some(tok) = checkout_token.map(str::trim).filter(|t| !t.is_empty()) {
                    fetch.arg("-c").arg(encode_git_basic_header(tok));
                }
                fetch.args(["fetch", "--depth", "20", "origin", target_ref]);
                let _ = fetch.output().await;
                let retry = gitcmd::tokio_git(&dest)
                    .args(["checkout", "FETCH_HEAD"])
                    .output()
                    .await
                    .map_err(|e| format!("git checkout FETCH_HEAD: {e}"))?;
                if !retry.status.success() {
                    let stderr = String::from_utf8_lossy(&retry.stderr);
                    return Err(format!(
                        "git checkout {target_ref} failed: {}",
                        stderr.trim()
                    ));
                }
            }
        }
        return Ok(WorkspaceGuard {
            path: dest,
            cleanup: true,
        });
    }

    let chosen = dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let abs = std::path::absolute(&chosen).unwrap_or(chosen);
    if !abs.is_dir() {
        return Err(format!("workspace directory not found: {}", abs.display()));
    }
    Ok(WorkspaceGuard {
        path: abs,
        cleanup: false,
    })
}

pub async fn execute_single(
    opts: RunOptions,
    quiet_events: bool,
) -> Result<StandaloneResult, String> {
    let goal = match (opts.goal.clone(), opts.goal_file.as_ref()) {
        (Some(g), _) if !g.trim().is_empty() => g,
        (_, Some(path)) => tokio::fs::read_to_string(path)
            .await
            .map_err(|e| format!("read --goal-file {}: {e}", path.display()))?,
        _ => {
            if opts.kind == "pr" {
                "Review the latest repository diff for bugs, regressions, security issues, and missing tests.".to_string()
            } else {
                return Err(
                    "a goal is required: pass --goal \"...\", positional text, or --goal-file"
                        .to_string(),
                );
            }
        }
    };

    let run_id = Uuid::new_v4().to_string();
    let scratch_root = std::env::temp_dir().join(format!("haru-standalone-{run_id}"));
    let data_dir = opts
        .data_dir
        .clone()
        .unwrap_or_else(|| scratch_root.join("data"));
    let out_dir = opts
        .out_dir
        .clone()
        .unwrap_or_else(|| scratch_root.join("out"));
    tokio::fs::create_dir_all(&data_dir)
        .await
        .map_err(|e| format!("create data dir {}: {e}", data_dir.display()))?;
    tokio::fs::create_dir_all(&out_dir)
        .await
        .map_err(|e| format!("create out dir {}: {e}", out_dir.display()))?;

    let ws = prepare_workspace(
        opts.dir.as_deref(),
        opts.repo_url.as_deref(),
        opts.git_ref.as_deref(),
        opts.checkout_token.as_deref(),
        None,
    )
    .await?;

    let config = resolve_provider_config(
        opts.endpoint.as_deref(),
        opts.api_key.as_deref(),
        opts.model.as_deref(),
        data_dir.clone(),
        out_dir.clone(),
    )?;

    let request = CreateTask {
        kind: opts.kind.clone(),
        goal: goal.clone(),
        dir: crate::display_path(&ws.path),
        apply: opts.apply,
        max_turns: opts.max_turns,
        timeout_ms: opts.timeout_ms,
        model: opts.model.clone(),
        verify_command: opts.verify_command.clone(),
        idempotency_key: None,
    };

    let access = if request.apply && request.kind != "pr" {
        Access::ReadWrite
    } else {
        Access::ReadOnly
    };
    let (tx, mut rx) = broadcast::channel(256);
    let cancel = Arc::new(AtomicBool::new(false));
    let tasks: TaskStore = Arc::new(Mutex::new(HashMap::new()));
    let view = TaskView {
        id: run_id.clone(),
        kind: request.kind.clone(),
        status: "running".to_string(),
        goal: request.goal.clone(),
        dir: request.dir.clone(),
        created_at_ms: now_ms(),
        summary: None,
        error: None,
        artifact: None,
        turns: 0,
        tool_calls: 0,
        checkpoint: None,
        checkpoint_short: None,
        files_changed: 0,
        insertions: 0,
        deletions: 0,
        untracked_files: 0,
        verification: None,
    };
    lock_tasks(&tasks).insert(
        run_id.clone(),
        TaskRecord {
            view,
            events: Vec::new().into(),
            event_cap: config.prod.max_events_per_task,
            tx,
            cancel: cancel.clone(),
        },
    );

    let log_task = (!quiet_events).then(|| {
        tokio::spawn(async move {
            while let Ok(ev) = rx.recv().await {
                eprintln!("[haru:{}] {}", ev.kind, ev.message);
            }
        })
    });

    let host = LocalHost::new(
        ws.path.clone(),
        data_dir,
        access,
        std::sync::Arc::new(TaskSink {
            tasks: tasks.clone(),
            task_id: run_id.clone(),
        }),
        cancel,
    );
    let outcome = agent::run(&config, &request, &host, &tasks, &run_id).await?;
    if let Some(handle) = log_task {
        drop(tasks);
        let _ = tokio::time::timeout(Duration::from_millis(200), handle).await;
    }

    let stat = outcome
        .checkpoint
        .as_ref()
        .map(|cp| checkpoint::diff_stat(&ws.path, &cp.commit))
        .unwrap_or_default();
    let report = build_artifact(&run_id, &request, &outcome, &stat);
    let default_artifact = out_dir.join(format!("{run_id}.md"));
    tokio::fs::write(&default_artifact, report.as_bytes())
        .await
        .map_err(|e| format!("write artifact: {e}"))?;

    let artifact_path = if let Some(explicit) = &opts.artifact_out {
        if let Some(parent) = explicit.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        tokio::fs::write(explicit, report.as_bytes())
            .await
            .map_err(|e| format!("write --artifact-out {}: {e}", explicit.display()))?;
        explicit.clone()
    } else {
        default_artifact
    };

    let diff_path = if let (Some(out_diff), Some(cp)) = (&opts.diff_out, &outcome.checkpoint) {
        let reference = format!("refs/haru/checkpoints/{}", cp.id);
        let diff = checkpoint::diff_text(&ws.path, &reference)?;
        if let Some(parent) = out_diff.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        tokio::fs::write(out_diff, diff.as_bytes())
            .await
            .map_err(|e| format!("write --diff-out {}: {e}", out_diff.display()))?;
        Some(out_diff.clone())
    } else {
        None
    };

    let verification_failed = outcome
        .verification
        .as_ref()
        .map(|v| !v.passed)
        .unwrap_or(false);
    let (status, error, exit_code) = if outcome.cancelled {
        ("cancelled".to_string(), Some("cancelled".to_string()), 2)
    } else if verification_failed {
        let v = outcome.verification.as_ref().expect("checked");
        (
            "failed".to_string(),
            Some(format!(
                "verification failed (exit {}): {}",
                v.exit_code, v.command
            )),
            1,
        )
    } else {
        ("completed".to_string(), None, 0)
    };

    Ok(StandaloneResult {
        id: run_id,
        kind: request.kind,
        status,
        dir: request.dir,
        summary: outcome.answer.chars().take(600).collect(),
        answer: outcome.answer,
        turns: outcome.turns,
        tool_calls: outcome.tool_calls,
        files_changed: stat.files_changed,
        insertions: stat.insertions,
        deletions: stat.deletions,
        untracked_files: stat.untracked_files,
        artifact_path,
        diff_path,
        error,
        verification: outcome.verification,
        exit_code,
    })
}

pub async fn run_cli_mode(opts: RunOptions) -> i32 {
    let json_mode = opts.json;
    match execute_single(opts, false).await {
        Ok(res) => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                println!("{}", res.answer.trim());
                if res.files_changed > 0 || res.untracked_files > 0 {
                    eprintln!(
                        "[haru] changes: {} file(s), +{} -{}, {} untracked · report: {}",
                        res.files_changed,
                        res.insertions,
                        res.deletions,
                        res.untracked_files,
                        res.artifact_path.display()
                    );
                } else {
                    eprintln!("[haru] report: {}", res.artifact_path.display());
                }
            }
            res.exit_code
        }
        Err(err) => {
            if json_mode {
                println!("{}", json!({ "status": "failed", "error": err }));
            } else {
                eprintln!("haru-server error: {err}");
            }
            1
        }
    }
}

/// Parse a `vanta-origin` claimed job object into either an AI agent task or a
/// raw shell workflow command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimedJobAction {
    Agent(Box<RunOptions>),
    Shell { command: String },
}

pub fn extract_claimed_job_spec(
    origin_url: &str,
    runner_opts: &RunnerOptions,
    job: &Value,
) -> Result<
    (
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
        ClaimedJobAction,
    ),
    String,
> {
    let job_id = job
        .get("id")
        .and_then(Value::as_i64)
        .ok_or_else(|| "claimed job missing numeric id".to_string())?;
    let checkout_token = job
        .get("checkout_token")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| non_empty_env("ORIGIN_CHECKOUT_TOKEN"));
    let repo_url = job
        .get("clone_url")
        .or_else(|| job.get("repo_url"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            job.get("repo_full_name")
                .and_then(Value::as_str)
                .map(|full| format!("{}/{full}.git", origin_url.trim_end_matches('/')))
        });
    let git_ref = job
        .get("commit_oid")
        .or_else(|| job.get("ref"))
        .or_else(|| job.get("branch"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let command = job
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let explicit_goal = job
        .get("goal")
        .or_else(|| job.get("prompt"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let action = if let Some(goal) = explicit_goal {
        ClaimedJobAction::Agent(Box::new(RunOptions {
            kind: job
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or(&runner_opts.kind)
                .to_string(),
            goal: Some(goal.to_string()),
            repo_url: repo_url.clone(),
            git_ref: git_ref.clone(),
            checkout_token: checkout_token.clone(),
            apply: job
                .get("apply")
                .and_then(Value::as_bool)
                .unwrap_or(runner_opts.apply),
            verify_command: job
                .get("verify_command")
                .and_then(Value::as_str)
                .map(str::to_string),
            model: job
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| runner_opts.model.clone()),
            endpoint: runner_opts.endpoint.clone(),
            api_key: runner_opts.api_key.clone(),
            ..RunOptions::default()
        }))
    } else if !command.is_empty() {
        ClaimedJobAction::Shell {
            command: command.to_string(),
        }
    } else {
        ClaimedJobAction::Agent(Box::new(RunOptions {
            kind: runner_opts.kind.clone(),
            goal: Some(
                "Review the latest repository changes, tests, and build health.".to_string(),
            ),
            repo_url: repo_url.clone(),
            git_ref: git_ref.clone(),
            checkout_token: checkout_token.clone(),
            apply: runner_opts.apply,
            model: runner_opts.model.clone(),
            endpoint: runner_opts.endpoint.clone(),
            api_key: runner_opts.api_key.clone(),
            ..RunOptions::default()
        }))
    };

    Ok((job_id, repo_url, git_ref, checkout_token, action))
}

async fn run_origin_job(origin_url: &str, opts: &RunnerOptions, job: &Value) -> (i64, String) {
    let (job_id, repo_url, git_ref, checkout_token, action) =
        match extract_claimed_job_spec(origin_url, opts, job) {
            Ok(parsed) => parsed,
            Err(err) => return (1, format!("invalid claimed job payload: {err}")),
        };
    let _ = job_id;
    match action {
        ClaimedJobAction::Agent(mut run_opts) => {
            if run_opts.repo_url.is_none() {
                run_opts.repo_url = repo_url;
            }
            if run_opts.git_ref.is_none() {
                run_opts.git_ref = git_ref;
            }
            if run_opts.checkout_token.is_none() {
                run_opts.checkout_token = checkout_token;
            }
            match execute_single(*run_opts, false).await {
                Ok(res) => {
                    let report = tokio::fs::read_to_string(&res.artifact_path)
                        .await
                        .unwrap_or_else(|_| res.answer.clone());
                    (res.exit_code as i64, report)
                }
                Err(err) => (1, format!("haru agent error: {err}")),
            }
        }
        ClaimedJobAction::Shell { command } => {
            let ws = match prepare_workspace(
                None,
                repo_url.as_deref(),
                git_ref.as_deref(),
                checkout_token.as_deref(),
                opts.work_root.as_deref(),
            )
            .await
            {
                Ok(ws) => ws,
                Err(err) => return (1, format!("workspace preparation failed: {err}")),
            };
            #[cfg(windows)]
            let mut proc = {
                let mut c = tokio::process::Command::new("cmd");
                c.args(["/C", &command]);
                c
            };
            #[cfg(not(windows))]
            let mut proc = {
                let mut c = tokio::process::Command::new("sh");
                c.args(["-lc", &command]);
                c
            };
            proc.current_dir(&ws.path)
                .env_remove("ORIGIN_TOKEN")
                .env_remove("ORIGIN_CHECKOUT_TOKEN")
                .env_remove("HARU_CHECKOUT_TOKEN");
            match proc.output().await {
                Ok(out) => {
                    let mut log = String::from_utf8_lossy(&out.stdout).to_string();
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    if !stderr.is_empty() {
                        if !log.is_empty() && !log.ends_with('\n') {
                            log.push('\n');
                        }
                        log.push_str(&stderr);
                    }
                    let exit_code = out.status.code().unwrap_or(1) as i64;
                    let bounded: String = log.chars().take(240 * 1024).collect();
                    (exit_code, bounded)
                }
                Err(err) => (1, format!("command launch error: {err}")),
            }
        }
    }
}

pub async fn run_runner_mode(opts: RunnerOptions) -> i32 {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("haru-server runner http init failed: {e}");
            return 1;
        }
    };
    let base = opts.url.trim_end_matches('/').to_string();
    let started = Instant::now();
    let poll = Duration::from_secs(opts.poll_secs.max(1));

    loop {
        let hb_url = format!("{base}/api/v1/runner/heartbeat");
        if let Err(err) = client.post(&hb_url).bearer_auth(&opts.token).send().await {
            tracing::warn!(%err, "origin runner heartbeat failed");
        }

        let claim_url = format!("{base}/api/v1/runner/jobs/claim");
        let resp = match client
            .post(&claim_url)
            .bearer_auth(&opts.token)
            .send()
            .await
        {
            Ok(r) => r,
            Err(err) => {
                tracing::warn!(%err, "origin runner claim request failed");
                if opts.once
                    && opts
                        .idle_exit_secs
                        .is_some_and(|max_s| started.elapsed().as_secs() >= max_s)
                {
                    return 0;
                }
                tokio::time::sleep(poll).await;
                continue;
            }
        };
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            tracing::warn!(%status, %body, "origin runner claim rejected");
            if opts.once && status.as_u16() == 401 {
                return 1;
            }
            tokio::time::sleep(poll).await;
            continue;
        }

        let value: Value = resp.json().await.unwrap_or_else(|_| json!({ "job": null }));
        let Some(job) = value.get("job").filter(|j| !j.is_null()) else {
            if opts.once {
                let expired = opts
                    .idle_exit_secs
                    .map(|max_s| started.elapsed().as_secs() >= max_s)
                    .unwrap_or(true);
                if expired {
                    eprintln!("[haru-runner] no pending job; exiting (--once)");
                    return 0;
                }
            }
            tokio::time::sleep(poll).await;
            continue;
        };

        let job_id = job.get("id").and_then(Value::as_i64).unwrap_or(0);
        eprintln!("[haru-runner] claimed job #{job_id}");
        let (exit_code, log) = run_origin_job(&base, &opts, job).await;
        let complete_url = format!("{base}/api/v1/runner/jobs/{job_id}/complete");
        if let Err(err) = client
            .post(&complete_url)
            .bearer_auth(&opts.token)
            .json(&json!({ "exit_code": exit_code, "log": log }))
            .send()
            .await
        {
            eprintln!("[haru-runner] failed to report job #{job_id} completion: {err}");
            return 1;
        }
        eprintln!("[haru-runner] completed job #{job_id} (exit={exit_code})");
        if opts.once {
            return if exit_code == 0 { 0 } else { 1 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vec_args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_run_subcommand_and_once_flags() {
        let action = parse_cli(&vec_args(&[
            "run",
            "--kind",
            "pr",
            "--dir",
            ".",
            "--goal",
            "Review PR diff",
            "--verify",
            "cargo test",
            "--apply",
            "--json",
        ]))
        .expect("parse run");
        match action {
            CliAction::Run(opts) => {
                assert_eq!(opts.kind, "pr");
                assert_eq!(opts.goal.as_deref(), Some("Review PR diff"));
                assert_eq!(opts.verify_command.as_deref(), Some("cargo test"));
                assert!(opts.apply);
                assert!(opts.json);
            }
            other => panic!("expected Run, got {other:?}"),
        }
    }

    #[test]
    fn parses_runner_subcommand_for_origin() {
        let action = parse_cli(&vec_args(&[
            "runner",
            "--url",
            "https://origin.example.com",
            "--token",
            "vor_secret_123",
            "--once",
            "--poll-secs",
            "5",
            "--idle-exit-secs",
            "30",
        ]))
        .expect("parse runner");
        match action {
            CliAction::Runner(opts) => {
                assert_eq!(opts.url, "https://origin.example.com");
                assert_eq!(opts.token, "vor_secret_123");
                assert!(opts.once);
                assert_eq!(opts.poll_secs, 5);
                assert_eq!(opts.idle_exit_secs, Some(30));
            }
            other => panic!("expected Runner, got {other:?}"),
        }
    }

    #[test]
    fn encode_basic_header_produces_valid_extraheader() {
        let h = encode_git_basic_header("tok_abc");
        assert!(h.starts_with("http.extraHeader=Authorization: Basic "));
        assert!(!h.contains("tok_abc"));
    }

    #[test]
    fn extract_claimed_job_handles_origin_pr_and_ci_payloads() {
        let runner = RunnerOptions {
            kind: "pr".to_string(),
            apply: false,
            ..RunnerOptions::default()
        };
        let job = json!({
            "id": 42,
            "repo_full_name": "acme/web",
            "commit_oid": "deadbeef",
            "checkout_token": "tok_123",
            "goal": "Review auth diff"
        });
        let (id, url, git_ref, tok, action) =
            extract_claimed_job_spec("https://origin.example.com/", &runner, &job)
                .expect("extract");
        assert_eq!(id, 42);
        assert_eq!(
            url.as_deref(),
            Some("https://origin.example.com/acme/web.git")
        );
        assert_eq!(git_ref.as_deref(), Some("deadbeef"));
        assert_eq!(tok.as_deref(), Some("tok_123"));
        match action {
            ClaimedJobAction::Agent(opts) => {
                assert_eq!(opts.goal.as_deref(), Some("Review auth diff"));
                assert_eq!(opts.kind, "pr");
            }
            other => panic!("expected Agent, got {other:?}"),
        }
    }
}
