//! Continuity injection for task sessions.
//!
//! `load_continuity_block` gathers prior-task context (semantic memory first,
//! stored episodes as fallback) and renders it as a markdown block that the
//! harness attaches to the first prompt of a fresh task session.

use crate::memory::retrieval::UnifiedSearchResult;

/// Render a markdown continuity block from prior tasks in this project.
/// Returns ("", 0) when there is nothing to inject.
pub async fn load_continuity_block(
    app_handle: &tauri::AppHandle,
    dir: &str,
    goal: &str,
) -> (String, usize) {
    let mut episodes: Vec<serde_json::Value> = Vec::new();

    // Semantic path: recent memory entries that look like task/episode
    // records (fall back to any hit when none of the titles match).
    if let Ok(results) = crate::memory::retrieval::search_all_memory(
        app_handle.clone(),
        dir.to_string(),
        goal.to_string(),
        Some(8),
    )
    .await
    {
        let task_like: Vec<&UnifiedSearchResult> = results
            .iter()
            .filter(|r| {
                let title = r.title.to_lowercase();
                title.contains("task") || title.contains("episode") || title.contains("continuity")
            })
            .collect();
        if !results.is_empty() {
            let chosen = if task_like.is_empty() {
                results.iter().collect()
            } else {
                task_like
            };
            episodes = chosen.into_iter().map(result_to_episode).collect();
        }
    }

    // Fallback: the last stored episodes for this project. Sync SQLite read —
    // run it off-thread under the shared 1s memory budget so a wedged store
    // cannot stall the (async) caller building the continuity block.
    if episodes.is_empty() {
        let app = app_handle.clone();
        let dir_owned = dir.to_string();
        episodes = super::health::guarded_sync("list_episodes", move || {
            crate::agent::harness::list_episodes(&app, &dir_owned, 8)
                .into_iter()
                .filter(|ep| {
                    let outcome = str_or(ep, &["outcomes", "outcome", "summary"], "");
                    !outcome.starts_with("interrupted:")
                })
                .take(3)
                .collect()
        })
        .await
        .unwrap_or_default();
    }
    if episodes.is_empty() {
        return (String::new(), 0);
    }

    let mut block = String::from(
        "## Background Context from Prior Completed Tasks\n(Historical reference only — always answer the user's current message rather than asking about or resuming an older task unless explicitly requested.)\n",
    );
    for (i, ep) in episodes.iter().take(5).enumerate() {
        block.push_str(&format!(
            "[Task {}] Goal: {}\n",
            i + 1,
            str_or(ep, &["goal", "prompt", "task"], "n/a",)
        ));
        block.push_str(&format!(
            "Outcome: {}\n",
            str_or(ep, &["outcomes", "outcome", "summary"], "n/a")
        ));
        block.push_str(&format!(
            "Files changed: {}\n",
            files_changed_line(ep.get("files_changed").and_then(|v| v.as_array()))
        ));
        let lessons = str_or(ep, &["lessons"], "");
        if !lessons.is_empty() {
            block.push_str(&format!("Lessons: {lessons}\n"));
        }
        block.push('\n');
    }

    let mut related: Vec<(String, String, String)> = Vec::new();
    for ep in &episodes {
        if let Some(files) = ep.get("files_changed").and_then(|v| v.as_array()) {
            for f in files {
                let path = f.get("path").and_then(|v| v.as_str()).unwrap_or("");
                if path.is_empty() || related.iter().any(|(p, _, _)| p == path) {
                    continue;
                }
                let action = f
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("modified");
                let summary = f.get("summary").and_then(|v| v.as_str()).unwrap_or("n/a");
                related.push((path.to_string(), action.to_string(), summary.to_string()));
                if related.len() >= 12 {
                    break;
                }
            }
        }
        if related.len() >= 12 {
            break;
        }
    }
    if !related.is_empty() {
        let line: Vec<String> = related
            .iter()
            .map(|(p, a, s)| format!("{} ({}, {})", p, a, s))
            .collect();
        block.push_str(&format!("Related recent changes: {}\n", line.join(", ")));
    }

    // Project knowledge digest: the top communities + hub nodes in the Vanta
    // index. Expensive to build, so it runs on a blocking thread.
    let digest = tokio::task::spawn_blocking({
        let app_handle = app_handle.clone();
        let dir = dir.to_string();
        move || crate::vanta::commands::digest_text_for_context(&app_handle, &dir)
    })
    .await
    .unwrap_or_default();
    if !digest.trim().is_empty() {
        let lines: Vec<&str> = digest.lines().take(30).collect();
        block.push_str(&format!(
            "\n## Project knowledge digest\n{}\n",
            lines.join("\n")
        ));
    }

    // Recent conversation summaries (compacted long sessions) - this is the
    // "long-term memory" the agent should actually read.
    if let Ok(summaries) = crate::memory::conversation::list_conversation_summaries(
        app_handle.clone(),
        dir.to_string(),
        Some(3),
    )
    .await
    {
        let mut summary_lines: Vec<String> = Vec::new();
        for s in summaries {
            let body: String = s.summary.chars().take(400).collect();
            summary_lines.push(format!(
                "- ({} msgs) {}",
                s.message_count,
                if body.trim().is_empty() {
                    "n/a".to_string()
                } else {
                    body
                }
            ));
        }
        if !summary_lines.is_empty() {
            block.push_str(&format!(
                "\n## Prior session summaries\n{}\n",
                summary_lines.join("\n")
            ));
        }
    }

    (block, episodes.len())
}

/// Map a unified search hit into a pseudo-episode for the block.
fn result_to_episode(result: &UnifiedSearchResult) -> serde_json::Value {
    let mut episode = serde_json::json!({
        "goal": result.title,
        "outcome": result.subtitle,
        "source": result.result_type,
    });
    if let Some(files) = result.payload.get("files_changed") {
        episode["files_changed"] = files.clone();
    }
    episode
}

/// First non-empty string found at any of `keys`, else `fallback`.
fn str_or(value: &serde_json::Value, keys: &[&str], fallback: &str) -> String {
    for key in keys {
        if let Some(s) = value.get(*key).and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                return s.to_string();
            }
        }
    }
    fallback.to_string()
}

/// "path (action), ..." line from a `files_changed` array.
fn files_changed_line(files: Option<&Vec<serde_json::Value>>) -> String {
    let Some(files) = files else {
        return "n/a".to_string();
    };
    let parts: Vec<String> = files
        .iter()
        .filter_map(|f| {
            let path = f.get("path").and_then(|v| v.as_str())?;
            let action = f
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("modified");
            Some(format!("{} ({})", path, action))
        })
        .collect();
    if parts.is_empty() {
        "n/a".to_string()
    } else {
        parts.join(", ")
    }
}
