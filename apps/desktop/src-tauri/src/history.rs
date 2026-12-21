use std::{env, fs, path::PathBuf};

const MAX_HISTORY: usize = 1000;

/// Add command to history with deduplication (zsh-style: move to end if exists).
pub fn add_to_history(history: &mut Vec<String>, command: &str) {
    let cmd = command.trim();
    if cmd.is_empty() {
        return;
    }
    history.retain(|h| h != cmd);
    history.push(cmd.to_string());
    if history.len() > MAX_HISTORY {
        let drain = history.len() - MAX_HISTORY;
        history.drain(..drain);
    }
}

/// Load history from ~/.haru_history on startup.
pub fn load_history() -> Vec<String> {
    fs::read_to_string(history_file())
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Persist history to ~/.haru_history on exit.
pub fn save_history(history: &[String]) {
    let path = history_file();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, history.join("\n"));
}

fn history_file() -> PathBuf {
    let home = env::var("USERPROFILE")
        .or_else(|_| env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".haru_history")
}

#[tauri::command]
pub async fn get_command_history() -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || Ok(load_history()))
        .await
        .map_err(|e| format!("get_command_history join failed: {}", e))?
}

#[tauri::command]
pub async fn add_command_to_history(command: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut history = load_history();
        add_to_history(&mut history, &command);
        save_history(&history);
        Ok(())
    })
    .await
    .map_err(|e| format!("add_command_to_history join failed: {}", e))?
}

#[tauri::command]
pub async fn get_history_suggestions(prefix: String, limit: usize) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let history = load_history();
        let prefix_lower = prefix.to_lowercase();
        let matches: Vec<String> = history
            .into_iter()
            .rev()
            .filter(|cmd| cmd.to_lowercase().starts_with(&prefix_lower))
            .take(limit)
            .collect();
        Ok(matches)
    })
    .await
    .map_err(|e| format!("get_history_suggestions join failed: {}", e))?
}
