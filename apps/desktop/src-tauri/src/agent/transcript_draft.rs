//! Durable draft-revision helpers for the harness transcript.
//!
//! A provider answer that is streamed and then interrupted, or a `done` answer
//! that the goal gate or a verification repair refuses to accept, must not
//! vanish from the durable transcript: the live stream already showed it to
//! the user, and the audit trail needs to know what the model drafted and why
//! it was discarded. These helpers write those answers as marked `chat.turn`
//! revisions (`parts.draft = true`, plus `draft_reason` and `draft_turn`) so:
//!
//! - the History tab keeps the drafted prose,
//! - continuity history can include it honestly (`metadata.draft = true`), and
//! - the thread digest never mistakes a draft for the turn's accepted reply.
//!
//! The module also owns the small pure helpers the run loop uses for
//! verification hygiene: path deduplication, agent-artifact detection (plan /
//! artifact / note markdown is not code and must not trigger the project-wide
//! validators) and verification-diagnostic deduplication.

use serde_json::Value;

/// Key in `chat.turn` `parts` (and in continuity-history `metadata`) that
/// marks a discarded draft revision.
pub const DRAFT_FLAG: &str = "draft";

/// True when a stored `chat.turn` payload (or a continuity-history entry
/// carrying the same marker in `metadata`) is a discarded draft revision
/// rather than accepted prose.
pub fn is_draft_turn(turn: &Value) -> bool {
    turn.get("parts")
        .and_then(|parts| parts.get(DRAFT_FLAG))
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || turn
            .get("metadata")
            .and_then(|metadata| metadata.get(DRAFT_FLAG))
            .and_then(Value::as_bool)
            .unwrap_or(false)
}

/// Mark `parts` as a draft revision for `reason` at `turn`.
pub fn mark_draft_parts(parts: Value, reason: &str, turn: u32) -> Value {
    let mut object = match parts {
        Value::Object(map) => map,
        _ => serde_json::Map::new(),
    };
    object.insert(DRAFT_FLAG.to_string(), Value::Bool(true));
    object.insert(
        "draft_reason".to_string(),
        Value::String(reason.to_string()),
    );
    object.insert("draft_turn".to_string(), Value::from(turn));
    Value::Object(object)
}

/// Persist a discarded answer as a marked draft revision.
///
/// The row is a normal assistant `chat.turn` with the draft marker added to
/// its parts. It carries the discarded response's usage so the run projection
/// counts the provider spend exactly once; callers must therefore not also
/// write a usage-only row for the same response.
#[allow(clippy::too_many_arguments)]
pub fn record_draft_revision(
    app_handle: &tauri::AppHandle,
    dir: &str,
    session_id: &str,
    content: &str,
    parts: Value,
    usage: Value,
    reason: &str,
    turn: u32,
) -> Option<i64> {
    crate::agent::harness::record_chat_turn(
        app_handle,
        dir,
        session_id,
        "assistant",
        content,
        mark_draft_parts(parts, reason, turn),
        usage,
    )
}

/// Persist the text streamed so far when a provider call is interrupted
/// (abort, run deadline or transport failure) before it returns a complete
/// turn. Empty or whitespace-only streams write nothing.
pub fn record_stream_draft(
    app_handle: &tauri::AppHandle,
    dir: &str,
    session_id: &str,
    text: &str,
    reason: &str,
    turn: u32,
) -> Option<i64> {
    let trimmed = text.trim_end();
    if trimmed.trim().is_empty() {
        return None;
    }
    let clipped = truncate_chars(trimmed, 32_000);
    let parts = mark_draft_parts(
        serde_json::json!({ "text": clipped, "streamed": true }),
        reason,
        turn,
    );
    crate::agent::harness::record_chat_turn(
        app_handle,
        dir,
        session_id,
        "assistant",
        &clipped,
        parts,
        serde_json::json!({}),
    )
}

fn truncate_chars(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        text.to_string()
    } else {
        chars[..max].iter().collect()
    }
}

/// Canonical comparison key for a workspace path: forward slashes and no
/// leading `./`. Case is preserved so distinct POSIX paths never merge.
pub fn path_key(path: &str) -> String {
    let normalized = path.trim().replace('\\', "/");
    let mut key = normalized.as_str();
    while let Some(rest) = key.strip_prefix("./") {
        key = rest;
    }
    key.to_string()
}

/// Append `path` to `files_changed` only when no equivalent path is already
/// recorded. Returns whether the list grew.
pub fn push_unique_path(
    files_changed: &mut Vec<(String, String)>,
    path: &str,
    status: &str,
) -> bool {
    let key = path_key(path);
    if key.is_empty() || files_changed.iter().any(|(seen, _)| path_key(seen) == key) {
        return false;
    }
    files_changed.push((path.to_string(), status.to_string()));
    true
}

/// Deduplicated copy of a change list, keeping first-seen order and the
/// original spelling of each path.
pub fn dedup_paths(files: &[(String, String)]) -> Vec<(String, String)> {
    let mut seen = std::collections::HashSet::new();
    files
        .iter()
        .filter(|(path, _)| {
            let key = path_key(path);
            !key.is_empty() && seen.insert(key)
        })
        .cloned()
        .collect()
}

/// Markdown plan / artifact / note files written by the harness's own
/// planflow or note layers. They are documentation outputs, not code:
/// changing only these must never trigger the programmatic (cargo / tsc)
/// verification gate, which checks the whole project and could fail on
/// unrelated pre-existing breakage.
pub fn is_agent_artifact_path(path: &str) -> bool {
    let normalized = path_key(path).to_ascii_lowercase();
    normalized.ends_with(".md")
        && (normalized.contains(".haru/plans/")
            || normalized.contains(".haru/artifacts/")
            || normalized.contains(".haru/notes/")
            || normalized.contains("docs/plans/"))
}

/// True when at least one changed path is something the programmatic
/// validators should run for.
pub fn has_verifiable_code_change(files: &[(String, String)]) -> bool {
    files.iter().any(|(path, _)| !is_agent_artifact_path(path))
}

/// Collapse exact duplicate diagnostic lines in a `Verification::Failed`
/// message and keep the `(N error(s))` header count honest. Messages with no
/// duplicates are returned unchanged.
pub fn dedup_verification_errors(errors: &str) -> String {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out_lines: Vec<String> = Vec::new();
    let mut dropped = 0usize;
    for line in errors.lines() {
        let trimmed = line.trim_start();
        // Only structured diagnostic lines are deduplicated: repeated raw
        // command output may legitimately repeat and must stay intact.
        if trimmed.starts_with("- [") {
            let key = trimmed.trim_end().to_string();
            if !seen.insert(key) {
                dropped += 1;
                continue;
            }
        }
        out_lines.push(line.to_string());
    }
    if dropped == 0 {
        return errors.to_string();
    }
    if let Some(first) = out_lines.first_mut() {
        const PREFIX: &str = "Verification failed (";
        const MARKER: &str = " error(s)):";
        if let Some(rest) = first.strip_prefix(PREFIX) {
            if let Some(close) = rest.find(MARKER) {
                let count = seen.len();
                let tail = &rest[close + MARKER.len()..];
                *first = format!("{PREFIX}{count}{MARKER}{tail}");
            }
        }
    }
    out_lines.join("\n")
}

/// Append a lesson note once (exact duplicates are skipped). Returns whether
/// it was added.
pub fn push_unique_lesson(lessons: &mut Vec<String>, note: impl Into<String>) -> bool {
    let note = note.into();
    if note.trim().is_empty() || lessons.iter().any(|seen| seen == &note) {
        return false;
    }
    lessons.push(note);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_marker_round_trips_through_parts_and_metadata() {
        let parts = mark_draft_parts(
            serde_json::json!({ "text": "draft answer", "tools": [] }),
            "verification",
            3,
        );
        assert_eq!(parts["draft"], true);
        assert_eq!(parts["draft_reason"], "verification");
        assert_eq!(parts["draft_turn"], 3);
        assert_eq!(parts["text"], "draft answer");
        let turn =
            serde_json::json!({ "role": "assistant", "content": "draft answer", "parts": parts });
        assert!(is_draft_turn(&turn));
        let history_entry = serde_json::json!({
            "role": "assistant",
            "content": "draft answer",
            "metadata": { "draft": true, "draft_reason": "verification" },
        });
        assert!(is_draft_turn(&history_entry));
        let accepted =
            serde_json::json!({ "role": "assistant", "content": "ok", "parts": { "text": "ok" } });
        assert!(!is_draft_turn(&accepted));
        // Non-object parts are replaced by a valid draft marker object.
        let marked = mark_draft_parts(Value::Null, "stopped", 1);
        assert_eq!(marked["draft"], true);
    }

    #[test]
    fn paths_deduplicate_across_separator_and_dot_spellings() {
        let mut files = Vec::new();
        assert!(push_unique_path(&mut files, "src/lib.rs", "modified"));
        assert!(!push_unique_path(&mut files, "src/lib.rs", "modified"));
        assert!(!push_unique_path(&mut files, ".\\src\\lib.rs", "modified"));
        assert!(!push_unique_path(&mut files, "./src/lib.rs", "modified"));
        assert!(push_unique_path(&mut files, "src\\main.rs", "modified"));
        assert!(!push_unique_path(&mut files, "  ", "modified"));
        assert_eq!(
            files,
            vec![
                ("src/lib.rs".to_string(), "modified".to_string()),
                ("src\\main.rs".to_string(), "modified".to_string()),
            ],
            "first spelling wins and empty paths are ignored"
        );
        let dup = vec![
            ("a/b.ts".to_string(), "modified".to_string()),
            ("a\\b.ts".to_string(), "modified".to_string()),
            ("c.ts".to_string(), "modified".to_string()),
        ];
        let deduped = dedup_paths(&dup);
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].0, "a/b.ts");
        assert_eq!(deduped[1].0, "c.ts");
    }

    #[test]
    fn agent_artifacts_alone_do_not_require_code_verification() {
        for artifact in [
            ".haru/plans/2026-01-01-fix.md",
            "C:\\repo\\.haru\\artifacts\\plan.md",
            ".haru/notes/decision.md",
            "docs/plans/roadmap.md",
        ] {
            assert!(is_agent_artifact_path(artifact), "{artifact}");
        }
        for code in [
            "src/lib.rs",
            ".haru/components/widget.tsx",
            "README.md",
            "docs/plans/roadmap.txt",
        ] {
            assert!(!is_agent_artifact_path(code), "{code}");
        }
        let only_artifacts = vec![
            (
                ".haru/artifacts/plan.md".to_string(),
                "modified".to_string(),
            ),
            (".haru/notes/note.md".to_string(), "modified".to_string()),
        ];
        assert!(!has_verifiable_code_change(&only_artifacts));
        assert!(!has_verifiable_code_change(&[]));
        let mixed = vec![
            (
                ".haru/artifacts/plan.md".to_string(),
                "modified".to_string(),
            ),
            ("src/lib.rs".to_string(), "modified".to_string()),
        ];
        assert!(has_verifiable_code_change(&mixed));
    }

    #[test]
    fn verification_errors_collapse_duplicate_diagnostics_and_fix_the_count() {
        let duplicated = "Verification failed (3 error(s)):\n\
             - [cargo] src/lib.rs:12: mismatched types\n\
             - [cargo] src/lib.rs:12: mismatched types\n\
             - [cargo] src/lib.rs:20: unused variable\n";
        let cleaned = dedup_verification_errors(duplicated);
        assert_eq!(
            cleaned,
            "Verification failed (2 error(s)):\n\
             - [cargo] src/lib.rs:12: mismatched types\n\
             - [cargo] src/lib.rs:20: unused variable"
        );
        // No duplicates: returned unchanged, byte for byte.
        let clean = "Verification failed (1 error(s)):\n- [tsc] a.ts:1: bad";
        assert_eq!(dedup_verification_errors(clean), clean);
        let raw = "Verification failed.\nlinker exploded\nlinker exploded";
        assert_eq!(
            dedup_verification_errors(raw),
            raw,
            "raw repeated output is not a diagnostic list"
        );
    }

    #[test]
    fn unique_lessons_skip_duplicates_and_blanks() {
        let mut lessons = Vec::new();
        assert!(push_unique_lesson(
            &mut lessons,
            "verification failed (cycle 1)"
        ));
        assert!(!push_unique_lesson(
            &mut lessons,
            "verification failed (cycle 1)"
        ));
        assert!(!push_unique_lesson(&mut lessons, "   "));
        assert!(push_unique_lesson(
            &mut lessons,
            "verification failed (cycle 2)"
        ));
        assert_eq!(lessons.len(), 2);
    }
}
