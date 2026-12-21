pub mod agent_tools;
mod aleph_auth;
mod aleph_cloud;
mod aleph_theme;
pub mod commands;
pub mod config;
pub mod database;
pub mod db;
pub mod extensions;
pub mod foldertree;
pub mod frontend_logs;
pub mod fs_ops;
pub mod git;
pub mod history;
pub mod host;
pub mod logging;
pub mod mcp;
pub mod nerd_font;
pub mod project_icon;
pub mod pty;
pub mod remote_servers;
pub mod repo_context;
pub mod resource_limiter;
pub mod secrets_store;
pub mod self_test;
pub mod storage;
pub mod swarm;
pub mod zed_git;
pub mod zed_terminal;

pub mod agent;
#[path = "sessions/mod.rs"]
pub mod agent_sessions;
#[cfg(test)]
mod ark_parity_tests;
pub mod artifacts;
pub mod background;
pub mod chrome_import;
pub mod cli_bridge;
pub mod code_actions;
pub mod code_lens;
pub mod components;
pub mod connectors;
pub mod cost;
pub mod crew;
pub mod dap;
pub mod devops;
pub mod dictation;
pub mod dictation_permissions;
pub mod editor_ai;
pub mod event_bus;
pub mod event_outbox;
pub mod events;
pub mod first_run;
pub mod fonts;
pub mod indexer;
pub mod llm;
pub mod lsp;
pub mod lsp_support;
pub mod memory;
pub mod network;
pub mod opencode;
pub mod opencode_auth;
pub mod orchestrator;
pub mod patch;
pub mod planflow;
pub mod proc;
pub mod projects;
pub mod prototype;
pub mod prototypes;
pub mod provider_auth;
pub mod provider_auth_discovery;
pub mod provider_auth_service;
pub mod provider_models;
pub mod provider_store;
pub mod quality;
pub mod recovery;
pub mod retrieval;
pub mod router;
pub mod scheduled_tasks;
pub mod scm;
#[path = "sessions.rs"]
pub mod sessions;
pub mod shell;
pub mod shutdown;
pub mod snapshot;
pub mod state;
pub mod supervision;
pub mod task_defs;
pub mod telemetry;
pub mod tray;
pub mod updater;
pub mod utf8_stream;
pub mod validator;
pub mod vanta;
pub mod workspace_edit;
pub mod world;
pub mod ws_search;
pub mod zed_diagnostics;
pub mod zed_lsp;

use tauri::Emitter;
use tauri::Manager;

/// Feature flag: controls AI-dependent features (LLM calls, agent loops).
/// Set to `false` to disable LLM features while keeping the memory/indexer
/// infrastructure fully operational.
pub const AI_FEATURES_ENABLED: bool = true;

#[tauri::command]
async fn render_mermaid_svg(code: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        mermaid_rs_renderer::render(&code).map_err(|e| format!("Mermaid render error: {}", e))
    })
    .await
    .map_err(|e| format!("render_mermaid_svg join failed: {}", e))?
}

#[tauri::command]
async fn start_headless_daemon(
    app_handle: tauri::AppHandle,
    port: u16,
) -> Result<network::DaemonStatus, String> {
    network::start_daemon_server(app_handle, port, false).await
}

#[tauri::command]
async fn agent_web_search(
    query: String,
) -> Result<Vec<agent_tools::registry::web_search::SearchResultEntry>, String> {
    agent_tools::registry::web_search::execute_web_search(&query).await
}

#[tauri::command]
fn get_feature_flags() -> serde_json::Value {
    serde_json::json!({
        "ai": AI_FEATURES_ENABLED,
        "agent": AI_FEATURES_ENABLED,
        "indexer": true,
        "memory": true,
        "chat": true,
    })
}

fn require_pro(_feature: &str) -> Result<(), String> {
    Ok(())
}

#[tauri::command]
async fn get_config() -> Result<config::AppConfig, String> {
    // config::load() is sync fs + parse (the historical 160 MB config incident
    // froze the UI when this ran on the main thread) - read it off a blocking
    // thread and cap oversized values before they cross IPC.
    tauri::async_runtime::spawn_blocking(config::load)
        .await
        .map_err(|e| format!("get_config join failed: {}", e))
        .map(|mut config| {
            // One-shot corruption notice (set by config::load when the file
            // had to be quarantined): attach it to this response, then it is
            // consumed. sanitize_for_frontend deliberately preserves it.
            if config.corruption_backup.is_none() {
                config.corruption_backup = config::take_config_corruption_notice();
            }
            config::sanitize_for_frontend(&mut config);
            config
        })
}

fn snapshot_file() -> std::path::PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    std::path::PathBuf::from(home)
        .join(".haru")
        .join("state_snapshot.json")
}

#[tauri::command]
fn save_state_snapshot(snapshot: String) -> Result<(), String> {
    let path = snapshot_file();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, snapshot).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn get_state_snapshot() -> Result<Option<String>, String> {
    let path = snapshot_file();
    if !path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    if content.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(content))
}

#[derive(serde::Serialize)]
struct WorkspaceValidationSummary {
    success: bool,
    errors: Vec<validator::DiagnosticError>,
    warnings: Vec<validator::DiagnosticError>,
    raw_output: String,
    profile: String,
}

#[tauri::command]
async fn run_workspace_validation(
    dir: String,
    profile: String,
) -> Result<WorkspaceValidationSummary, String> {
    if !crate::projects::is_trusted(&dir) {
        return Err("This workspace is not trusted. Trust it before running tests.".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let summary = match profile.to_lowercase().as_str() {
            "none" => validator::ValidationResult::ok(),
            "syntax" => {
                let mut result = validator::cargo::run_cargo_check(&dir);
                result.merge(validator::tsc::run_tsc(&dir));
                result
            }
            "test" => {
                // Tests are the point of this profile: the three language runners
                // are the ones HARU ships parsers for. Each runner no-ops when its
                // manifest is absent, so a JS-only project does not spawn cargo.
                let mut result = validator::cargo_test::run_cargo_test(&dir);
                result.merge(validator::vitest::run_vitest(&dir));
                result.merge(validator::pytest::run_pytest(&dir));
                result
            }
            "full" => {
                let mut result = validator::cargo::run_cargo_check(&dir);
                result.merge(validator::tsc::run_tsc(&dir));
                result.merge(validator::eslint::run_eslint(&dir));
                result
            }
            "build" => {
                let mut result = validator::cargo::run_cargo_check(&dir);
                result.merge(validator::tsc::run_tsc(&dir));
                result
            }
            _ => {
                let mut result = validator::cargo::run_cargo_check(&dir);
                result.merge(validator::tsc::run_tsc(&dir));
                result
            }
        };

        Ok(WorkspaceValidationSummary {
            success: summary.success,
            errors: summary.errors,
            warnings: summary.warnings,
            raw_output: summary.raw_output,
            profile,
        })
    })
    .await
    .map_err(|e| format!("run_workspace_validation join failed: {}", e))?
}

#[tauri::command]
fn create_workspace_snapshot(
    app_handle: tauri::AppHandle,
    dir: String,
    label: Option<String>,
) -> Result<snapshot::SnapshotHandle, String> {
    let backup_base = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("snapshots");
    let manager = snapshot::SnapshotManager::with_backup_base(&dir, backup_base);
    manager.save(label.as_deref().unwrap_or("agentic_snapshot"))
}

#[tauri::command]
fn restore_workspace_snapshot(dir: String, handle: snapshot::SnapshotHandle) -> Result<(), String> {
    let manager = snapshot::SnapshotManager::new(&dir);
    manager.restore(&handle)
}

#[tauri::command]
fn dry_run_patch_preview(
    file_path: String,
    patch_text: String,
) -> Result<patch::PatchPreview, String> {
    patch::dry_run_patch(&file_path, &patch_text)
}

#[tauri::command]
fn apply_search_replace_patch(
    file_path: String,
    patch_text: String,
) -> Result<patch::PatchResult, String> {
    patch::apply_patch(&file_path, &patch_text)
}

/// A custom theme is a file the user owns, so importing and exporting it means
/// touching a path they picked in a native dialog. There is no fs plugin in
/// this build, so the two directions are these commands. They are deliberately
/// narrow: `.json` only, size-capped, and the write is a temp-file rename so a
/// failed save cannot leave a half-written theme behind.
const MAX_USER_JSON_BYTES: u64 = 1024 * 1024;

fn user_json_path(path: &str) -> Result<std::path::PathBuf, String> {
    let p = std::path::PathBuf::from(path);
    let is_json = p
        .extension()
        .map(|e| e.eq_ignore_ascii_case("json"))
        .unwrap_or(false);
    if !is_json {
        return Err("Only .json theme files are supported".to_string());
    }
    Ok(p)
}

#[tauri::command]
async fn read_user_json_file(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = user_json_path(&path)?;
        let meta =
            std::fs::metadata(&p).map_err(|e| format!("That file could not be opened: {}", e))?;
        if meta.len() > MAX_USER_JSON_BYTES {
            return Err("That file is too large to be a theme".to_string());
        }
        std::fs::read_to_string(&p).map_err(|e| format!("That file could not be read: {}", e))
    })
    .await
    .map_err(|e| format!("read_user_json_file join failed: {}", e))?
}

#[tauri::command]
async fn write_user_json_file(path: String, content: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = user_json_path(&path)?;
        if content.len() as u64 > MAX_USER_JSON_BYTES {
            return Err("That theme is too large to save".to_string());
        }
        let dir = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .ok_or_else(|| "That save location is not usable".to_string())?;
        let tmp = dir.join(format!(
            ".{}.haru-tmp",
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "theme".to_string())
        ));
        std::fs::write(&tmp, content.as_bytes())
            .map_err(|e| format!("That file could not be written: {}", e))?;
        std::fs::rename(&tmp, &p).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("That file could not be written: {}", e)
        })
    })
    .await
    .map_err(|e| format!("write_user_json_file join failed: {}", e))?
}

#[tauri::command]
async fn set_config(
    app: tauri::AppHandle,
    key: String,
    value: serde_json::Value,
) -> Result<(), String> {
    let mut config = config::load();
    match key.as_str() {
        "theme" => {
            if let Some(theme) = value.as_str() {
                config.theme_name = theme.to_string();
            }
        }
        "show_repo_header" => {
            if let Some(flag) = value.as_bool() {
                config.show_repo_header = flag;
            }
        }
        "prompt_marker" => {
            if let Some(marker) = value.as_str() {
                config.prompt_marker = marker.to_string();
            }
        }
        "home_marker" => {
            if let Some(marker) = value.as_str() {
                config.home_marker = marker.to_string();
            }
        }
        "startup_dir" => {
            config.startup_dir = value.as_str().map(|s| s.to_string());
        }
        "shell" => {
            config.shell = value.as_str().map(|s| s.to_string());

            // Evict the stale pre-warmed session and start pre-warming the new shell
            use tauri::Manager;
            if let Some(state) = app.try_state::<sessions::AppSessionState>() {
                let ws_taken = {
                    let mut lock = state.warmed_session.lock();
                    lock.take()
                };
                if let Some(mut stale) = ws_taken {
                    std::thread::spawn(move || {
                        drop(stale.writer);
                        drop(stale.pty_master);
                        let _ = stale.process.kill();
                    });
                }
                sessions::prewarm_session(app.clone());
            }
        }
        "ai_provider" => {
            config.ai_provider = value.as_str().map(|s| s.to_string());
        }
        "openai_api_key" => {
            config.openai_api_key = value.as_str().map(|s| s.to_string());
        }
        "anthropic_api_key" => {
            config.anthropic_api_key = value.as_str().map(|s| s.to_string());
        }
        "deepseek_api_key" => {
            config.deepseek_api_key = value.as_str().map(|s| s.to_string());
        }
        "gemini_api_key" => {
            config.gemini_api_key = value.as_str().map(|s| s.to_string());
        }
        "custom_model" => {
            config.custom_model = value.as_str().map(|s| s.to_string());
        }
        "custom_base_url" => {
            config.custom_base_url = value.as_str().map(|s| s.to_string());
        }
        "agent_readonly" => {
            if let Some(flag) = value.as_bool() {
                config.agent_readonly = flag;
            }
        }
        "agent_reply_first" => {
            if let Some(flag) = value.as_bool() {
                config.agent_reply_first = flag;
            }
        }
        "agent_streaming" => {
            if let Some(flag) = value.as_bool() {
                config.agent_streaming = flag;
            }
        }
        "theme_mode" => {
            config.theme_mode = value.as_str().map(|s| s.to_string());
        }
        "dark_theme" => {
            config.dark_theme = value.as_str().map(|s| s.to_string());
        }
        "light_theme" => {
            config.light_theme = value.as_str().map(|s| s.to_string());
        }
        "custom_dark_theme" => {
            config.custom_dark_theme = value.as_str().map(|s| s.to_string());
        }
        "custom_light_theme" => {
            config.custom_light_theme = value.as_str().map(|s| s.to_string());
        }
        "persona_models" => {
            config.persona_models = value.as_str().map(|s| s.to_string());
        }
        _ => return Err(format!("Unknown config key: {}", key)),
    }
    config::write_config(&config).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn test_ai_provider(
    provider_type: String,
    api_key: String,
    base_url: Option<String>,
) -> Result<serde_json::Value, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Client creation failed: {}", e))?;

    let trimmed_key = api_key.trim();

    match provider_type.to_lowercase().as_str() {
        "deepseek" => {
            if trimmed_key.is_empty() {
                return Err("DeepSeek API Key is empty".to_string());
            }
            let url = "https://api.deepseek.com/models";
            let resp = client
                .get(url)
                .header("Authorization", format!("Bearer {}", trimmed_key))
                .send()
                .await;

            match resp {
                Ok(res) if res.status().is_success() => {
                    let json: serde_json::Value = res.json().await.unwrap_or_default();
                    let mut models = Vec::new();
                    if let Some(arr) = json["data"].as_array() {
                        for m in arr {
                            if let Some(id) = m["id"].as_str() {
                                models.push(id.to_string());
                            }
                        }
                    }
                    // Guarantee full suite of DeepSeek models is available for selection
                    for m in &[
                        "deepseek-chat",
                        "deepseek-reasoner",
                        "deepseek-coder",
                        "deepseek-r1",
                        "deepseek-v3",
                    ] {
                        if !models.contains(&m.to_string()) {
                            models.push(m.to_string());
                        }
                    }
                    Ok(serde_json::json!({ "success": true, "models": models }))
                }
                Ok(res) => {
                    let status = res.status().as_u16();
                    if status == 401 || status == 403 {
                        Err(format!("DeepSeek API Key invalid (HTTP {})", status))
                    } else {
                        // Fallback check using chat completion probe
                        let body = serde_json::json!({
                            "model": "deepseek-chat",
                            "messages": [{"role": "user", "content": "hi"}],
                            "max_tokens": 1
                        });
                        let probe = client
                            .post("https://api.deepseek.com/chat/completions")
                            .header("Authorization", format!("Bearer {}", trimmed_key))
                            .json(&body)
                            .send()
                            .await;

                        match probe {
                            Ok(pr) if pr.status().is_success() => Ok(serde_json::json!({
                                "success": true,
                                "models": [
                                    "deepseek-chat",
                                    "deepseek-reasoner",
                                    "deepseek-coder",
                                    "deepseek-r1",
                                    "deepseek-v3"
                                ]
                            })),
                            Ok(pr) => Err(format!(
                                "DeepSeek API Key test failed (HTTP {})",
                                pr.status()
                            )),
                            Err(e) => Err(format!("DeepSeek connection error: {}", e)),
                        }
                    }
                }
                Err(e) => Err(format!("Failed to reach DeepSeek API: {}", e)),
            }
        }
        "openai" => {
            if trimmed_key.is_empty() {
                return Err("OpenAI API Key is empty".to_string());
            }
            let url = "https://api.openai.com/v1/models";
            let resp = client
                .get(url)
                .header("Authorization", format!("Bearer {}", trimmed_key))
                .send()
                .await;

            match resp {
                Ok(res) if res.status().is_success() => {
                    let json: serde_json::Value = res.json().await.unwrap_or_default();
                    let mut models = Vec::new();
                    if let Some(arr) = json["data"].as_array() {
                        for m in arr {
                            if let Some(id) = m["id"].as_str() {
                                if id.starts_with("gpt")
                                    || id.starts_with("o3")
                                    || id.starts_with("o4")
                                {
                                    models.push(id.to_string());
                                }
                            }
                        }
                    }
                    if models.is_empty() {
                        models = vec!["gpt-4o".to_string(), "gpt-4o-mini".to_string()];
                    }
                    Ok(serde_json::json!({ "success": true, "models": models }))
                }
                Ok(res) => Err(format!("OpenAI API Key invalid (HTTP {})", res.status())),
                Err(e) => Err(format!("Failed to reach OpenAI API: {}", e)),
            }
        }
        "anthropic" => {
            if trimmed_key.is_empty() {
                return Err("Anthropic API Key is empty".to_string());
            }
            let url = "https://api.anthropic.com/v1/models";
            let resp = client
                .get(url)
                .header("x-api-key", trimmed_key)
                .header("anthropic-version", "2023-06-01")
                .send()
                .await;

            match resp {
                Ok(res) if res.status().is_success() => Ok(serde_json::json!({
                    "success": true,
                    "models": ["claude-3-5-sonnet-latest", "claude-3-5-haiku-20241022"]
                })),
                Ok(res) => Err(format!("Anthropic API Key invalid (HTTP {})", res.status())),
                Err(e) => Err(format!("Failed to reach Anthropic API: {}", e)),
            }
        }
        "gemini" => {
            if trimmed_key.is_empty() {
                return Err("Gemini API Key is empty".to_string());
            }
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models?key={}",
                trimmed_key
            );
            let resp = client.get(&url).send().await;

            match resp {
                Ok(res) if res.status().is_success() => Ok(serde_json::json!({
                    "success": true,
                    "models": ["gemini-2.5-flash", "gemini-2.5-pro", "gemini-1.5-flash"]
                })),
                Ok(res) => Err(format!("Gemini API Key invalid (HTTP {})", res.status())),
                Err(e) => Err(format!("Failed to reach Gemini API: {}", e)),
            }
        }
        _ => {
            let target_url = base_url.unwrap_or_default();
            if target_url.is_empty() {
                return Err("No custom endpoint URL provided".to_string());
            }
            let test_url = if target_url.ends_with("/chat/completions") {
                target_url.replace("/chat/completions", "/models")
            } else {
                format!("{}/models", target_url.trim_end_matches('/'))
            };

            let mut req = client.get(&test_url);
            if !trimmed_key.is_empty() {
                req = req.header("Authorization", format!("Bearer {}", trimmed_key));
            }

            match req.send().await {
                Ok(res) if res.status().is_success() => {
                    Ok(serde_json::json!({ "success": true, "models": ["custom-model"] }))
                }
                Ok(res) => Err(format!(
                    "Custom API endpoint returned HTTP {}",
                    res.status()
                )),
                Err(e) => Err(format!("Failed to reach Custom API endpoint: {}", e)),
            }
        }
    }
}

#[tauri::command]
async fn list_directory(
    path: String,
    expanded: Vec<String>,
    epoch: Option<u64>,
) -> Result<serde_json::Value, String> {
    // The tree walk is a synchronous filesystem walk; run it on a blocking
    // thread so the UI thread never stalls on huge directories.
    tauri::async_runtime::spawn_blocking(move || {
        let expanded_set: std::collections::HashSet<String> = expanded.into_iter().collect();
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(path));
        let root_str = clean_path.to_string_lossy().to_string();
        let ignore = indexer::ignore_stack::get_ignore_stack(&root_str);
        let nodes = foldertree::FileNode::collect_with_ignore(
            &root_str,
            &expanded_set,
            true,
            Some(&ignore),
            4000,
        );
        Ok(serde_json::json!({
            "epoch": epoch.unwrap_or(0),
            "nodes": nodes,
        }))
    })
    .await
    .map_err(|e| format!("list_directory join failed: {}", e))?
}

#[tauri::command]
async fn read_file(path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(path));
        if !clean_path.exists() {
            return Err("File does not exist".to_string());
        }
        if clean_path.is_dir() {
            return Err("Cannot read a directory".to_string());
        }
        let metadata = std::fs::metadata(&clean_path).map_err(|e| e.to_string())?;
        if metadata.len() > 2 * 1024 * 1024 {
            return Err("File is too large to preview (>2MB)".to_string());
        }
        std::fs::read_to_string(&clean_path).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("read_file join failed: {}", e))?
}

#[tauri::command]
async fn detect_localhost_ports() -> Result<Vec<u16>, String> {
    network::ports::detect_localhost_ports().await
}

/// Whether a loopback preview URL is listening. The preview pane probes before
/// mounting its iframe, so a stopped dev server becomes a recovery state rather
/// than Chromium's refused-connection page.
#[tauri::command]
async fn probe_loopback_preview(url: String) -> Result<agent::preview::LoopbackProbe, String> {
    agent::preview::probe_loopback(&url).await
}

/// Ports panel: listening dev ports enriched with owning PID + process name.
#[tauri::command]
async fn detect_localhost_ports_detailed() -> Result<Vec<network::ports::PortEntry>, String> {
    network::ports::detect_localhost_ports_detailed().await
}

/// Ports panel "stop" action: kill the process bound to a detected port.
#[tauri::command]
async fn kill_port_owner(pid: u32) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || network::ports::kill_port_owner(pid))
        .await
        .map_err(|e| format!("kill_port_owner join failed: {}", e))?
}

fn docker_command() -> std::process::Command {
    let mut cmd = proc::hidden_cmd("docker");
    cmd.stdin(std::process::Stdio::null());
    cmd
}

#[tauri::command]
async fn get_docker_containers(working_dir: String) -> Result<serde_json::Value, String> {
    require_pro("Docker cockpit")?;
    let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(working_dir));

    // First check if docker daemon is reachable
    let ping = docker_command()
        .args(["info", "--format", "{{.ServerVersion}}"])
        .output();

    match ping {
        Ok(out) if out.status.success() => {}
        _ => {
            // Return a special object indicating daemon is not running
            return Ok(serde_json::json!({
                "error": "docker_not_running",
                "message": "Docker Desktop is not running or the Docker daemon is unavailable. Please start Docker Desktop and try again."
            }));
        }
    }

    let output = docker_command()
        .args([
            "ps",
            "-a",
            "--format",
            "{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.Status}}\t{{.Ports}}",
        ])
        .current_dir(&clean_path)
        .output();

    let output = match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).to_string(),
        _ => return Ok(serde_json::json!([])),
    };

    let mut list = Vec::new();
    for line in output.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 4 {
            list.push(serde_json::json!({
                "id": parts.first().copied().unwrap_or(""),
                "name": parts.get(1).copied().unwrap_or(""),
                "image": parts.get(2).copied().unwrap_or(""),
                "status": parts.get(3).copied().unwrap_or(""),
                "ports": parts.get(4).copied().unwrap_or(""),
            }));
        }
    }
    Ok(serde_json::json!(list))
}

#[tauri::command]
async fn docker_images() -> Result<Vec<serde_json::Value>, String> {
    require_pro("Docker cockpit")?;
    let output = docker_command()
        .args([
            "images",
            "--format",
            "{{.Repository}}\t{{.Tag}}\t{{.ID}}\t{{.Size}}\t{{.CreatedSince}}",
        ])
        .output()
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let images = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let parts: Vec<&str> = line.split('\t').collect();
            serde_json::json!({
                "repository": parts.first().copied().unwrap_or(""),
                "tag": parts.get(1).copied().unwrap_or(""),
                "id": parts.get(2).copied().unwrap_or(""),
                "size": parts.get(3).copied().unwrap_or(""),
                "created": parts.get(4).copied().unwrap_or(""),
            })
        })
        .collect();

    Ok(images)
}

#[tauri::command]
async fn docker_disk_usage() -> Result<Vec<String>, String> {
    require_pro("Docker cockpit")?;
    let output = docker_command()
        .args(["system", "df"])
        .output()
        .map_err(|e| e.to_string())?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if output.status.success() {
        Ok(stdout.lines().map(|line| line.to_string()).collect())
    } else {
        Err(stderr)
    }
}

#[tauri::command]
async fn docker_cleanup(kind: String) -> Result<String, String> {
    require_pro("Docker cockpit")?;
    let args = match kind.as_str() {
        "stopped-containers" => vec!["container", "prune", "-f"],
        "dangling-images" => vec!["image", "prune", "-f"],
        "build-cache" => vec!["builder", "prune", "-f"],
        _ => return Err("Unsupported Docker cleanup action".to_string()),
    };

    let output = docker_command()
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if output.status.success() {
        Ok(if stdout.is_empty() {
            "Cleanup complete".to_string()
        } else {
            stdout
        })
    } else {
        Err(stderr)
    }
}

#[tauri::command]
async fn docker_networks() -> Result<Vec<serde_json::Value>, String> {
    require_pro("Docker cockpit")?;
    let output = docker_command()
        .args([
            "network",
            "ls",
            "--format",
            "{{.ID}}\t{{.Name}}\t{{.Driver}}\t{{.Scope}}",
        ])
        .output()
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let networks = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let parts: Vec<&str> = line.split('\t').collect();
            serde_json::json!({
                "ID": parts.first().copied().unwrap_or(""),
                "Name": parts.get(1).copied().unwrap_or(""),
                "Driver": parts.get(2).copied().unwrap_or(""),
                "Scope": parts.get(3).copied().unwrap_or(""),
            })
        })
        .collect();

    Ok(networks)
}

#[tauri::command]
async fn docker_volumes() -> Result<Vec<serde_json::Value>, String> {
    require_pro("Docker cockpit")?;
    let output = docker_command()
        .args(["volume", "ls", "--format", "{{.Name}}\t{{.Driver}}"])
        .output()
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let volumes = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let parts: Vec<&str> = line.split('\t').collect();
            serde_json::json!({
                "Name": parts.first().copied().unwrap_or(""),
                "Driver": parts.get(1).copied().unwrap_or(""),
            })
        })
        .collect();

    Ok(volumes)
}

#[tauri::command]
async fn docker_compose_services(dir: String) -> Result<Vec<serde_json::Value>, String> {
    require_pro("Docker cockpit")?;
    let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));

    let output = docker_command()
        .args([
            "compose",
            "ps",
            "-a",
            "--format",
            "{{.ID}}\t{{.Name}}\t{{.State}}\t{{.Service}}",
        ])
        .current_dir(&clean_path)
        .output()
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        return Ok(Vec::new());
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let services = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let parts: Vec<&str> = line.split('\t').collect();
            serde_json::json!({
                "ID": parts.first().copied().unwrap_or(""),
                "Name": parts.get(1).copied().unwrap_or(""),
                "State": parts.get(2).copied().unwrap_or(""),
                "Service": parts.get(3).copied().unwrap_or(""),
            })
        })
        .collect();

    Ok(services)
}

// Updater commands live in `crate::updater` (`haru_updater_status`,
// `haru_check_for_update`, `haru_install_update`, `haru_relaunch`). The old
// inline stub that used to sit here was commented out with a "will reintroduce
// later" note and was never replaced.

#[derive(serde::Serialize)]
struct SystemCheckResult {
    git_installed: bool,
    git_version: String,
    docker_installed: bool,
    docker_version: String,
    os_name: String,
    os_version: String,
    webview2_active: bool,
    powershell_version: String,
}

fn check_cmd(program: &str, args: &[&str]) -> bool {
    let mut cmd = proc::hidden_cmd(program);
    cmd.args(args);
    cmd.output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

fn get_cmd_output(program: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = proc::hidden_cmd(program);
    cmd.args(args);
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[tauri::command]
async fn check_system_dependencies() -> Result<SystemCheckResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let git_installed = check_cmd("git", &["--version"]);
        let git_version =
            get_cmd_output("git", &["--version"]).unwrap_or_else(|_| "Not found".to_string());

        let docker_installed = check_cmd("docker", &["--version"]);
        let docker_version =
            get_cmd_output("docker", &["--version"]).unwrap_or_else(|_| "Not found".to_string());

        let os_name = sysinfo::System::name().unwrap_or_else(|| "Windows".to_string());
        let os_version = sysinfo::System::long_os_version().unwrap_or_else(|| "10/11".to_string());

        let powershell_version = get_cmd_output(
            "powershell",
            &["-Command", "$PSVersionTable.PSVersion.ToString()"],
        )
        .unwrap_or_else(|_| "Unknown".to_string());

        Ok(SystemCheckResult {
            git_installed,
            git_version,
            docker_installed,
            docker_version,
            os_name,
            os_version,
            webview2_active: true,
            powershell_version: powershell_version.trim().to_string(),
        })
    })
    .await
    .map_err(|e| format!("check_system_dependencies join failed: {}", e))?
}

#[tauri::command]
async fn detect_available_shells() -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut shells = Vec::new();

        // Command Prompt
        shells.push(serde_json::json!({
            "name": "Command Prompt",
            "path": "cmd.exe",
            "available": true
        }));

        // Windows PowerShell
        shells.push(serde_json::json!({
            "name": "Windows PowerShell",
            "path": "powershell.exe",
            "available": true
        }));

        // PowerShell Core (pwsh)
        let pwsh_available = check_cmd("pwsh", &["--version"])
            || std::path::Path::new("C:\\Program Files\\PowerShell\\7\\pwsh.exe").exists();
        let pwsh_path =
            if std::path::Path::new("C:\\Program Files\\PowerShell\\7\\pwsh.exe").exists() {
                "C:\\Program Files\\PowerShell\\7\\pwsh.exe".to_string()
            } else {
                "pwsh.exe".to_string()
            };
        shells.push(serde_json::json!({
            "name": "PowerShell Core",
            "path": pwsh_path,
            "available": pwsh_available
        }));

        // Git Bash
        let git_bash_paths = [
            "C:\\Program Files\\Git\\bin\\bash.exe",
            "C:\\Program Files\\Git\\usr\\bin\\bash.exe",
            "C:\\Program (x86)\\Git\\bin\\bash.exe",
        ];
        let mut git_bash_found = false;
        let mut git_bash_path = "bash.exe".to_string();
        for p in &git_bash_paths {
            if std::path::Path::new(p).exists() {
                git_bash_found = true;
                git_bash_path = p.to_string();
                break;
            }
        }
        if !git_bash_found {
            git_bash_found = check_cmd("bash", &["--version"]);
        }
        shells.push(serde_json::json!({
            "name": "Git Bash",
            "path": git_bash_path,
            "available": git_bash_found
        }));

        // WSL — discover and list all available distributions individually
        #[cfg(windows)]
        {
            let wsl_installed = check_cmd("wsl", &["--list"]);
            if wsl_installed {
                // Try to enumerate individual distros
                let handle = tokio::runtime::Handle::current();
                match handle.block_on(sessions::discover_wsl_distros()) {
                    Ok(distros) if !distros.is_empty() => {
                        for d in &distros {
                            let label = if d.is_default {
                                format!("WSL: {} (default)", d.name)
                            } else {
                                format!("WSL: {}", d.name)
                            };
                            let path_str = if d.is_default {
                                "wsl.exe".to_string()
                            } else {
                                format!("wsl.exe -d {}", d.name)
                            };
                            shells.push(serde_json::json!({
                                "name": label,
                                "path": path_str,
                                "available": true
                            }));
                        }
                    }
                    _ => {
                        // Fallback: generic WSL entry
                        shells.push(serde_json::json!({
                            "name": "WSL (Windows Subsystem for Linux)",
                            "path": "wsl.exe",
                            "available": true
                        }));
                    }
                }
            } else {
                shells.push(serde_json::json!({
                    "name": "WSL (Windows Subsystem for Linux)",
                    "path": "wsl.exe",
                    "available": false
                }));
            }
        }
        #[cfg(not(windows))]
        {
            shells.push(serde_json::json!({
                "name": "WSL",
                "path": "wsl.exe",
                "available": false
            }));
        }

        Ok(shells)
    })
    .await
    .map_err(|e| format!("detect_available_shells join failed: {}", e))?
}

#[tauri::command]
async fn git_status(dir: String) -> Result<Option<git::GitStatus>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        Ok(git::fetch(&clean_path.to_string_lossy()))
    })
    .await
    .map_err(|e| format!("git_status join failed: {}", e))?
}

/// Cheap, reliable "is this path inside a git repo?" check. Decoupled from
/// the full status parse so the sidebar's Git-tab enablement never depends on
/// a successful status fetch (which can fail on huge/locked/odd repos).
#[tauri::command]
async fn git_is_repo(dir: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        let p = clean_path.to_string_lossy().to_string();
        Ok(git::fast::fast_is_repo(&p) || git::is_git_repo_fast(&p))
    })
    .await
    .map_err(|e| format!("git_is_repo join failed: {}", e))?
}

/// Resolve a path to an absolute, canonical form. Used on startup so
/// `currentDir` is never left as the relative `.` (which made git detection
/// resolve against the process cwd rather than the user's workspace).
#[tauri::command]
async fn resolve_dir(dir: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let clean = shell::strip_unc_prefix(std::path::PathBuf::from(&dir));
        let resolved = if clean.as_os_str() == "." || dir.trim().is_empty() {
            std::env::var("USERPROFILE")
                .or_else(|_| std::env::var("HOME"))
                .map(std::path::PathBuf::from)
                .unwrap_or(clean)
        } else {
            clean
        };
        let canonical = std::fs::canonicalize(&resolved).unwrap_or(resolved);
        Ok(shell::strip_unc_prefix(canonical)
            .to_string_lossy()
            .to_string())
    })
    .await
    .map_err(|e| format!("resolve_dir join failed: {}", e))?
}

#[tauri::command]
async fn git_file_list(dir: String) -> Result<Vec<state::GitFileEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        Ok(git::workspace::run_file_list_sync(
            &clean_path.to_string_lossy(),
        ))
    })
    .await
    .map_err(|e| format!("git_file_list join failed: {}", e))?
}

#[tauri::command]
async fn git_stage_file(dir: String, path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::stage_file(&clean_path.to_string_lossy(), &path)
    })
    .await
    .map_err(|e| format!("git_stage_file join failed: {}", e))?
}

/// Stage every change, including deletions. Review commits need `git add -A`
/// semantics; `stage_file(".")` only adds paths that still exist.
#[tauri::command]
async fn git_stage_all(dir: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        let mut cmd = git::git_command(&clean_path.to_string_lossy());
        cmd.args(["add", "-A", "--", "."]);
        // Worktrees share these by junction/symlink; never let a project that
        // forgot to gitignore them stage the whole dependency tree.
        for name in ["node_modules", ".venv", "venv"] {
            cmd.arg(format!(":(exclude){}", name));
        }
        let output = cmd
            .output()
            .map_err(|e| format!("git add -A failed to spawn: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    })
    .await
    .map_err(|e| format!("git_stage_all join failed: {}", e))?
}

#[tauri::command]
async fn git_unstage_file(dir: String, path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::unstage_file(&clean_path.to_string_lossy(), &path)
    })
    .await
    .map_err(|e| format!("git_unstage_file join failed: {}", e))?
}

#[tauri::command]
async fn git_discard_file(dir: String, path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::discard_file(&clean_path.to_string_lossy(), &path)
    })
    .await
    .map_err(|e| format!("git_discard_file join failed: {}", e))?
}

#[tauri::command]
async fn git_commit(dir: String, message: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::commit(&clean_path.to_string_lossy(), &message)
    })
    .await
    .map_err(|e| format!("git_commit join failed: {}", e))?
}

#[tauri::command]
async fn git_checkout_branch(dir: String, branch: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::checkout_branch(&clean_path.to_string_lossy(), &branch)
    })
    .await
    .map_err(|e| format!("git_checkout_branch join failed: {}", e))?
}

#[tauri::command]
async fn git_create_branch(dir: String, branch: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::create_branch(&clean_path.to_string_lossy(), &branch)
    })
    .await
    .map_err(|e| format!("git_create_branch join failed: {}", e))?
}

#[tauri::command]
async fn git_diff(dir: String, path: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let (tx, rx) = std::sync::mpsc::channel();
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::fetch_diff(clean_path.to_string_lossy().to_string(), path, tx);
        rx.recv().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("git_diff join failed: {}", e))?
}

#[tauri::command]
async fn git_branches(dir: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let (tx, rx) = std::sync::mpsc::channel();
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::fetch_branches(clean_path.to_string_lossy().to_string(), tx);
        rx.recv().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("git_branches join failed: {}", e))?
}

#[tauri::command]
async fn git_log(dir: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let (tx, rx) = std::sync::mpsc::channel();
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::fetch_log(clean_path.to_string_lossy().to_string(), tx);
        rx.recv().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("git_log join failed: {}", e))?
}

#[tauri::command]
async fn git_log_rich(dir: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let (tx, rx) = std::sync::mpsc::channel();
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::fetch_log_rich(clean_path.to_string_lossy().to_string(), tx);
        rx.recv().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("git_log_rich join failed: {}", e))?
}

#[tauri::command]
async fn git_stash(dir: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let (tx, rx) = std::sync::mpsc::channel();
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::fetch_stash(clean_path.to_string_lossy().to_string(), tx);
        rx.recv().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("git_stash join failed: {}", e))?
}

#[tauri::command]
async fn docker_container_action(id: String, action: String) -> Result<(), String> {
    require_pro("Docker cockpit")?;
    let output = docker_command()
        .args([&action, &id])
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).to_string())
    }
}

/// Get real-time stats for a specific container (CPU%, Memory, Net I/O)
#[tauri::command]
async fn docker_container_stats(id: String) -> Result<serde_json::Value, String> {
    require_pro("Docker cockpit")?;
    let output = docker_command()
        .args(["stats", "--no-stream", "--format", "{{json .}}", &id])
        .output()
        .map_err(|e| e.to_string())?;

    if !output.status.success() {
        return Ok(serde_json::json!({
            "cpu": "0%",
            "memory": "0 B / 0 B",
            "netIO": "0 B / 0 B",
            "blockIO": "0 B / 0 B",
            "pids": 0
        }));
    }

    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        return Ok(serde_json::json!({
            "cpu": "0%",
            "memory": "0 B / 0 B",
            "netIO": "0 B / 0 B",
            "blockIO": "0 B / 0 B",
            "pids": 0
        }));
    }

    // Parse the JSON output from docker stats
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|_| {
        serde_json::json!({
            "CPUPerc": "0%",
            "MemUsage": "0 B / 0 B",
            "NetIO": "0 B / 0 B",
            "BlockIO": "0 B / 0 B",
            "PIDs": "0"
        })
    });

    Ok(serde_json::json!({
        "cpu": parsed.get("CPUPerc").and_then(|v| v.as_str()).unwrap_or("0%"),
        "memory": parsed.get("MemUsage").and_then(|v| v.as_str()).unwrap_or("0 B / 0 B"),
        "memPerc": parsed.get("MemPerc").and_then(|v| v.as_str()).unwrap_or("0%"),
        "netIO": parsed.get("NetIO").and_then(|v| v.as_str()).unwrap_or("0 B / 0 B"),
        "blockIO": parsed.get("BlockIO").and_then(|v| v.as_str()).unwrap_or("0 B / 0 B"),
        "pids": parsed.get("PIDs").and_then(|v| v.as_str()).unwrap_or("0")
    }))
}

/// Get real container logs (last N lines)
#[tauri::command]
async fn docker_container_logs(id: String, tail: Option<u32>) -> Result<Vec<String>, String> {
    require_pro("Docker cockpit")?;
    let tail_str = tail.unwrap_or(100).to_string();
    let output = docker_command()
        .args(["logs", "--tail", &tail_str, "--timestamps", &id])
        .output()
        .map_err(|e| e.to_string())?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    // Docker logs can go to either stdout or stderr
    let combined = if stdout.is_empty() {
        stderr
    } else {
        format!("{}{}", stdout, stderr)
    };

    Ok(combined.lines().map(|l| l.to_string()).collect())
}

// ── Git Push/Pull/Fetch Commands ──────────────────────────────────────────────

#[tauri::command]
async fn git_push(
    dir: String,
    remote: Option<String>,
    branch: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        let mut args = vec!["push".to_string()];

        if let Some(r) = remote {
            args.push(r);
        }
        if let Some(b) = branch {
            args.push(b);
        }

        let args_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let output = git::git_command(&clean_path.to_string_lossy())
            .args(&args_refs)
            .output()
            .map_err(|e| e.to_string())?;

        if output.status.success() {
            let msg = String::from_utf8_lossy(&output.stdout).to_string();
            let err_msg = String::from_utf8_lossy(&output.stderr).to_string();
            // git push often writes to stderr even on success
            Ok(if msg.is_empty() { err_msg } else { msg })
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    })
    .await
    .map_err(|e| format!("git_push join failed: {}", e))?
}

#[tauri::command]
async fn git_pull(
    dir: String,
    remote: Option<String>,
    branch: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        let mut args = vec!["pull".to_string()];

        if let Some(r) = remote {
            args.push(r);
        }
        if let Some(b) = branch {
            args.push(b);
        }

        let args_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let output = git::git_command(&clean_path.to_string_lossy())
            .args(&args_refs)
            .output()
            .map_err(|e| e.to_string())?;

        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    })
    .await
    .map_err(|e| format!("git_pull join failed: {}", e))?
}

#[tauri::command]
async fn git_fetch(dir: String, remote: Option<String>) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        let mut args = vec!["fetch".to_string(), "--prune".to_string()];

        if let Some(r) = remote {
            args.push(r);
        }

        let args_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let output = git::git_command(&clean_path.to_string_lossy())
            .args(&args_refs)
            .output()
            .map_err(|e| e.to_string())?;

        if output.status.success() {
            let msg = String::from_utf8_lossy(&output.stdout).to_string();
            let err_msg = String::from_utf8_lossy(&output.stderr).to_string();
            Ok(if msg.is_empty() { err_msg } else { msg })
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    })
    .await
    .map_err(|e| format!("git_fetch join failed: {}", e))?
}

#[tauri::command]
async fn git_remotes(dir: String) -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        let output = git::git_command(&clean_path.to_string_lossy())
            .args(["remote", "-v"])
            .output()
            .map_err(|e| e.to_string())?;

        if !output.status.success() {
            return Ok(vec![]);
        }

        let text = String::from_utf8_lossy(&output.stdout);
        let mut remotes: Vec<serde_json::Value> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for line in text.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                let name = parts[0];
                if seen.insert(name.to_string()) {
                    remotes.push(serde_json::json!({
                        "name": name,
                        "url": parts[1]
                    }));
                }
            }
        }

        Ok(remotes)
    })
    .await
    .map_err(|e| format!("git_remotes join failed: {}", e))?
}

#[tauri::command]
async fn git_cherry_pick(dir: String, hash: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::cherry_pick(&clean_path.to_string_lossy(), &hash)
    })
    .await
    .map_err(|e| format!("git_cherry_pick join failed: {}", e))?
}

#[tauri::command]
async fn git_merge_branch(dir: String, branch: String, no_ff: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::merge_branch(&clean_path.to_string_lossy(), &branch, no_ff)
    })
    .await
    .map_err(|e| format!("git_merge_branch join failed: {}", e))?
}

#[tauri::command]
async fn git_rebase_branch(dir: String, branch: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::rebase_branch(&clean_path.to_string_lossy(), &branch)
    })
    .await
    .map_err(|e| format!("git_rebase_branch join failed: {}", e))?
}

#[tauri::command]
async fn git_delete_branch(dir: String, branch: String, force: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::delete_branch(&clean_path.to_string_lossy(), &branch, force)
    })
    .await
    .map_err(|e| format!("git_delete_branch join failed: {}", e))?
}

#[tauri::command]
async fn git_rename_branch(dir: String, old_name: String, new_name: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::rename_branch(&clean_path.to_string_lossy(), &old_name, &new_name)
    })
    .await
    .map_err(|e| format!("git_rename_branch join failed: {}", e))?
}

#[tauri::command]
async fn git_remote_add(dir: String, name: String, url: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::remote_add(&clean_path.to_string_lossy(), &name, &url)
    })
    .await
    .map_err(|e| format!("git_remote_add join failed: {}", e))?
}

#[tauri::command]
async fn git_remote_remove(dir: String, name: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::remote_remove(&clean_path.to_string_lossy(), &name)
    })
    .await
    .map_err(|e| format!("git_remote_remove join failed: {}", e))?
}

#[tauri::command]
async fn git_reset(dir: String, target: String, mode: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        match mode.as_str() {
            "hard" => git::workspace::reset_hard(&clean_path.to_string_lossy(), &target),
            "soft" => git::workspace::reset_soft(&clean_path.to_string_lossy(), &target),
            _ => git::workspace::reset_mixed(&clean_path.to_string_lossy(), &target),
        }
    })
    .await
    .map_err(|e| format!("git_reset join failed: {}", e))?
}

#[tauri::command]
async fn git_create_tag(dir: String, tag: String, message: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::create_tag(&clean_path.to_string_lossy(), &tag, &message)
    })
    .await
    .map_err(|e| format!("git_create_tag join failed: {}", e))?
}

#[tauri::command]
async fn git_remote_branches(dir: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let (tx, rx) = std::sync::mpsc::channel();
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::fetch_remote_branches(clean_path.to_string_lossy().to_string(), tx);
        rx.recv().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("git_remote_branches join failed: {}", e))?
}

#[tauri::command]
async fn git_tags(dir: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let (tx, rx) = std::sync::mpsc::channel();
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        git::workspace::fetch_tags(clean_path.to_string_lossy().to_string(), tx);
        rx.recv().map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("git_tags join failed: {}", e))?
}

#[tauri::command]
async fn git_apply_patch(dir: String, patch: String, mode: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        require_pro("Git workspace")?;
        let clean_path = shell::strip_unc_prefix(std::path::PathBuf::from(dir));
        let dir_str = clean_path.to_string_lossy().to_string();

        // Write patch to a temp file
        let tmp_path =
            std::env::temp_dir().join(format!("haru_patch_{}.patch", uuid::Uuid::new_v4()));
        std::fs::write(&tmp_path, patch.as_bytes()).map_err(|e| e.to_string())?;
        let tmp_str = tmp_path.to_string_lossy().to_string();

        let result = match mode.as_str() {
            "apply" => {
                let out = git::git_command(&dir_str)
                    .args(["apply", "--cached", "--ignore-whitespace", &tmp_str])
                    .output()
                    .map_err(|e| e.to_string())?;
                if out.status.success() {
                    Ok(())
                } else {
                    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
                }
            }
            "unapply" => {
                let out = git::git_command(&dir_str)
                    .args([
                        "apply",
                        "--cached",
                        "--reverse",
                        "--ignore-whitespace",
                        &tmp_str,
                    ])
                    .output()
                    .map_err(|e| e.to_string())?;
                if out.status.success() {
                    Ok(())
                } else {
                    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
                }
            }
            _ => {
                // discard: apply reverse to working tree
                let out = git::git_command(&dir_str)
                    .args(["apply", "--reverse", "--ignore-whitespace", &tmp_str])
                    .output()
                    .map_err(|e| e.to_string())?;
                if out.status.success() {
                    Ok(())
                } else {
                    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
                }
            }
        };

        let _ = std::fs::remove_file(&tmp_path); // cleanup
        result
    })
    .await
    .map_err(|e| format!("git_apply_patch join failed: {}", e))?
}

// ── Durable Sessions ──────────────────────────────────────────────────────────

#[tauri::command]
async fn save_session_meta(
    app_handle: tauri::AppHandle,
    dir: String,
    session: sessions::durable::SessionMeta,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::indexer::db::get_db_connection(&app_handle, &dir)?;
        sessions::durable::save_session(&conn, &session)
    })
    .await
    .map_err(|e| format!("save_session_meta join failed: {}", e))?
}

#[tauri::command]
async fn delete_session_from_store(
    app_handle: tauri::AppHandle,
    dir: String,
    session_id: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::indexer::db::get_db_connection(&app_handle, &dir)?;
        sessions::durable::delete_session(&conn, &session_id)
    })
    .await
    .map_err(|e| format!("delete_session_from_store join failed: {}", e))?
}

#[tauri::command]
async fn load_persisted_sessions(
    app_handle: tauri::AppHandle,
    dir: String,
) -> Result<Vec<sessions::durable::SessionMeta>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::indexer::db::get_db_connection(&app_handle, &dir)?;
        sessions::durable::load_sessions(&conn, &dir)
    })
    .await
    .map_err(|e| format!("load_persisted_sessions join failed: {}", e))?
}

// ── Memory RAG ────────────────────────────────────────────────────────────────

#[tauri::command]
async fn search_memory_semantic(
    app_handle: tauri::AppHandle,
    dir: String,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<crate::retrieval::memory_rag::MemoryFact>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::indexer::db::get_db_connection(&app_handle, &dir)?;
        crate::retrieval::memory_rag::search_memory_rag(&conn, &query, limit.unwrap_or(5))
    })
    .await
    .map_err(|e| format!("search_memory_semantic join failed: {}", e))?
}

#[tauri::command]
async fn format_memory_for_prompt(
    app_handle: tauri::AppHandle,
    dir: String,
    query: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::indexer::db::get_db_connection(&app_handle, &dir)?;
        crate::retrieval::memory_rag::format_memory_context(&conn, &query)
    })
    .await
    .map_err(|e| format!("format_memory_for_prompt join failed: {}", e))?
}

#[tauri::command]
async fn reindex_memory(app_handle: tauri::AppHandle, dir: String) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::indexer::db::get_db_connection(&app_handle, &dir)?;
        crate::retrieval::memory_rag::reindex_all_memory(&conn)
    })
    .await
    .map_err(|e| format!("reindex_memory join failed: {}", e))?
}

// ── Context Compaction ────────────────────────────────────────────────────────

#[tauri::command]
async fn save_context_entry(
    app_handle: tauri::AppHandle,
    dir: String,
    role: String,
    content: String,
    step_index: Option<usize>,
    task_id: Option<String>,
) -> Result<i64, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::indexer::db::get_db_connection(&app_handle, &dir)?;
        crate::retrieval::context_compaction::save_context_entry(
            &conn,
            &role,
            &content,
            step_index.unwrap_or(0),
            task_id.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("save_context_entry join failed: {}", e))?
}

#[tauri::command]
async fn estimate_token_count(text: String, env: Option<String>) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let env_type = match env.unwrap_or_default().as_str() {
            "code" => crate::retrieval::context_compaction::TokenEnv::Code,
            "prose" => crate::retrieval::context_compaction::TokenEnv::Prose,
            _ => crate::retrieval::context_compaction::TokenEnv::Mixed,
        };
        Ok(crate::retrieval::context_compaction::estimate_tokens(
            &text, env_type,
        ))
    })
    .await
    .map_err(|e| format!("estimate_token_count join failed: {}", e))?
}

#[tauri::command]
async fn open_external_url(url: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "windows")]
        {
            proc::hidden_cmd("cmd")
                .args(["/C", "start", &url])
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        #[cfg(target_os = "macos")]
        {
            proc::hidden_cmd("open")
                .arg(&url)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        #[cfg(target_os = "linux")]
        {
            proc::hidden_cmd("xdg-open")
                .arg(&url)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("open_external_url join failed: {}", e))?
}

pub mod v2_memory_commands {
    use super::*;

    #[tauri::command]
    pub async fn get_v2_patterns(
        app_handle: tauri::AppHandle,
        dir: String,
    ) -> Result<Vec<memory::CodePattern>, String> {
        let conn = memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        memory::PatternMemoryEngine::list_patterns(&conn, 50)
    }

    #[tauri::command]
    pub async fn record_v2_pattern(
        app_handle: tauri::AppHandle,
        dir: String,
        name: String,
        category: String,
        description: String,
        example_snippet: Option<String>,
        scope: String,
    ) -> Result<String, String> {
        let conn = memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        memory::PatternMemoryEngine::record_pattern(
            &conn,
            &name,
            &category,
            &description,
            example_snippet.as_deref(),
            &scope,
        )
    }

    #[tauri::command]
    pub async fn get_v2_constraints(
        app_handle: tauri::AppHandle,
        dir: String,
    ) -> Result<Vec<memory::MemoryConstraint>, String> {
        let conn = memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        memory::ConstraintMemoryEngine::get_active_constraints(&conn)
    }

    #[tauri::command]
    pub async fn add_v2_constraint(
        app_handle: tauri::AppHandle,
        dir: String,
        rule: String,
        reason: String,
        scope: String,
        severity: String,
    ) -> Result<String, String> {
        let conn = memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        memory::ConstraintMemoryEngine::add_constraint(&conn, &rule, &reason, &scope, &severity)
    }

    #[tauri::command]
    pub async fn get_v2_episodes(
        app_handle: tauri::AppHandle,
        dir: String,
    ) -> Result<Vec<memory::EpisodicRecord>, String> {
        let conn = memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        memory::EpisodicMemoryEngine::get_recent_episodes(&conn, 50)
    }

    #[tauri::command]
    pub async fn get_v2_decision_graph(
        app_handle: tauri::AppHandle,
        dir: String,
    ) -> Result<Vec<memory::DecisionNode>, String> {
        let conn = memory::schema::get_memory_db_connection(&app_handle, &dir)?;
        memory::DecisionGraphManager::get_decision_graph(&conn)
    }
}

// Session restore and password login converge here. Status refreshes must
// never start duplicate schedulers or replay the durable queue twice.
fn start_authenticated_runtime(app: &tauri::AppHandle) {
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        let app_handle = app.clone();
        agent::evo::supervisor::start(app_handle.clone());
        // Background Bug Hunter: watches the bus for loop/storm patterns
        // and persists findings. Non-blocking; must start after the bus.
        crate::agent::bug_hunter::init(&app_handle);

        // Warm the configured provider off the UI path: resolve its
        // endpoint/auth metadata into the provider cache and open one
        // pooled connection so the first turn does not pay DNS/TLS.
        // Fire-and-forget; a failure only costs the handshake the first
        // turn would have paid anyway.
        crate::provider_store::warm_provider(None);

        // Warm dictation off the UI path when the Parakeet model is
        // installed: the first partial must not wait on a cold 654 MB
        // session load. Fire-and-forget and non-fatal.
        if crate::dictation::status().ready {
            tauri::async_runtime::spawn(async {
                let warm = crate::dictation::dictation_warm().await;
                tracing::info!(
                    warmed = warm.warmed,
                    elapsed_ms = warm.warmup_ms,
                    "dictation warmup"
                );
            });
        }

        // Background learning workers (reflection, graph refresh, cleanup).
        let workers_started = std::time::Instant::now();
        let _workers = memory::workers::BackgroundWorkerSupervisor::start_all(app_handle.clone());
        tracing::info!(
            step = "memory::workers::start_all",
            elapsed_ms = workers_started.elapsed().as_millis() as u64,
            "setup step timing"
        );

        // Finish any thread deletion that was interrupted by a crash or a
        // hard shutdown before the durable queue can start a follow-up for
        // it. The tombstone makes this safe to run on every launch.
        crate::agent::harness::resume_pending_thread_deletions(&app_handle);

        // Restore follow-ups queued before the last shutdown. Promotion at
        // launch is consent-gated in `restore_pending_tasks`: only a queue
        // whose head was explicitly queued fresh auto-starts; other rows
        // stay queued until a later run drains them.
        let restore_started = std::time::Instant::now();
        crate::agent::harness::restore_pending_tasks(app_handle.clone());
        tracing::info!(
            step = "agent::harness::restore_pending_tasks",
            elapsed_ms = restore_started.elapsed().as_millis() as u64,
            "setup step timing"
        );

        // Background scheduler for recurring / daily / on-chat tasks.
        let scheduled_tasks_started = std::time::Instant::now();
        crate::scheduled_tasks::init(app_handle.clone());
        crate::agent::runtime_tasks::spawn_autonomy_scheduler(app_handle.clone());
        if let Err(error) = crate::agent::workspace_roots::load(&app_handle) {
            tracing::warn!("workspace roots load failed: {error}");
        }
        tracing::info!(
            step = "scheduled_tasks::init",
            elapsed_ms = scheduled_tasks_started.elapsed().as_millis() as u64,
            "setup step timing"
        );

        // MCP servers: connect everything in mcp.json on a background
        // thread (never blocking app start) and watch the file so saving
        // it hot-reloads the tool list.
        crate::mcp::start_background(app_handle.clone());

        // ── Start resource monitor ─────────────────────────────────
        let _resource_monitor_token = resource_limiter::start_resource_monitor(app_handle.clone());
    });
    if !LINK_STARTED.swap(true, std::sync::atomic::Ordering::AcqRel) {
        crate::network::aethlon_link::init(app);
    }
}

static LINK_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// Keep the login surface independent of Git credentials and relay pairing.
// Check each application invocation, including those from secondary windows.
fn account_required(
    dispatch: impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    move |invoke| {
        if matches!(
            invoke.message.command(),
            "aleph_auth_status" | "aleph_auth_sign_in" | "aleph_auth_sign_out"
        ) || aleph_auth::is_authenticated()
        {
            return dispatch(invoke);
        }
        invoke
            .resolver
            .reject("Sign in to Aleph to open your workspace.");
        true
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let started = std::time::Instant::now();
    // Normalize PATH before starting WebView2 or any background subprocesses.
    crate::proc::ensure_toolchain_paths();

    // Initialize structured logging
    logging::init();
    tracing::info!(
        "Haru Agentic Studio starting up (v{})",
        env!("CARGO_PKG_VERSION")
    );

    let builder = tauri::Builder::default()
        .manage(sessions::AppSessionState::new())
        .manage(parking_lot::Mutex::new(crate::mcp::McpManager::new()))
        .manage(zed_diagnostics::DiagnosticStore::new())
        .manage(zed_terminal::TerminalManager::new())
        .manage(memory::scheduler::MemoryScheduler::new())
        .manage(crew::CrewStreams::default())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updater::PendingUpdate::new())
        .setup(|app| {
            let setup_started = std::time::Instant::now();
            let app_handle = app.handle().clone();

            // -- First-run bootstrap ------------------------------------
            // Runs before any heavy init so the frontend can observe
            // `haru:first-run` as early as possible (config windows are
            // already live when setup executes).
            let is_first_run = first_run::ensure_first_run(&app_handle);
            if is_first_run {
                tracing::info!("first launch detected - bootstrap event emitted");
            }

            // Global event bus (harness / graph / background / daemon SSE).
            crate::event_bus::init(app_handle.clone());

            // App-handle registry used by the provider credential store and
            // permission rules — must be live before the user can save
            // providers in Settings (independent of any harness session).
            crate::agent::permission_store::register_app_handle(app_handle.clone());

            // Behaviour telemetry (agentic loop + Vanta only). Fire-and-forget:
            // a disabled or failed store never blocks setup or a run.
            crate::telemetry::init(&app_handle);

            // Supervision control plane: reconcile dispatches and watch swarm
            // completion events before the CLI or restored queue can start work.
            let supervision_started = std::time::Instant::now();
            crate::supervision::init(app_handle.clone());
            tracing::info!(
                step = "supervision::init",
                elapsed_ms = supervision_started.elapsed().as_millis() as u64,
                "setup step timing"
            );

            // The terminal CLI discovers this process through ~/.haru/daemon.json
            // and drives the same harness over the authenticated loopback API.
            let cli_bridge_started = std::time::Instant::now();
            crate::cli_bridge::init(&app_handle);
            tracing::info!(
                step = "cli_bridge::init",
                elapsed_ms = cli_bridge_started.elapsed().as_millis() as u64,
                "setup step timing"
            );

            // ── Global panic hook ──────────────────────────────────────
            // Catches any Rust panic and logs the full backtrace before
            // the app tears down. Also emits a `crash-imminent` event so
            // the frontend can show a recovery message on next launch.
            {
                let app_h = app_handle.clone();
                let default_hook = std::panic::take_hook();
                std::panic::set_hook(Box::new(move |info| {
                    let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
                        s.to_string()
                    } else if let Some(s) = info.payload().downcast_ref::<String>() {
                        s.clone()
                    } else {
                        "Unknown panic".to_string()
                    };
                    let location = info
                        .location()
                        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                        .unwrap_or_else(|| "unknown location".to_string());
                    tracing::error!(panic = %msg, location = %location, "FATAL PANIC");
                    crate::telemetry::record_panic();
                    let _ = app_h.emit(
                        "crash-imminent",
                        serde_json::json!({
                            "message": msg,
                            "location": location,
                        }),
                    );
                    default_hook(info);
                }));
            }

            // -- Start zed_terminal reap loop (emits terminal-exited:{id}) --
            zed_terminal::start_reap_loop(app_handle.clone());

            // System tray: closing the primary window hides Aleph to the tray
            // so the daemon, relay connector, remote console and running
            // agents keep working in the background.
            crate::tray::init(&app_handle);

            tracing::info!(
                elapsed_ms = setup_started.elapsed().as_millis() as u64,
                "Tauri setup complete"
            );

            // Background Thread: Stream System Metrics every 1000ms.
            //
            // Polls the global shutdown flag so the loop exits cleanly during
            // app teardown instead of racing the runtime to oblivion.
            std::thread::spawn(move || {
                use sysinfo::System;
                let _span = tracing::info_span!("metrics_stream").entered();
                tracing::info!("metrics thread started");
                // Only CPU and RAM are emitted; a full process inventory
                // duplicates the resource monitor's work at startup.
                let mut sys = System::new();
                while !shutdown::is_shutting_down() {
                    sys.refresh_cpu();
                    sys.refresh_memory();
                    let metrics = serde_json::json!({
                        "cpu": sys.global_cpu_info().cpu_usage(),
                        "memory": (sys.used_memory() / 1024 / 1024), // MB
                        "totalMemory": (sys.total_memory() / 1024 / 1024)
                    });
                    if app_handle.emit("sys-metrics", metrics).is_err() {
                        // The window/runtime is gone — stop emitting rather
                        // than spinning. This was a v0.1.0 leak source.
                        tracing::debug!("metrics emit failed, stopping thread");
                        break;
                    }
                    // Coarse 200ms slices so we observe shutdown quickly while
                    // still emitting once per second.
                    for _ in 0..5 {
                        if shutdown::is_shutting_down() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                }
                tracing::info!("metrics thread stopped");
            });

            Ok(())
        });

    // DevTools must NEVER be available in release builds. v0.1.0 left them on
    // permanently because of `tauri = { features = ["devtools"] }` in Cargo
    // and `"devtools": true` in tauri.conf.json. We can only neuter them at
    // runtime; the cargo feature stays for dev builds.
    #[cfg(debug_assertions)]
    {
        // Devtools are available; nothing to do — Tauri reads the conf.
    }
    #[cfg(not(debug_assertions))]
    {
        // No-op marker. The hardening pass for production should also remove
        // the `devtools` feature from Cargo.toml and the JSON flag, but doing
        // it here at least documents intent in code.
        tracing::info!("release build: devtools must be disabled in tauri.conf.json");
    }

    let app = builder
        .invoke_handler(account_required(tauri::generate_handler![
            aleph_auth::aleph_auth_status,
            aleph_auth::aleph_auth_sign_in,
            aleph_auth::aleph_auth_sign_out,
            aleph_cloud::aleph_cloud_request,
            aleph_cloud::aleph_cloud_events_start,
            aleph_cloud::aleph_cloud_events_stop,
            aleph_theme::aleph_theme_get,
            aleph_theme::aleph_theme_set,
            // opencode CLI integration (agent terminal in a PTY)
            opencode::opencode_resolve,
            opencode::opencode_launch,
            // Local, focused-app dictation (in-process sherpa-onnx; no cloud path)
            dictation::dictation_status,
            dictation::dictation_setup,
            dictation::dictation_update,
            dictation::dictation_remove,
            dictation::dictation_remove_legacy_whisper,
            dictation::dictation_save_settings,
            dictation::dictation_hex_models,
            dictation::dictation_hex_manage,
            dictation::dictation_warm,
            dictation::dictation_transcribe,
            dictation::dictation_partial,
            dictation::dictation_cancel,
            dictation_permissions::dictation_attach_permissions,
            // Spec-driven planning (large changes / new features only)
            planflow::planflow_classify,
            planflow::planflow_generate,
            planflow::planflow_list_tasks,
            planflow::planflow_save_tasks,
            planflow::planflow_queue_task,
            planflow::planflow_start_task,
            planflow::planflow_mark_task_done,
            planflow::planflow_execute,
            // Scheduled & regular-chat-triggered tasks
            scheduled_tasks::scheduled_tasks_list,
            scheduled_tasks::scheduled_tasks_create,
            scheduled_tasks::scheduled_tasks_toggle,
            scheduled_tasks::scheduled_tasks_delete,
            scheduled_tasks::scheduled_tasks_run_now,
            scheduled_tasks::scheduled_task_set_gate,
            scheduled_tasks::scheduled_tasks_create_automation,
            scheduled_tasks::scheduled_tasks_fire_event,
            scheduled_tasks::scheduled_tasks_webhook,
            scheduled_tasks::scheduled_tasks_history,
            // Crew: headless bots on a HARU server (token stays in Rust)
            crew::crew_get_settings,
            crew::crew_save_settings,
            crew::crew_clear_token,
            crew::crew_check,
            crew::crew_list_agents,
            crew::crew_create_agent,
            crew::crew_get_agent,
            crew::crew_update_agent,
            crew::crew_delete_agent,
            crew::crew_list_tasks,
            crew::crew_send_task,
            crew::crew_cancel_task,
            crew::crew_list_triggers,
            crew::crew_create_trigger,
            crew::crew_update_trigger,
            crew::crew_delete_trigger,
            crew::crew_fire_trigger,
            crew::crew_subscribe_events,
            crew::crew_unsubscribe_events,
            crew::crew_sync_local_bot,
            agent::crew_memory::crew_memory_list,
            agent::crew_memory::crew_memory_remember,
            agent::crew_memory::crew_memory_forget,
            agent::crew_memory::crew_memory_recall,
            agent::crew_memory::crew_memory_journal,
            agent::crew_memory::crew_memory_undo,
            agent::crew_audit::crew_audit_list,
            agent::crew_collab::crew_room_create,
            agent::crew_collab::crew_room_list,
            agent::crew_collab::crew_room_add_member,
            agent::crew_collab::crew_room_messages,
            agent::crew_collab::crew_message_send,
            agent::crew_collab::crew_artifact_create,
            agent::crew_collab::crew_artifact_list,
            agent::crew_collab::crew_group_goal_create,
            agent::crew_collab::crew_group_goal_list,
            agent::crew_collab::crew_group_goal_update_status,
            agent::crew_admin::crew_profile_export,
            agent::crew_admin::crew_profile_import,
            agent::crew_admin::crew_backup_export,
            agent::crew_admin::crew_backup_import,
            agent::crew_admin::crew_diagnostics,
            connectors::connector_kinds,
            connectors::connector_list,
            connectors::connector_create,
            connectors::connector_update,
            connectors::connector_delete,
            connectors::connector_set_secret,
            connectors::connector_test,
            connectors::connector_call,
            connectors::connector_audit_list,
            artifacts::artifact_list,
            artifacts::artifact_get,
            artifacts::artifact_create,
            artifacts::artifact_update,
            artifacts::artifact_patch,
            artifacts::artifact_link,
            artifacts::artifact_export,
            artifacts::artifact_restore,
            artifacts::artifact_versions,
            artifacts::artifact_delete,
            artifacts::artifact_execute,
            agent::runtime_tasks::runtime_task_create,
            agent::runtime_tasks::runtime_task_update,
            agent::runtime_tasks::runtime_task_list,
            agent::runtime_tasks::runtime_task_delete,
            agent::runtime_tasks::runtime_task_add_dependency,
            agent::runtime_tasks::runtime_task_ready,
            agent::runtime_tasks::runtime_task_complete,
            agent::runtime_tasks::runtime_task_fail,
            agent::runtime_tasks::runtime_task_sync,
            agent::runtime_tasks::runtime_autonomy_start,
            agent::runtime_tasks::runtime_autonomy_list,
            agent::runtime_tasks::runtime_autonomy_set_status,
            agent::runtime_tasks::runtime_autonomy_status,
            agent::runtime_tasks::runtime_autonomy_events,
            agent::capabilities::capability_list,
            agent::capabilities::capability_get,
            agent::capabilities::capability_create,
            agent::capabilities::capability_update,
            agent::capabilities::capability_validate,
            agent::capabilities::capability_promote,
            agent::capabilities::capability_set_status,
            agent::capabilities::capability_run,
            agent::capabilities::capability_versions,
            agent::capabilities::capability_rollback,
            agent::capabilities::capability_export,
            agent::capabilities::capability_delete,
            agent::crew_team::crew_team_create,
            agent::crew_team::crew_team_list,
            agent::crew_team::crew_team_update_member,
            agent::crew_team::crew_team_delete,
            agent::crew_team::crew_assignment_create,
            agent::crew_team::crew_assignment_list,
            agent::crew_team::crew_assignment_update,
            agent::crew_team::crew_assignment_run,
            agent::crew_team::crew_assignment_sync,
            agent::crew_team::crew_assignment_cancel,
            agent::crew_team::crew_assignment_tree,
            agent::crew_team::crew_shared_experience_add,
            agent::crew_team::crew_shared_experience_list,
            agent::cloud_runtime::git_trigger_create,
            agent::cloud_runtime::git_trigger_list,
            agent::cloud_runtime::git_trigger_update,
            agent::cloud_runtime::git_trigger_delete,
            agent::cloud_runtime::git_trigger_runs,
            agent::cloud_runtime::git_trigger_fire,
            agent::cloud_runtime::git_trigger_install_hook,
            agent::cloud_runtime::cloud_worker_create,
            agent::cloud_runtime::cloud_worker_list,
            agent::cloud_runtime::cloud_worker_update,
            agent::cloud_runtime::cloud_worker_delete,
            agent::cloud_runtime::cloud_worker_test,
            agent::cloud_runtime::cloud_worker_dispatch_bot,
            agent::cloud_runtime::cloud_worker_deploy_bot,
            agent::cloud_runtime::cloud_worker_dispatches,
            agent::cloud_runtime::cloud_worker_sync_dispatch,
            agent::simulation::simulation_gate,
            agent::simulation::simulation_plan,
            agent::simulation::simulation_start,
            agent::simulation::simulation_get,
            agent::simulation::simulation_list,
            agent::simulation::simulation_select,
            agent::simulation::simulation_cancel,
            agent::simulation::simulation_prune,
            agent::crew_rooms::room_create,
            agent::crew_rooms::room_list,
            agent::crew_rooms::room_get,
            agent::crew_rooms::room_update,
            agent::crew_rooms::room_settings_update,
            agent::crew_rooms::room_add_member,
            agent::crew_rooms::room_member_update,
            agent::crew_rooms::room_remove_member,
            agent::crew_rooms::room_send_message,
            agent::crew_rooms::room_events,
            agent::crew_rooms::room_tasks,
            agent::crew_rooms::room_task_create,
            agent::crew_rooms::room_task_update,
            agent::crew_rooms::room_delegate,
            agent::crew_rooms::room_verify,
            agent::crew_rooms::room_complete,
            agent::crew_rooms::room_cancel,
            agent::crew_rooms::room_changes_refresh,
            agent::crew_rooms::room_artifact_attach,
            agent::crew_rooms::room_artifact_detach,
            agent::crew_rooms::room_artifacts,
            // Terminal sessions & WSL
            sessions::create_session,
            sessions::start_session_reader,
            sessions::write_to_session,
            sessions::resize_session,
            sessions::close_session,
            sessions::discover_wsl_distros,
            commands::list_wsl_distros_cmd,
            commands::run_code_mode_script,
            // Enhanced terminal commands (Zed-inspired)
            zed_terminal::tauri_adapter::terminal_create,
            zed_terminal::tauri_adapter::terminal_write,
            zed_terminal::tauri_adapter::terminal_resize,
            zed_terminal::tauri_adapter::terminal_kill,
            zed_terminal::tauri_adapter::terminal_get_lines,
            zed_terminal::tauri_adapter::terminal_search,
            zed_terminal::tauri_adapter::terminal_list,
            // Task manager (terminals + background jobs + chat background commands)
            pty::tasks::haru_task_list,
            // OSC 133 prompt marks for the live shell (command decorations + exit codes)
            pty::shell_integration::pty_enable_shell_integration,
            // Terminal session records: what a terminal is when written down
            sessions::save_terminal_session,
            sessions::load_terminal_sessions,
            sessions::delete_terminal_session,
            sessions::touch_terminal_session_cwd,
            commands::mcp_connect_server_cmd,
            commands::mcp_test_server_cmd,
            commands::mcp_reload_all_cmd,
            commands::mcp_list_servers_cmd,
            commands::mcp_disconnect_server_cmd,
            commands::mcp_save_server_cmd,
            commands::mcp_remove_server_cmd,
            commands::mcp_list_details_cmd,
            commands::mcp_list_tools_cmd,
            commands::reload_skills_cmd,
            // Config
            get_config,
            set_config,
            save_state_snapshot,
            get_state_snapshot,
            // File system
            list_directory,
            read_file,
            // Docker
            get_docker_containers,
            docker_images,
            docker_disk_usage,
            docker_cleanup,
            docker_container_action,
            docker_container_stats,
            docker_container_logs,
            docker_networks,
            docker_volumes,
            docker_compose_services,
            // System
            check_system_dependencies,
            detect_available_shells,
            detect_localhost_ports,
            probe_loopback_preview,
            detect_localhost_ports_detailed,
            kill_port_owner,
            // Git - status & files
            git_status,
            git_is_repo,
            resolve_dir,
            git_file_list,
            git_stage_file,
            git_stage_all,
            git_unstage_file,
            git_discard_file,
            git_commit,
            git_checkout_branch,
            git_create_branch,
            git_diff,
            git_branches,
            git_log,
            git_log_rich,
            git_stash,
            // Git - remote operations
            git_push,
            git_pull,
            git_fetch,
            git_remotes,
            // Git - power user ops
            git_cherry_pick,
            git_merge_branch,
            git_rebase_branch,
            git_delete_branch,
            git_rename_branch,
            git_remote_add,
            git_remote_remove,
            git_reset,
            git_create_tag,
            git_remote_branches,
            git_tags,
            git_apply_patch,
            // Git - merge conflicts (detect, settle a region, accept a side)
            git::conflicts::tauri_adapter::git_conflicts,
            git::conflicts::tauri_adapter::git_resolve_conflict_region,
            git::conflicts::tauri_adapter::git_resolve_conflict_file,
            // Git - Zed-powered enhanced commands
            zed_git::tauri_adapter::git_blame,
            zed_git::tauri_adapter::git_stash_list,
            zed_git::tauri_adapter::git_stash_save,
            zed_git::tauri_adapter::git_stash_apply,
            zed_git::tauri_adapter::git_stash_drop,
            zed_git::tauri_adapter::git_fetch_remotes,
            zed_git::tauri_adapter::git_list_prs,
            zed_git::tauri_adapter::git_create_pr,
            zed_git::tauri_adapter::git_post_pr_review_comments,
            // SCM — multi-repo discovery, commit graph, hunks, credentials, GitHub/Origin PRs
            scm::commands::scm_list_repositories,
            scm::commands::scm_discover_repositories,
            scm::commands::scm_add_repository,
            scm::commands::scm_remove_repository,
            scm::commands::scm_pin_repository,
            scm::commands::scm_list_authorized_roots,
            scm::commands::scm_authorize_directory,
            scm::commands::scm_remove_authorized_directory,
            scm::commands::scm_commit_graph,
            scm::commands::scm_commit_detail,
            scm::commands::scm_commit_file_diff,
            scm::commands::scm_changed_files,
            scm::commands::scm_file_diff,
            scm::commands::scm_apply_hunk,
            scm::commands::scm_stage_file,
            scm::commands::scm_unstage_file,
            scm::commands::scm_stage_all,
            scm::commands::scm_unstage_all,
            scm::commands::scm_discard_file,
            scm::commands::scm_commit,
            scm::commands::scm_fetch,
            scm::commands::scm_pull,
            scm::commands::scm_push,
            scm::commands::scm_navigation_counts,
            scm::commands::scm_branches,
            scm::commands::scm_create_branch,
            scm::commands::scm_checkout,
            scm::commands::scm_checkout_remote,
            scm::commands::scm_delete_branch,
            scm::commands::scm_rename_branch,
            scm::commands::scm_merge_branch,
            scm::commands::scm_rebase_branch,
            scm::commands::scm_cherry_pick,
            scm::commands::scm_revert_commit,
            scm::commands::scm_abort_operation,
            scm::commands::scm_stashes,
            scm::commands::scm_stash_save,
            scm::commands::scm_stash_apply,
            scm::commands::scm_stash_pop,
            scm::commands::scm_stash_drop,
            scm::commands::scm_tags,
            scm::commands::scm_create_tag,
            scm::commands::scm_delete_tag,
            scm::commands::scm_push_tag,
            scm::commands::scm_worktrees,
            scm::commands::scm_add_worktree,
            scm::commands::scm_remove_worktree,
            scm::commands::scm_prune_worktrees,
            scm::commands::scm_remotes,
            scm::commands::scm_add_remote,
            scm::commands::scm_remove_remote,
            scm::commands::scm_file_history,
            scm::commands::scm_line_history,
            scm::commands::scm_previous_revision,
            scm::commands::scm_compare_branches,
            scm::commands::scm_list_provider_connections,
            scm::commands::scm_auth_status,
            scm::commands::scm_detect_ssh_keys,
            scm::commands::scm_save_provider_connection,
            scm::commands::scm_delete_provider_connection,
            scm::commands::scm_github_oauth_config,
            scm::commands::scm_github_oauth_set_config,
            scm::commands::scm_github_oauth_clear_config,
            scm::commands::scm_github_device_start,
            scm::commands::scm_github_device_poll,
            scm::commands::scm_origin_login,
            scm::commands::scm_list_pull_requests,
            scm::commands::scm_get_pull_request,
            scm::commands::scm_create_pull_request,
            scm::commands::scm_review_pull_request,
            scm::commands::scm_comment_pull_request,
            scm::commands::scm_merge_pull_request,
            scm::commands::scm_merge_proof,
            open_external_url,
            // Resource management
            resource_limiter::get_resource_report,
            resource_limiter::get_resource_summary,
            resource_limiter::set_resource_limits,
            // Logging
            logging::get_recent_logs,
            logging::cleanup_old_logs,
            storage::storage_report,
            storage::storage_clean,
            frontend_logs::log_frontend_error,
            frontend_logs::get_frontend_errors,
            frontend_logs::clear_frontend_errors,
            frontend_logs::get_log_file_path,
            // User-installed fonts (copied into <app_data>/fonts, never the repo)
            fonts::font_list,
            fonts::font_install,
            fonts::font_remove,
            fonts::font_face,
            // Custom theme files (import / export a .json the user picked)
            read_user_json_file,
            write_user_json_file,
            // FS ops (editor save, file viewer, run-file)
            fs_ops::fs_write_file,
            fs_ops::fs_run_file,
            fs_ops::viewer_kind,
            fs_ops::viewer_read_chunk,
            // Classified text read (encoding / line ending / BOM / mtime, or an
            // actionable refusal). Additive: `read_file` above is unchanged for
            // search and harness sync, which want a bare string.
            fs_ops::fs_read_text,
            // Workspace-wide files: listing, search & replace, CRUD, edits
            indexer::ws_files::workspace_files,
            ws_search::workspace_search,
            ws_search::workspace_search_start,
            ws_search::workspace_search_cancel,
            ws_search::workspace_search_capabilities,
            ws_search::workspace_replace,
            fs_ops::fs_create_file,
            fs_ops::fs_create_dir,
            fs_ops::fs_rename_path,
            fs_ops::fs_delete_path,
            fs_ops::fs_exists,
            workspace_edit::apply_workspace_edit,
            // tasks (.haru/tasks.json)
            task_defs::tasks_load,
            task_defs::tasks_save,
            task_defs::tasks_run,
            // Chat history & repo context
            db::save_chat_message,
            db::get_chat_history,
            db::update_chat_message,
            db::save_memory_item,
            db::get_all_memory,
            db::delete_memory_item,
            db::clear_chat_history,
            db::run_command_background,
            repo_context::generate_repo_context,
            // Durable Sessions
            save_session_meta,
            delete_session_from_store,
            load_persisted_sessions,
            // Memory RAG
            search_memory_semantic,
            format_memory_for_prompt,
            reindex_memory,
            // Context Compaction
            save_context_entry,
            estimate_token_count,
            // Project favicon for the sidebar glyph (falls back to the initial)
            project_icon::project_icon,
            // Agent file tools (fast, chunked, no 2MB cap)
            agent_tools::agent_read_file,
            agent_tools::agent_read_lines,
            agent_tools::agent_grep,
            agent_tools::agent_list_dir,
            agent_tools::agent_find_files,
            // Indexing and Search
            indexer::start_indexing,
            indexer::ensure_project_indexing,
            indexer::stop_indexing,
            indexer::get_indexing_status,
            indexer::get_indexing_status_detail,
            indexer::set_active_file,
            indexer::get_index_ignore,
            indexer::save_index_ignore,
            indexer::search_workspace,
            indexer::indexer_stats,
            indexer::indexer_dump,
            retrieval::retrieve_context,
            retrieval::plan_task,
            retrieval::executor::execute_step,
            run_workspace_validation,
            quality::quality_check,
            quality::quality_baseline_update,
            create_workspace_snapshot,
            restore_workspace_snapshot,
            dry_run_patch_preview,
            apply_search_replace_patch,
            history::get_command_history,
            history::add_command_to_history,
            history::get_history_suggestions,
            // Orchestrator (agent execution loop)
            orchestrator::command::run_orchestrated_plan,
            orchestrator::roster::orchestration_roster,
            orchestrator::roster::orchestration_plan,
            // Memory module
            memory::knowledge::store_knowledge_fact,
            memory::knowledge::get_knowledge_fact,
            memory::knowledge::list_knowledge_facts,
            memory::knowledge::search_knowledge,
            memory::knowledge::delete_knowledge_fact,
            memory::planning::find_similar_plans,
            memory::planning::list_plans,
            memory::decision::store_decision,
            memory::decision::get_decisions,
            memory::execution::record_execution,
            memory::conversation::list_conversation_summaries,
            memory::retrieval::get_memory_overview,
            memory::retrieval::search_all_memory,
            memory::graph_engine::get_memory_graph,
            // Cost management
            cost::get_context_usage_log,
            cost::get_cost_summary,
            cost::get_budget_status,
            cost::set_cost_budget,
            cost::get_cost_daily_summary,
            // Impact analysis
            indexer::get_impact_analysis,
            indexer::get_dependency_map,
            // LSP (Language Server Protocol)
            lsp::lsp_start,
            lsp::lsp_set_auto_install_allowed,
            lsp::lsp_send_notification,
            lsp::lsp_send_request,
            lsp::lsp_list,
            lsp::lsp_stop,
            lsp::lsp_get_default_configs,
            lsp::lsp_hover,
            lsp::lsp_goto_definition,
            lsp::lsp_find_references,
            // Read-only LSP actions for the agent window's file viewer. Resolves
            // through the same process-wide manager as the editor and the
            // agent's `lsp_*` tools, scoped to the thread's checkout.
            lsp::agent_lsp_view,
            // Which prerequisite binaries are actually on PATH. A prerequisite in
            // the support manifest is a claim; this is the check that keeps the
            // UI from stating a toolchain is absent when it is not.
            lsp::lsp_probe_binaries,
            lsp::lsp_doctor,
            // LSP registry (custom servers, enable toggles, hot reload)
            lsp::registry::lsp_save_custom_server,
            lsp::registry::lsp_remove_custom_server,
            lsp::registry::lsp_set_enabled,
            lsp::registry::lsp_list_servers,
            lsp::registry::lsp_reload_config,
            lsp::registry::lsp_check_binary,
            lsp::registry::lsp_watch_dir,
            lsp::registry::lsp_unwatch_dir,
            lsp::registry::lsp_sync_file,
            // Declarative extensions (v1). A folder under `~/.haru/extensions/`
            // with an `extension.json` and no executable code; the LSP servers it
            // contributes appear in `lsp_list_servers` above like any other.
            extensions::extensions_list,
            extensions::extensions_get,
            extensions::extensions_set_enabled,
            extensions::extensions_uninstall,
            extensions::extensions_contributions,
            // LSP auto-install (static recipes + streaming installer)
            lsp::install::lsp_install_recipes,
            lsp::install::lsp_install_server,
            // Managed LSP runtimes (Node + server packages, verified downloads)
            lsp::managed::lsp_runtime_info,
            lsp::managed::lsp_managed_catalog,
            lsp::managed::lsp_resolve_binary,
            // Private npm prefix install (records the resolved absolute path so a
            // successful install is visible to the UI)
            lsp::managed::npm::lsp_install_private,
            // LSP support manifest (missing-language registry + install/prereq facts)
            lsp_support::lsp_extra_configs,
            lsp_support::lsp_support_manifest,
            // Enhanced LSP (Zed-derived)
            zed_lsp::tauri_adapter::lsp_code_actions,
            zed_lsp::tauri_adapter::lsp_apply_code_action,
            zed_lsp::tauri_adapter::lsp_completion,
            zed_lsp::tauri_adapter::lsp_signature_help,
            zed_lsp::tauri_adapter::lsp_format,
            zed_lsp::tauri_adapter::lsp_format_range,
            zed_lsp::tauri_adapter::lsp_rename,
            zed_lsp::tauri_adapter::lsp_document_symbols,
            // Editor code lens (index-derived reference metrics) + range-shaped
            // source actions (extract / inline), which the zero-width
            // `lsp_code_actions` cannot express.
            code_lens::get_code_lens_metrics,
            code_actions::lsp_apply_source_action,
            // Feature flags & Mermaid
            get_feature_flags,
            render_mermaid_svg,
            start_headless_daemon,
            agent_web_search,
            // Project management
            projects::list_projects,
            projects::add_project,
            projects::default_workspace,
            projects::remove_project,
            projects::set_project_trusted,
            projects::update_project_timestamp,
            // Database explorer
            database::db_list_profiles,
            database::db_save_profile,
            database::db_delete_profile,
            database::db_open,
            database::db_schema,
            database::db_close,
            database::db_query,
            database::db_test_profile,
            // DevOps: CI, SSH and tunnels
            devops::github_actions_repo,
            devops::github_actions_runs,
            devops::ssh_test,
            devops::ssh_exec,
            devops::ssh_list_dir,
            devops::ssh_read_file,
            devops::ssh_write_file,
            devops::ssh_tunnel_start,
            devops::ssh_tunnel_list,
            devops::ssh_tunnel_stop,
            // Editor AI actions
            editor_ai::ai_edit_run,
            // AI provider test
            test_ai_provider,
            // Agent file tools (read/grep/list/find/write — sandbox-scoped)
            agent_tools::agent_write_file,
            // Background command lifecycle
            db::chat::kill_background_command,
            // Swarm v2 — DAG orchestration over the sub-agent runner
            swarm::commands::swarm_dag_define,
            swarm::commands::swarm_dag_execute,
            swarm::commands::swarm_dag_status,
            swarm::commands::swarm_dag_list,
            swarm::commands::swarm_dag_cancel,
            // Sub-agent context + full backend runs
            swarm::commands::swarm_build_sub_agent_context,
            swarm::commands::swarm_run_sub_agent,
            swarm::commands::swarm_llm_turn,
            swarm::commands::swarm_get_sub_agent_task,
            swarm::commands::swarm_get_sub_agent_result,
            swarm::commands::swarm_get_sub_agent_transcript,
            swarm::commands::swarm_list_sub_agent_tasks,
            swarm::commands::swarm_commit_sub_agent_memory,
            // Sub-agent worker control (pause / resume / cancel a live run)
            swarm::commands::swarm_pause_sub_agent,
            swarm::commands::swarm_resume_sub_agent,
            swarm::commands::swarm_cancel_sub_agent,
            swarm::commands::swarm_steer_sub_agent,
            // Persistent device bots: named agents with their own thread and provider
            agent::bots::bot_list,
            agent::bots::bot_create,
            agent::bots::bot_update,
            agent::bots::bot_delete,
            agent::bots::bot_thread_model_get,
            agent::bots::bot_thread_model_set,
            agent::bots::bot_run,
            agent::bots::bot_tasks,
            agent::bots::bot_cancel_task,
            agent::bots::bot_retry_task,
            agent::bots::bot_task_status,
            // Harness world state (situation awareness bus)
            world::world_get_state,
            world::world_awareness,
            // Behaviour telemetry: agentic loop + Vanta only, hashed ids.
            telemetry::telemetry_status,
            telemetry::telemetry_summary,
            telemetry::telemetry_runs,
            telemetry::telemetry_events,
            telemetry::telemetry_set_enabled,
            telemetry::telemetry_clear,
            telemetry::telemetry_feedback,
            // Background Bug Hunter findings (loop / storm detector).
            agent::bug_hunter::bug_hunter_list,
            agent::bug_hunter::bug_hunter_dismiss,
            agent::bug_hunter::bug_hunter_clear,
            agent::bug_hunter::bug_hunter_scan,
            agent::bug_hunter::bug_hunter_setup,
            agent::bug_hunter::bug_hunter_state,
            agent::bug_hunter::bug_hunter_set_enabled,
            vanta::commands::vanta_world_state,
            vanta::commands::vanta_bootstrap,
            vanta::commands::vanta_reindex,
            vanta::commands::vanta_shutdown,
            vanta::commands::vanta_index_stats,
            vanta::commands::vanta_impact,
            vanta::commands::vanta_recent_events,
            vanta::commands::vanta_claims,
            vanta::commands::vanta_notes_list,
            vanta::commands::vanta_notes_sync,
            // Graph panel notes: shared pins the person and the agent both write
            vanta::commands::graph_notes_list,
            vanta::commands::graph_note_add,
            vanta::commands::graph_note_status,
            vanta::commands::graph_note_delete,
            vanta::commands::vanta_memory_tree,
            vanta::commands::vanta_memory_recall,
            vanta::commands::vanta_context,
            vanta::commands::vanta_capabilities,
            // The inspector window's read surface. Read-only and debug, which is
            // why it is registered next to the commands rather than in `graph`:
            // the harness does not call these, the window does.
            vanta::viewer::vanta_viewer_projects,
            vanta::viewer::vanta_viewer_merkle,
            vanta::viewer::vanta_viewer_fingerprints,
            vanta::viewer::vanta_viewer_file,
            vanta::viewer::vanta_viewer_symbol_edges,
            vanta::viewer::vanta_viewer_symbol_graph,
            vanta::viewer::vanta_viewer_adjacency,
            vanta::viewer::vanta_viewer_hotspots,
            vanta::viewer::vanta_viewer_file_adjacency,
            vanta::viewer::vanta_viewer_blast,
            vanta::universe::vanta_universe_snapshot,
            vanta::universe::vanta_universe_repo_graph,
            vanta::universe::vanta_universe_search,
            vanta::universe::vanta_universe_inspector,
            vanta::universe::vanta_universe_trace_path,
            vanta::universe::vanta_universe_blast_impact,
            vanta::universe::vanta_universe_save_layout,
            vanta::universe::vanta_universe_bookmarks_list,
            vanta::universe::vanta_universe_bookmark_save,
            vanta::universe::vanta_universe_bookmark_delete,
            vanta::universe::vanta_universe_trigger_index,
            // Saved permission rules + agent edit revert
            agent::permission_store::commands::permission_save_rule,
            agent::permission_store::commands::permission_list_rules,
            agent::permission_store::commands::permission_remove_rule,
            agent::hub_store::hub_context_get,
            agent::hub_store::hub_context_set,
            agent::workspace_roots::workspace_roots_snapshot,
            agent::workspace_roots::workspace_root_add,
            agent::workspace_roots::workspace_root_remove,
            agent::workspace_roots::workspace_full_access_set,
            agent::permissions::permission_pending_approvals,
            agent::permissions::permission_set_require_approval,
            agent::permissions::permission_get_require_approval,
            agent::revert::commands::harness_revert,
            agent::revert::commands::harness_snapshot_sources,
            // Prototype workspace (components under .haru/components). The
            // five commands below are distinct from the HTML prototype store
            // in `prototypes::*`; both groups are intentionally registered.
            prototype::prototype_component_context,
            prototype::prototype_search_components,
            prototype::prototype_plan_patch,
            prototype::prototype_apply_patch,
            prototype::prototype_validate,
            prototypes::prototype_list,
            prototypes::prototype_read,
            prototypes::prototype_delete,
            components::component_list,
            components::component_read,
            components::component_preview_document,
            components::component_delete,
            chrome_import::chrome_bookmarks,
            agent::checkpoints::harness_checkpoint_create,
            agent::checkpoints::harness_checkpoint_list,
            agent::checkpoints::harness_checkpoint_restore,
            agent::checkpoints::harness_checkpoint_delete,
            agent::checkpoints::harness_checkpoint_diff,
            agent::markers::harness_thread_marker_add,
            agent::markers::harness_thread_marker_list,
            agent::goals::harness_thread_goal_get,
            agent::goals::harness_thread_goal_set,
            agent::dynamic_goal::harness_dynamic_goal_get,
            agent::dynamic_goal::harness_dynamic_goal_history,
            agent::todos::todo_list,
            agent::evo::evo_status,
            agent::evo::evo_history,
            agent::evo::evo_strategies,
            agent::evo::evo_episodes,
            agent::evo::evo_evolve,
            agent::evo::evo_rollback,
            agent::evo::evo_skills,
            agent::evo::evo_share_skill,
            agent::evo::evo_evaluate,
            agent::evo::evo_record_outcome,
            agent::evo::evo_lessons,
            agent::evo::evo_bandit_report,
            agent::evo::evo_promote_arm,
            agent::evo::evo_crossover,
            agent::evo::evo_selections,
            agent::evo::evo_canary_start,
            agent::evo::evo_canary_stop,
            agent::evo::evo_canary,
            agent::evo::evo_supervisor_tick,
            agent::evo::evo_intelligence,
            agent::evo::evo_proposals,
            agent::evo::evo_proposal_decide,
            agent::evo::evo_cross_project_sharing,
            agent::evo::evo_supervisor_tick_all,
            agent::evo::evo_supervisor_control,
            agent::evo::evo_generation_plan,
            first_run::setup_state_get,
            first_run::setup_step_set,
            first_run::setup_complete,
            first_run::setup_reset,
            secrets_store::secrets_list,
            secrets_store::secrets_set,
            secrets_store::secrets_delete,
            secrets_store::secrets_reveal,
            secrets_store::secrets_import_env,
            secrets_store::secrets_env_keys,
            secrets_store::secrets_env_files,
            secrets_store::secrets_env_file_read,
            secrets_store::secrets_env_file_write,
            // Remote SSH servers and their encrypted credentials
            remote_servers::remote_server_list,
            remote_servers::remote_ssh_config_discover,
            remote_servers::remote_ssh_config_import,
            remote_servers::remote_server_save,
            remote_servers::remote_server_delete,
            remote_servers::remote_server_store_credential,
            remote_servers::remote_server_clear_credential,
            remote_servers::remote_server_trust,
            remote_servers::remote_server_test,
            remote_servers::remote_sftp_list,
            remote_servers::remote_sftp_download,
            remote_servers::remote_sftp_upload,
            remote_servers::remote_sftp_mkdir,
            remote_servers::remote_sftp_remove,
            remote_servers::remote_forward_start,
            remote_servers::remote_forward_list,
            remote_servers::remote_forward_stop,
            // Unified provider credentials
            provider_store::commands::provider_set,
            provider_store::commands::provider_get,
            provider_store::commands::provider_set_model,
            provider_store::commands::provider_defaults,
            provider_store::commands::provider_list,
            provider_store::commands::provider_discover_local,
            provider_store::commands::provider_get_key,
            provider_store::commands::provider_clear,
            provider_store::commands::provider_save_config,
            provider_store::commands::provider_list_models,
            provider_store::commands::provider_test,
            provider_store::commands::warm_provider,
            provider_store::commands::provider_detect,
            // OpenCode account sign-in (device OAuth) and model catalog
            opencode_auth::opencode_auth_start,
            opencode_auth::opencode_auth_poll,
            opencode_auth::opencode_auth_status,
            opencode_auth::opencode_usage_limits,
            opencode_auth::opencode_auth_logout,
            // Unified provider account linking (one real driver: OpenCode device)
            provider_auth_service::provider_auth_status,
            provider_auth_service::provider_auth_start,
            provider_auth_service::provider_auth_poll,
            provider_auth_service::provider_auth_respond,
            provider_auth_service::provider_auth_cancel,
            provider_auth_service::provider_auth_logout,
            // Reuse a provider login already on this computer (first run)
            provider_auth_discovery::provider_discover_existing,
            provider_auth_discovery::provider_import_existing,
            // Daemon status (headless HTTP + SSE server)
            network::daemon::daemon_status,
            // Remote/server mode: authenticated API, pairing, browser console
            network::remote::remote_server_start,
            network::remote::remote_server_stop,
            network::remote::remote_server_status,
            network::remote::remote_pair_create,
            network::remote::remote_pair_list,
            network::remote::remote_pair_revoke,
            // Aleph account device linking (dashboard approval + Aethlon Connect tunnel)
            network::aethlon_link::aethlon_link_begin,
            network::aethlon_link::aethlon_link_poll,
            network::aethlon_link::aethlon_link_status,
            network::aethlon_link::aethlon_link_cancel,
            network::aethlon_link::aethlon_unlink,
            network::cloud_sync::cloud_sync_status_cmd,
            network::cloud_sync::cloud_sync_snapshot,
            network::cloud_sync::cloud_sync_push,
            network::cloud_sync::cloud_sync_pull,
            // Repo snapshot (context built once, persisted, reused)
            retrieval::repo_snapshot::build_repo_snapshot_cmd,
            retrieval::repo_snapshot::get_repo_snapshot_cmd,
            retrieval::repo_snapshot::invalidate_repo_snapshot_cmd,
            // Agent harness (Rust agentic loop + workflow kernel)
            agent::harness::harness_start_session,
            agent::harness::harness_start_task,
            agent::harness::harness_attachment_preview,
            agent::attachments::harness_attachment_import,
            agent::attachments::harness_attachment_import_bytes,
            agent::harness::harness_send_steer,
            agent::harness::harness_abort,
            agent::harness::harness_list_queue,
            agent::harness::harness_cancel_queued,
            agent::harness::harness_recover_turns,
            agent::harness::harness_resume_interrupted_turn,
            event_bus::harness_bus_events_since,
            event_bus::harness_bus_latest_seq,
            agent::worktree::harness_worktree_create,
            agent::worktree::harness_worktree_get,
            agent::worktree::harness_worktree_list,
            agent::worktree::harness_worktree_remove,
            agent::worktree::harness_thread_diff,
            agent::worktree::harness_thread_diff_file,
            agent::worktree::harness_thread_pr_body,
            agent::worktree::harness_review_checks,
            agent::worktree::harness_worktree_merge_back,
            agent::worktree::harness_worktree_continue_merge,
            agent::worktree::harness_worktree_abort_merge,
            supervision::supervision_create_task,
            supervision::supervision_board,
            supervision::supervision_cancel_task,
            supervision::supervision_inbox,
            supervision::supervision_dispatch,
            supervision::supervision_pause_worker,
            supervision::supervision_resume_worker,
            supervision::supervision_send_message,
            supervision::supervision_request_gate,
            supervision::supervision_resolve_gate,
            supervision::supervision_worker_done,
            agent::harness::harness_get_session,
            agent::harness::harness_list_sessions,
            agent::harness::harness_list_sessions_for_cleanup,
            agent::harness::harness_thread_delete,
            agent::harness::harness_approve_plan,
            agent::harness::harness_reject_plan,
            agent::harness::harness_respond_approval,
            agent::harness::harness_project_thread,
            agent::harness::harness_history,
            agent::harness::harness_turn_states,
            agent::harness::harness_context_report,
            agent::instructions::agent_instructions_get,
            agent::instructions::agent_instructions_set,
            // Explicit durable runs / turn items (projected from sessions)
            agent::runs::harness_thread_runs,
            agent::runs::harness_run_items,
            agent::runs::harness_runs_backfill,
            // Design mode: click-to-inspect browser preview
            agent::design_mode::design_preview_open,
            agent::design_mode::design_preview_close,
            agent::design_mode::design_preview_status,
            agent::design_mode::design_preview_set_picker,
            agent::design_mode::design_preview_poll,
            agent::browser_preview::browser_preview_open,
            agent::browser_preview::browser_preview_close,
            agent::browser_preview::browser_preview_status,
            // Real Chromium webview embedded in the Browser dock
            agent::browser_inline::browser_inline_open,
            agent::browser_inline::browser_inline_bounds,
            agent::browser_inline::browser_inline_navigate,
            agent::browser_inline::browser_inline_reload,
            agent::browser_inline::browser_inline_close,
            agent::browser_inline::browser_inline_status,
            agent::browser_inline::browser_inline_set_picker,
            agent::browser_inline::browser_inline_poll,
            agent::browser_inline::browser_inline_set_visible,
            agent::browser_inline::browser_inline_screenshot,
            agent::browser_inline::browser_inline_snapshot_html,
            // The agent's own browser (capability-less webview driven by Rust)
            agent::browser_agent::browser_agent_open,
            agent::browser_agent::browser_install_preview_picker,
            agent::browser_agent::browser_agent_tabs,
            agent::browser_agent::browser_agent_screenshot,
            agent::browser_agent::browser_agent_screenshot_preview,
            agent::browser_agent::browser_agent_close,
            agent::browser_agent::browser_agent_status,
            agent::browser_agent::browser_agent_snapshot,
            agent::browser_agent::browser_agent_click,
            agent::browser_agent::browser_agent_type,
            agent::browser_agent::browser_agent_press,
            agent::browser_agent::browser_agent_hover,
            agent::browser_agent::browser_agent_select,
            agent::browser_agent::browser_agent_check,
            agent::browser_agent::browser_agent_scroll,
            agent::browser_agent::browser_agent_evaluate,
            agent::browser_agent::browser_agent_pick,
            agent::browser_agent::browser_agent_pick_result,
            agent::browser_agent::browser_agent_find,
            agent::browser_agent::browser_agent_console,
            agent::browser_agent::browser_agent_network,
            agent::browser_agent::browser_agent_wait,
            agent::browser_agent::browser_agent_perf,
            agent::browser_agent::browser_agent_drag,
            // Skills
            agent::skills::commands::list_skills_cmd,
            agent::skills::commands::skill_load_cmd,
            // Knowledge graph (graphify-style)
            memory::graph::commands::graph_digest,
            // Bounded graph reads. Replaces the unbounded get_memory_graph
            // payload; every response is hard-capped in graph/bounded.rs.
            memory::graph::commands::graph_overview,
            memory::graph::commands::graph_expand,
            memory::graph::commands::graph_search,
            memory::graph::commands::graph_path,
            memory::graph::commands::graph_symbols,
            // Shared memory (user-centric, cross-project)
            memory::shared::commands::memory_shared_propose,
            memory::shared::commands::memory_shared_list,
            memory::shared::commands::memory_shared_approve,
            memory::shared::commands::memory_shared_reject,
            memory::shared::commands::memory_shared_query,
            // Background jobs
            background::jobs::background_start,
            background::jobs::background_list,
            background::jobs::background_status,
            background::jobs::background_cancel,
            // Guarded background shell transport
            background::shell::shell_job_list,
            background::shell::shell_job_start,
            background::shell::shell_job_status,
            background::shell::shell_job_cancel,
            // Diagnostics
            zed_diagnostics::tauri_adapter::diagnostics_get_for_file,
            zed_diagnostics::tauri_adapter::diagnostics_get_summary,
            zed_diagnostics::tauri_adapter::diagnostics_clear,
            zed_diagnostics::tauri_adapter::diagnostics_push,
            zed_diagnostics::tauri_adapter::diagnostics_get_all,
            // HARU Memory System v2 Commands
            v2_memory_commands::get_v2_patterns,
            v2_memory_commands::get_v2_constraints,
            v2_memory_commands::get_v2_episodes,
            v2_memory_commands::get_v2_decision_graph,
            // dap debugger
            dap::dap_get_adapters,
            dap::dap_launch,
            dap::dap_disconnect,
            dap::dap_set_breakpoints,
            dap::dap_continue,
            dap::dap_pause,
            dap::dap_step_over,
            dap::dap_step_in,
            dap::dap_step_out,
            dap::dap_threads,
            dap::dap_stack_trace,
            dap::dap_scopes,
            dap::dap_variables,
            dap::dap_evaluate,
            dap::dap_set_expression,
            dap::dap_restart,
            dap::dap_status,
            dap::dap_list_sessions,
            // Auto-update. `haru_updater_status` is the honest gate: it reports
            // whether the compiled build carries a public key at all, so a dev
            // build can say "not configured" instead of failing signature
            // verification later.
            updater::haru_updater_status,
            updater::haru_check_for_update,
            updater::haru_install_update,
            updater::haru_relaunch,
        ]))
        .on_window_event(|window, event| {
            // Closing the primary window hides Aleph to the tray instead of
            // exiting: the daemon, relay connector, remote console and any
            // running agents keep working in the background. Tray "Quit"
            // really exits.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if crate::tray::should_hide(window.label()) {
                    api.prevent_close();
                    let _ = window.hide();
                    tracing::info!(
                        window = window.label(),
                        "hidden to tray — still running in the background"
                    );
                    return;
                }
            }
            // The Crew window owns live SSE forwarding tasks. Destroying it
            // must stop them, but must never affect the other windows or exit
            // the app: only this window's streams are stopped.
            if window.label() == "crew" && matches!(event, tauri::WindowEvent::Destroyed) {
                if let Some(streams) = window.try_state::<crew::CrewStreams>() {
                    streams.stop_all();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(move |app_handle, event| {
        match event {
            tauri::RunEvent::Ready => tracing::info!(
                elapsed_ms = started.elapsed().as_millis() as u64,
                "Tauri runtime ready"
            ),
            // ExitRequested can be vetoed. Tauri calls Exit before its
            // cleanup and before relaunching, so tear down once here.
            tauri::RunEvent::Exit => shutdown::teardown(app_handle),
            _ => {}
        }
    });
}
