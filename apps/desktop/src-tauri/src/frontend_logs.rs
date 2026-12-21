//! Frontend error ingestion - the JS side of HARU's diagnostics surface.
//!
//! `window.onerror` / `unhandledrejection` (see frontend
//! `crashRecovery.ts`) forward captured errors here via
//! `log_frontend_error`. Each entry is written through `tracing::warn!`
//! (lands in the daily-rotated file at ~/.haru/logs/haru-YYYY-MM-DD.log,
//! see logging.rs) and kept in a bounded in-memory ring so the Settings ?
//! Diagnostics tab can render recent errors without touching disk.

use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const RING_CAP: usize = 200;
const MAX_FIELD_BYTES: usize = 8 * 1024;
const TRUNCATION_SUFFIX: &str = "…<truncated>";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendError {
    pub message: String,
    pub stack: Option<String>,
    pub url: Option<String>,
    pub line: Option<u32>,
    pub col: Option<u32>,
    /// "error" | "unhandledrejection"
    pub kind: String,
    #[allow(dead_code)]
    pub extra: Option<serde_json::Value>,
}

lazy_static! {
    static ref FRONTEND_ERRORS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
}

/// Cut `s` to at most `max_bytes` without splitting a UTF-8 code point,
/// appending a visible truncation marker.
fn truncate(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes.saturating_sub(TRUNCATION_SUFFIX.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + TRUNCATION_SUFFIX.len());
    out.push_str(&s[..end]);
    out.push_str(TRUNCATION_SUFFIX);
    out
}

/// `[frontend:{kind}] {message} @ {url}:{line}:{col}\n{stack}`
fn format_entry(error: &FrontendError) -> String {
    let message = truncate(&error.message, MAX_FIELD_BYTES);
    let url = error.url.as_deref().unwrap_or("<unknown>");
    let line = error.line.unwrap_or(0);
    let col = error.col.unwrap_or(0);
    let stack = error
        .stack
        .as_deref()
        .map(|s| truncate(s, MAX_FIELD_BYTES))
        .unwrap_or_default();
    format!(
        "[frontend:{}] {} @ {}:{}:{}\n{}",
        error.kind, message, url, line, col, stack
    )
}

/// Push with eviction of the oldest entries beyond [`RING_CAP`] (newest last).
fn push_capped(ring: &mut VecDeque<String>, entry: String) {
    ring.push_back(entry);
    while ring.len() > RING_CAP {
        ring.pop_front();
    }
}

/// Log a frontend-captured error into both the rotated file (via tracing)
/// and the in-memory diagnostics ring.
#[tauri::command]
pub async fn log_frontend_error(
    _app: tauri::AppHandle,
    error: FrontendError,
) -> Result<(), String> {
    let entry = format_entry(&error);
    tracing::warn!(target: "haru::frontend", "{}", entry);
    push_capped(&mut FRONTEND_ERRORS.lock(), entry);
    Ok(())
}

/// Newest-last snapshot of the frontend error ring.
#[tauri::command]
pub async fn get_frontend_errors() -> Result<Vec<String>, String> {
    Ok(FRONTEND_ERRORS.lock().iter().cloned().collect())
}

#[tauri::command]
pub async fn clear_frontend_errors() -> Result<(), String> {
    FRONTEND_ERRORS.lock().clear();
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct LogPathInfo {
    pub file: String,
    pub dir: String,
}

/// Absolute paths for today's rotated log file + its directory, used by the
/// Diagnostics tab to reveal the file in the OS file explorer.
#[tauri::command]
pub async fn get_log_file_path() -> Result<LogPathInfo, String> {
    let dir = crate::logging::log_directory();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let file = dir.join(format!("haru-{today}.log"));
    Ok(LogPathInfo {
        file: file.to_string_lossy().to_string(),
        dir: dir.to_string_lossy().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(kind: &str) -> FrontendError {
        FrontendError {
            message: "boom".to_string(),
            stack: Some("at f ()".to_string()),
            url: Some("app:///src/x.ts".to_string()),
            line: Some(12),
            col: Some(3),
            kind: kind.to_string(),
            extra: None,
        }
    }

    #[test]
    fn ring_evicts_oldest_beyond_cap() {
        let mut ring = VecDeque::new();
        let total = RING_CAP + 25;
        for i in 0..total {
            push_capped(&mut ring, format!("e{i}"));
        }
        assert_eq!(ring.len(), RING_CAP);
        assert_eq!(ring.front().unwrap(), &format!("e{}", total - RING_CAP));
        assert_eq!(ring.back().unwrap(), &format!("e{}", total - 1));
    }

    #[test]
    fn ring_keeps_insertion_order_newest_last() {
        let mut ring = VecDeque::new();
        push_capped(&mut ring, "a".into());
        push_capped(&mut ring, "b".into());
        push_capped(&mut ring, "c".into());
        let collected: Vec<_> = ring.iter().cloned().collect();
        assert_eq!(
            collected,
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
    }

    #[test]
    fn truncate_is_noop_under_cap() {
        assert_eq!(truncate("short", MAX_FIELD_BYTES), "short");
    }

    #[test]
    fn truncate_respects_byte_cap_and_char_boundaries() {
        let big = "x".repeat(MAX_FIELD_BYTES + 500);
        let cut = truncate(&big, MAX_FIELD_BYTES);
        assert!(cut.ends_with(TRUNCATION_SUFFIX));
        assert!(cut.len() <= MAX_FIELD_BYTES);

        let multibyte = "??".repeat(MAX_FIELD_BYTES);
        let cut2 = truncate(&multibyte, 64);
        assert!(cut2.is_char_boundary(cut2.len()));
        assert!(cut2.ends_with(TRUNCATION_SUFFIX));
    }

    #[test]
    fn formats_kind_message_location_and_stack() {
        let entry = format_entry(&sample("error"));
        assert!(entry.starts_with("[frontend:error] boom @ app:///src/x.ts:12:3"));
        assert!(entry.contains("at f ()"));

        let rejection = FrontendError {
            line: None,
            col: None,
            stack: None,
            ..sample("unhandledrejection")
        };
        let entry = format_entry(&rejection);
        assert!(entry.starts_with("[frontend:unhandledrejection] boom @ app:///src/x.ts:0:0"));
    }

    #[test]
    fn formats_truncated_message_and_stack() {
        let mut err = sample("error");
        err.message = "m".repeat(MAX_FIELD_BYTES + 10);
        err.stack = Some("s".repeat(MAX_FIELD_BYTES + 10));
        let entry = format_entry(&err);
        assert!(entry.contains(TRUNCATION_SUFFIX));
        assert!(entry.len() < 2 * MAX_FIELD_BYTES + TRUNCATION_SUFFIX.len() * 2 + 128);
    }
}
