//! Structured Logging Module
//! Provides file-based rotating logs at ~/.haru/logs/

use std::path::PathBuf;
use tracing_appender::rolling;
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

/// Initialize the logging system.
/// Logs are written to ~/.haru/logs/haru-YYYY-MM-DD.log
pub fn init() {
    let log_dir = log_directory();

    // Ensure log directory exists
    if let Err(e) = std::fs::create_dir_all(&log_dir) {
        eprintln!("Failed to create log directory: {}", e);
        return;
    }

    // Daily rotating file appender
    let file_appender = rolling::daily(&log_dir, "haru");

    // Build subscriber with both stdout (for dev) and file output
    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,haru=debug"));

    let file_layer = fmt::layer()
        .with_writer(file_appender)
        .with_ansi(false)
        .with_target(true)
        .with_thread_ids(true)
        .with_file(true)
        .with_line_number(true);

    tracing_subscriber::registry()
        .with(env_filter)
        .with(file_layer)
        .init();

    tracing::info!(
        "Haru logging initialized. Log directory: {}",
        log_dir.display()
    );
}

/// Get the log directory path
pub fn log_directory() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());

    PathBuf::from(home).join(".haru").join("logs")
}

/// Get recent log entries (last N lines from today's log)
#[tauri::command]
pub async fn get_recent_logs(lines: Option<usize>) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let log_dir = log_directory();
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();

        // Find today's log file
        let entries = std::fs::read_dir(&log_dir).map_err(|e| e.to_string())?;
        let mut log_file = None;

        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.contains(&today) {
                log_file = Some(entry.path());
                break;
            }
        }

        let Some(path) = log_file else {
            return Ok(vec!["No logs for today yet.".to_string()]);
        };

        let content = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let max_lines = lines.unwrap_or(100);
        let all_lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
        let start = all_lines.len().saturating_sub(max_lines);

        Ok(all_lines[start..].to_vec())
    })
    .await
    .map_err(|e| format!("get_recent_logs join failed: {}", e))?
}

/// Clear old log files (older than 7 days)
#[tauri::command]
pub async fn cleanup_old_logs() -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let log_dir = log_directory();
        let cutoff = chrono::Local::now() - chrono::Duration::days(7);
        let mut removed = 0;

        let entries = std::fs::read_dir(&log_dir).map_err(|e| e.to_string())?;

        for entry in entries.flatten() {
            if let Ok(metadata) = entry.metadata() {
                if let Ok(modified) = metadata.modified() {
                    let modified_time: chrono::DateTime<chrono::Local> = modified.into();
                    if modified_time < cutoff && std::fs::remove_file(entry.path()).is_ok() {
                        removed += 1;
                    }
                }
            }
        }

        tracing::info!("Cleaned up {} old log files", removed);
        Ok(removed)
    })
    .await
    .map_err(|e| format!("cleanup_old_logs join failed: {}", e))?
}
