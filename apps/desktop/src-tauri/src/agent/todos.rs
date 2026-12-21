//! Live per-session todo list.
//!
//! The agent updates this checklist through the `todo_write` tool on multi-step
//! work. It is persisted per project + session under the app data directory so
//! a reopened conversation restores its list, and every update publishes
//! `session.todos.updated` so the conversation surface renders it live beside
//! the composer.
//!
//! This is session-scoped state, not workspace state: it never touches the
//! project tree, never changes permissions, and is safe in Plan (read-only)
//! mode.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

/// Hard cap on one checklist; a todo list longer than this is a plan, not a
/// live checklist.
pub const MAX_TODOS: usize = 40;
/// Hard cap on one item's text.
pub const MAX_TODO_CHARS: usize = 240;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: String,
    pub content: String,
    pub status: String,
}

/// Normalize one status string into the canonical four-state vocabulary.
pub fn normalize_status(raw: &str) -> String {
    match raw
        .trim()
        .to_ascii_lowercase()
        .replace(['-', ' '], "_")
        .as_str()
    {
        "in_progress" | "doing" | "active" | "running" | "started" => "in_progress".to_string(),
        "completed" | "complete" | "done" | "finished" => "completed".to_string(),
        "cancelled" | "canceled" | "skipped" | "dropped" => "cancelled".to_string(),
        _ => "pending".to_string(),
    }
}

/// Normalize a raw list: trim content, drop empty rows, cap text and count,
/// assign stable positional ids, and coerce unknown statuses to pending.
pub fn normalize_items(raw: Vec<(String, String)>) -> Vec<TodoItem> {
    let mut out = Vec::new();
    for (content, status) in raw {
        let text = content.trim();
        if text.is_empty() {
            continue;
        }
        let content: String = if text.chars().count() > MAX_TODO_CHARS {
            let mut bounded: String = text.chars().take(MAX_TODO_CHARS - 1).collect();
            bounded.push('…');
            bounded
        } else {
            text.to_string()
        };
        out.push(TodoItem {
            id: format!("t{}", out.len() + 1),
            content,
            status: normalize_status(&status),
        });
        if out.len() >= MAX_TODOS {
            break;
        }
    }
    out
}

fn safe_session_id(session_id: &str) -> String {
    let cleaned: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    if cleaned.trim().is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

fn todos_path(app_handle: &AppHandle, dir: &str, session_id: &str) -> Result<PathBuf, String> {
    let app_data = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?;
    let path = app_data
        .join("projects")
        .join(crate::db::hash_path(dir))
        .join("todos");
    std::fs::create_dir_all(&path).map_err(|e| format!("create todos dir failed: {e}"))?;
    Ok(path.join(format!("{}.json", safe_session_id(session_id))))
}

/// Read the persisted checklist for one session. Missing/corrupt files are an
/// empty list, never an error: the panel simply hides.
pub fn list(app_handle: &AppHandle, dir: &str, session_id: &str) -> Vec<TodoItem> {
    let Ok(path) = todos_path(app_handle, dir, session_id) else {
        return Vec::new();
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let parsed: Vec<TodoItem> = serde_json::from_str(&raw).unwrap_or_default();
    normalize_items(
        parsed
            .into_iter()
            .map(|item| (item.content, item.status))
            .collect(),
    )
}

/// Replace the checklist, persist it and publish the live update event.
pub fn save(
    app_handle: &AppHandle,
    dir: &str,
    session_id: &str,
    items: Vec<TodoItem>,
) -> Result<Vec<TodoItem>, String> {
    let normalized = normalize_items(
        items
            .into_iter()
            .map(|item| (item.content, item.status))
            .collect(),
    );
    let path = todos_path(app_handle, dir, session_id)?;
    let json = serde_json::to_string_pretty(&normalized).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| format!("write todos failed: {e}"))?;
    let done = normalized
        .iter()
        .filter(|t| t.status == "completed")
        .count();
    let active = normalized
        .iter()
        .find(|t| t.status == "in_progress")
        .map(|t| t.id.clone());
    crate::event_bus::session_event(
        session_id,
        "session.todos.updated",
        serde_json::json!({
            "dir": dir,
            "items": normalized,
            "total": normalized.len(),
            "done": done,
            "active_id": active,
        }),
    );
    Ok(normalized)
}

/// Parse the `todo_write` tool arguments, save the list and return a compact
/// checklist the model can read back in the tool result.
pub fn update_from_args(
    app_handle: &AppHandle,
    dir: &str,
    session_id: &str,
    args: &serde_json::Value,
) -> Result<String, String> {
    let raw = args
        .get("todos")
        .or_else(|| args.get("items"))
        .and_then(|value| value.as_array())
        .ok_or("todo_write requires a 'todos' array of {content, status} items")?;
    let mut parsed: Vec<TodoItem> = Vec::new();
    for entry in raw {
        let (content, status) = match entry {
            serde_json::Value::String(text) => (text.clone(), "pending".to_string()),
            serde_json::Value::Object(_) => {
                let content = entry
                    .get("content")
                    .or_else(|| entry.get("text"))
                    .or_else(|| entry.get("title"))
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string();
                let status = entry
                    .get("status")
                    .and_then(|value| value.as_str())
                    .unwrap_or("pending")
                    .to_string();
                (content, status)
            }
            _ => continue,
        };
        parsed.push(TodoItem {
            id: String::new(),
            content,
            status,
        });
    }
    let saved = save(app_handle, dir, session_id, parsed)?;
    Ok(render_tool_result(&saved))
}

fn status_marker(status: &str) -> &'static str {
    match status {
        "completed" => "[x]",
        "in_progress" => "[~]",
        "cancelled" => "[-]",
        _ => "[ ]",
    }
}

fn render_tool_result(items: &[TodoItem]) -> String {
    let done = items.iter().filter(|t| t.status == "completed").count();
    let mut out = format!("Todo list updated ({}/{} done):\n", done, items.len());
    for (index, item) in items.iter().enumerate() {
        out.push_str(&format!(
            "{} {}. {}\n",
            status_marker(&item.status),
            index + 1,
            item.content
        ));
    }
    out.trim_end().to_string()
}

/// Markdown block injected into the runtime guidance each turn so the model
/// sees the current checklist even after compaction.
pub fn render_guidance(app_handle: &AppHandle, dir: &str, session_id: &str) -> Option<String> {
    let items = list(app_handle, dir, session_id);
    if items.is_empty() {
        return None;
    }
    let done = items.iter().filter(|t| t.status == "completed").count();
    let mut out = format!("## Current todo list ({}/{} done)\n", done, items.len());
    for item in &items {
        out.push_str(&format!(
            "- {} {}\n",
            status_marker(&item.status),
            item.content
        ));
    }
    out.push_str("Keep it current with todo_write as each step completes.");
    Some(out)
}

#[tauri::command]
pub async fn todo_list(
    app_handle: AppHandle,
    dir: String,
    session_id: String,
) -> Result<Vec<TodoItem>, String> {
    tauri::async_runtime::spawn_blocking(move || list(&app_handle, &dir, &session_id))
        .await
        .map_err(|e| format!("todo_list join failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_normalize_aliases_and_unknown_to_pending() {
        assert_eq!(normalize_status("in-progress"), "in_progress");
        assert_eq!(normalize_status("doing"), "in_progress");
        assert_eq!(normalize_status("DONE"), "completed");
        assert_eq!(normalize_status("canceled"), "cancelled");
        assert_eq!(normalize_status("weird"), "pending");
    }

    #[test]
    fn normalization_trims_drops_empty_and_assigns_ids() {
        let items = normalize_items(vec![
            ("  Read the file ".to_string(), "done".to_string()),
            ("   ".to_string(), "pending".to_string()),
            ("Fix the bug".to_string(), "in_progress".to_string()),
        ]);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "t1");
        assert_eq!(items[0].content, "Read the file");
        assert_eq!(items[0].status, "completed");
        assert_eq!(items[1].id, "t2");
        assert_eq!(items[1].status, "in_progress");
    }

    #[test]
    fn tool_result_and_guidance_use_checklist_markers() {
        let items = normalize_items(vec![
            ("Read".to_string(), "completed".to_string()),
            ("Edit".to_string(), "in_progress".to_string()),
            ("Verify".to_string(), "pending".to_string()),
        ]);
        let result = render_tool_result(&items);
        assert!(result.contains("1/3 done"));
        assert!(result.contains("[x] 1. Read"));
        assert!(result.contains("[~] 2. Edit"));
        assert!(result.contains("[ ] 3. Verify"));
    }
}
