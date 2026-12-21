//! opencode CLI integration — runs the opencode agent terminal inside a Haru
//! PTY session so the agent can be driven from the integrated terminal.

use std::path::PathBuf;
use tauri::{Emitter, Manager};

use crate::zed_terminal::TerminalManager;

const KNOWN_DIRS: &[&str] = &[".bun/bin", ".opencode/bin", ".local/bin", ".cargo/bin"];

/// Resolve the opencode binary: PATH first, then common install locations.
pub fn find_opencode() -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        "opencode.exe"
    } else {
        "opencode"
    };
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let home = PathBuf::from(home);
        for sub in KNOWN_DIRS {
            let candidate = home.join(sub).join(exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[tauri::command]
pub async fn opencode_resolve() -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        Ok(find_opencode().map(|p| p.to_string_lossy().to_string()))
    })
    .await
    .map_err(|e| format!("opencode_resolve join failed: {}", e))?
}

#[tauri::command]
pub async fn opencode_launch(
    app: tauri::AppHandle,
    dir: String,
    rows: Option<u16>,
    cols: Option<u16>,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let manager = app.state::<TerminalManager>();
        let bin = find_opencode().ok_or_else(|| {
            "opencode not found on PATH. Install it with `bun i -g opencode-ai` or download from https://opencode.ai"
                .to_string()
        })?;
        let bin_str = bin.to_string_lossy().to_string();
        let id = manager.create(
            Some(bin_str.clone()),
            Some(dir.clone()),
            rows.unwrap_or(24),
            cols.unwrap_or(80),
            {
                let app_handle = app.clone();
                move |session_id: &str, data: &[u8]| {
                    let encoded = crate::zed_terminal::tauri_adapter::data_to_event_payload(data);
                    let _ = app_handle.emit(&format!("terminal:output:{}", session_id), encoded);
                }
            },
        )?;
        Ok(serde_json::json!({ "session_id": id, "binary": bin_str }))
    })
    .await
    .map_err(|e| format!("opencode_launch join failed: {}", e))?
}
