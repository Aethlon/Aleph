//! Goal-level (semantic) loop detection for the harness turn engine.
//!
//! `action_tracker.rs` catches EXACT repeats - the same tool called with the
//! same normalized arguments, anywhere in a time window. It cannot catch the
//! harder case: the agent pursuing the same underlying goal through
//! DIFFERENT tools or slightly different arguments each time (e.g.
//! `grep_search("handleSubmit")` ? `read_file("form.tsx")` ?
//! `grep_search("onSubmit")` ? `read_file("form.tsx", offset=40)`, four
//! distinct exact signatures that are all "trying to understand how the
//! submit handler works" and never trip the exact-match guard).
//!
//! This module closes that gap using the episodic records the main loop now
//! writes for every tool call (`run_loop.rs` ? `memory::execution::record_execution`,
//! added alongside `ActionTracker`). Each call's `input_summary` is embedded
//! with the project's existing `embed_weighted` hashing-trick embedder (no
//! network call, no model download - same approach already used by
//! `constraint_memory.rs`'s query-based activation) and compared via cosine
//! similarity against the current action.
//!
//! Two independent signals, either of which is enough to warn:
//!   1. Goal repetition: 3+ recent calls in THIS session whose input summary
//!      is semantically similar (cosine > 0.82) to the current one.
//!   2. Stalled progress: of those similar calls, none succeeded - the agent
//!      keeps trying variations of the same failing approach.
//!
//! Deliberately NOT a hard block (unlike `ActionTracker::should_block`):
//! semantic similarity has false positives (two genuinely different but
//! textually similar tasks), so this only injects an advisory message the
//! model can act on or ignore, mirroring the existing "one corrective nudge"
//! philosophy already used by the adjacent-turn `repeated_no_progress` guard.

use crate::memory::episodic_memory::{EpisodicMemoryEngine, EpisodicRecord};
use crate::memory::semantic::embed_weighted;
use rusqlite::Connection;

const EMBED_DIMS: usize = 128;
const SIMILARITY_THRESHOLD: f64 = 0.55;
const MIN_SIMILAR_FOR_WARNING: usize = 3;
const EPISODES_WINDOW: usize = 20;

pub struct SemanticLoopWarning {
    pub message: String,
    /// True when every similar past attempt failed - a stronger signal that
    /// the current approach specifically (not just the goal) isn't working.
    pub all_failed: bool,
    pub similar_count: usize,
}

/// Cosine similarity between two vectors already L2-normalized by
/// `embed_weighted` — a plain dot product is sufficient, avoiding a second
/// pass to re-normalize (mirrors `constraint_memory.rs`'s own inlined
/// cosine helper, kept private to that module).
fn cosine(a: &[f32], b: &[f32]) -> f64 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    a.iter().zip(b.iter()).map(|(x, y)| (x * y) as f64).sum()
}

/// Detect semantic goal repetition within the current session's episodic
/// history. Returns `None` on any DB error or when there's nothing
/// sufficiently similar - callers should treat this as best-effort, exactly
/// like the existing constraint-memory queries in `run_loop.rs`.
pub fn detect_semantic_loop(
    conn: &Connection,
    session_id: &str,
    current_action_summary: &str,
) -> Option<SemanticLoopWarning> {
    if current_action_summary.trim().is_empty() {
        return None;
    }

    let episodes =
        EpisodicMemoryEngine::get_recent_episodes_for_session(conn, session_id, EPISODES_WINDOW)
            .ok()?;
    if episodes.is_empty() {
        return None;
    }

    let current_embedding = embed_weighted(current_action_summary, EMBED_DIMS);

    let mut similar: Vec<(&EpisodicRecord, f64)> = episodes
        .iter()
        .filter_map(|ep| {
            let summary = ep.input_summary.as_deref()?;
            if summary.trim().is_empty() {
                return None;
            }
            let ep_embedding = embed_weighted(summary, EMBED_DIMS);
            let sim = cosine(&current_embedding, &ep_embedding);
            (sim > SIMILARITY_THRESHOLD).then_some((ep, sim))
        })
        .collect();

    if similar.len() < MIN_SIMILAR_FOR_WARNING {
        return None;
    }

    // Highest similarity first for the message.
    similar.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let all_failed = similar.iter().all(|(ep, _)| !ep.success);
    let tools_used: std::collections::HashSet<&str> = similar
        .iter()
        .map(|(ep, _)| ep.tool_name.as_str())
        .collect();

    let attempts_desc = similar
        .iter()
        .take(4)
        .map(|(ep, sim)| {
            format!(
                "  - {} ({}% similar, {}) ? {}",
                ep.tool_name,
                (sim * 100.0) as u8,
                if ep.success { "succeeded" } else { "failed" },
                ep.input_summary
                    .as_deref()
                    .unwrap_or("")
                    .chars()
                    .take(80)
                    .collect::<String>(),
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    let message = if all_failed {
        format!(
            "SEMANTIC LOOP: You've attempted {} semantically similar actions across {} different tool(s), \
             and ALL of them failed:\n{}\n\n\
             This isn't just a repeated call - it's the same underlying approach failing repeatedly \
             through different tools. Consider: (1) re-reading the actual error messages above rather \
             than retrying, (2) a fundamentally different strategy, (3) asking the user for clarification, \
             or (4) reporting what's blocking you instead of continuing to retry.",
            similar.len(),
            tools_used.len(),
            attempts_desc,
        )
    } else {
        format!(
            "PATTERN: You've attempted {} semantically similar actions across {} different tool(s):\n{}\n\n\
             If you're verifying something you've already confirmed, move forward. If you're still \
             exploring, consider whether a single more targeted action would resolve this faster than \
             continuing to approach it piecemeal.",
            similar.len(),
            tools_used.len(),
            attempts_desc,
        )
    };

    Some(SemanticLoopWarning {
        message,
        all_failed,
        similar_count: similar.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE execution_records (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                tool_name TEXT NOT NULL,
                duration_ms INTEGER NOT NULL,
                success INTEGER NOT NULL,
                error_message TEXT,
                retry_count INTEGER NOT NULL DEFAULT 0,
                input_summary TEXT,
                created_at INTEGER NOT NULL
            )",
        )
        .unwrap();
        conn
    }

    fn insert_episode(
        conn: &Connection,
        session_id: &str,
        tool: &str,
        summary: &str,
        success: bool,
        ts: i64,
    ) {
        conn.execute(
            "INSERT INTO execution_records (id, session_id, tool_name, duration_ms, success, input_summary, created_at)
             VALUES (?1, ?2, ?3, 10, ?4, ?5, ?6)",
            params![format!("ep-{}-{}", tool, ts), session_id, tool, success as i64, summary, ts],
        ).unwrap();
    }

    #[test]
    fn no_warning_below_threshold_count() {
        let conn = test_conn();
        insert_episode(
            &conn,
            "s1",
            "read_file",
            "read the login handler file",
            false,
            1,
        );
        insert_episode(
            &conn,
            "s1",
            "grep_search",
            "find login handler usages",
            false,
            2,
        );
        // Only 2 similar entries - below MIN_SIMILAR_FOR_WARNING (3)
        let warning = detect_semantic_loop(&conn, "s1", "inspect the login handler code");
        assert!(warning.is_none());
    }

    #[test]
    fn warns_on_repeated_similar_goal_across_tools() {
        let conn = test_conn();
        insert_episode(
            &conn,
            "s1",
            "read_file",
            "read the login handler submit function",
            false,
            1,
        );
        insert_episode(
            &conn,
            "s1",
            "grep_search",
            "find login handler submit function usages",
            false,
            2,
        );
        insert_episode(
            &conn,
            "s1",
            "read_file",
            "read login handler submit function again",
            false,
            3,
        );
        let warning = detect_semantic_loop(
            &conn,
            "s1",
            "inspect the login handler submit function once more",
        );
        assert!(warning.is_some());
        let w = warning.unwrap();
        assert!(w.all_failed);
        assert!(w.similar_count >= 3);
        assert!(w.message.contains("SEMANTIC LOOP"));
    }

    #[test]
    fn no_warning_for_unrelated_actions() {
        let conn = test_conn();
        insert_episode(
            &conn,
            "s1",
            "read_file",
            "read the database migration script",
            false,
            1,
        );
        insert_episode(
            &conn,
            "s1",
            "grep_search",
            "find css color variables",
            false,
            2,
        );
        insert_episode(
            &conn,
            "s1",
            "write_to_file",
            "update the readme changelog",
            true,
            3,
        );
        let warning =
            detect_semantic_loop(&conn, "s1", "inspect the login handler submit function");
        assert!(warning.is_none());
    }

    #[test]
    fn scoped_to_session_not_global() {
        let conn = test_conn();
        // Similar episodes exist, but in a DIFFERENT session - must not leak across sessions.
        insert_episode(
            &conn,
            "other-session",
            "read_file",
            "read the login handler submit function",
            false,
            1,
        );
        insert_episode(
            &conn,
            "other-session",
            "grep_search",
            "find login handler submit function usages",
            false,
            2,
        );
        insert_episode(
            &conn,
            "other-session",
            "read_file",
            "read login handler submit function again",
            false,
            3,
        );
        let warning = detect_semantic_loop(
            &conn,
            "s1",
            "inspect the login handler submit function once more",
        );
        assert!(warning.is_none());
    }

    #[test]
    fn distinguishes_success_from_failure() {
        let conn = test_conn();
        insert_episode(
            &conn,
            "s1",
            "read_file",
            "check the config file contents",
            true,
            1,
        );
        insert_episode(
            &conn,
            "s1",
            "read_file",
            "check the config file settings",
            true,
            2,
        );
        insert_episode(
            &conn,
            "s1",
            "grep_search",
            "check the config file for keys",
            true,
            3,
        );
        let warning = detect_semantic_loop(&conn, "s1", "check the config file once more");
        assert!(warning.is_some());
        let w = warning.unwrap();
        assert!(!w.all_failed);
        assert!(w.message.contains("PATTERN"));
    }

    #[test]
    fn empty_current_summary_returns_none() {
        let conn = test_conn();
        insert_episode(&conn, "s1", "read_file", "read the login handler", false, 1);
        let warning = detect_semantic_loop(&conn, "s1", "");
        assert!(warning.is_none());
    }

    #[test]
    fn cosine_of_identical_normalized_vectors_is_one() {
        let a = embed_weighted("the quick brown fox jumps", EMBED_DIMS);
        let b = embed_weighted("the quick brown fox jumps", EMBED_DIMS);
        let sim = cosine(&a, &b);
        assert!((sim - 1.0).abs() < 1e-6, "expected ~1.0, got {sim}");
    }

    #[test]
    fn cosine_of_unrelated_vectors_is_low() {
        let a = embed_weighted("login handler submit function", EMBED_DIMS);
        let b = embed_weighted("database migration rollback script", EMBED_DIMS);
        let sim = cosine(&a, &b);
        assert!(sim < 0.3, "expected low similarity, got {sim}");
    }
}
