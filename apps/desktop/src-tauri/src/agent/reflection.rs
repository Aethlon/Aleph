//! Post-session reflection: turns a finished harness run into durable memory.
//!
//! Everything here is best-effort by design — the caller (harness) must never
//! fail because reflection could not persist. Each step is logged on error and
//! the functions always return `()`.

use std::collections::{HashMap, HashSet};

/// Truncate `s` to at most `max` characters on char boundaries.
fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

/// Crude stopword list so keywords skew toward meaningful terms.
fn is_stopword(word: &str) -> bool {
    matches!(
        word,
        "the"
            | "and"
            | "for"
            | "with"
            | "that"
            | "this"
            | "from"
            | "have"
            | "you"
            | "your"
            | "will"
            | "would"
            | "should"
            | "could"
            | "there"
            | "their"
            | "what"
            | "when"
            | "where"
            | "which"
            | "while"
            | "please"
            | "want"
            | "need"
            | "make"
            | "like"
            | "into"
            | "about"
            | "than"
            | "then"
            | "them"
            | "they"
            | "were"
            | "was"
            | "are"
            | "not"
            | "but"
            | "how"
            | "all"
            | "can"
            | "just"
            | "more"
            | "only"
            | "over"
            | "very"
    )
}

/// Extract the top `n` keywords from `text` by frequency (stable tie-break).
fn top_keywords(text: &str, n: usize) -> Vec<String> {
    let mut freq: HashMap<String, usize> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        let word = word.trim().to_lowercase();
        if word.chars().count() < 3
            || word.chars().all(|c| c.is_ascii_digit())
            || is_stopword(&word)
        {
            continue;
        }
        if freq
            .insert(word.clone(), freq.get(&word).copied().unwrap_or(0) + 1)
            .is_none()
        {
            order.push(word);
        }
    }
    let mut ranked: Vec<(usize, String)> = order.into_iter().enumerate().collect();
    ranked.sort_by(|(ia, a), (ib, b)| freq[b].cmp(&freq[a]).then_with(|| ia.cmp(ib)));
    ranked.into_iter().take(n).map(|(_, w)| w).collect()
}

/// Count shared words between two strings (for plan-goal overlap ranking).
fn overlap_count(a: &str, b: &str) -> usize {
    let words_a: HashSet<String> = a
        .to_lowercase()
        .split_whitespace()
        .map(|w| w.to_string())
        .collect();
    b.to_lowercase()
        .split_whitespace()
        .filter(|w| words_a.contains(*w))
        .count()
}

/// Persist the summary of a finished session. Shared by post-session
/// reflection and compaction so both paths land in `conversation_summaries`.
async fn store_summary(
    app_handle: &tauri::AppHandle,
    dir: &str,
    session_id: &str,
    body: &str,
    source: &str,
) {
    let topics = top_keywords(source, 3);
    let key_topics = if topics.is_empty() {
        None
    } else {
        Some(topics.join(" "))
    };
    if let Err(e) = crate::memory::conversation::store_conversation_summary(
        app_handle.clone(),
        dir.to_string(),
        session_id.to_string(),
        body.to_string(),
        key_topics,
        1,
    )
    .await
    {
        tracing::warn!(session_id, "reflection: summary not persisted: {}", e);
    }
}

/// Record the outcome of a finished session against the plan library.
async fn record_or_store_plan(
    app_handle: &tauri::AppHandle,
    dir: &str,
    prompt: &str,
    summary: &str,
    mode: &str,
    success: bool,
) {
    let plans = crate::memory::planning::find_similar_plans(
        app_handle.clone(),
        dir.to_string(),
        prompt.to_string(),
        Some(3),
    )
    .await;
    let best = plans.as_ref().ok().and_then(|plans| {
        plans
            .iter()
            .max_by(|a, b| overlap_count(prompt, &a.goal).cmp(&overlap_count(prompt, &b.goal)))
    });

    match best {
        Some(plan) if overlap_count(prompt, &plan.goal) > 0 => {
            if let Err(e) = crate::memory::planning::record_plan_outcome(
                app_handle.clone(),
                dir.to_string(),
                plan.id.clone(),
                success,
            )
            .await
            {
                tracing::debug!("reflection: plan outcome not recorded: {}", e);
            }
        }
        _ => {
            // No overlapping plan: learn a new one on successful runs.
            if success {
                let goal = truncate(prompt, 300);
                let steps = truncate(summary, 2000);
                if let Err(e) = crate::memory::planning::store_plan(
                    app_handle.clone(),
                    dir.to_string(),
                    goal,
                    mode.to_string(),
                    steps,
                    None,
                    None,
                )
                .await
                {
                    tracing::debug!("reflection: plan not stored: {}", e);
                }
            }
        }
    }
}

/// Post-session reflection for a finished harness run. Best-effort; never
/// fails the caller:
///   1. persists the conversation summary (top keywords from the prompt),
///   2. records the plan outcome (or stores a new plan for successful runs),
///   3. writes an execution record,
///   4. proposes a shared-memory runbook entry for agent/build/plan modes,
///   5. publishes `session.memory.updated` on the event bus.
pub async fn run_post_session_reflection(
    app_handle: &tauri::AppHandle,
    dir: &str,
    session_id: &str,
    prompt: &str,
    summary: &str,
    mode: &str,
    success: bool,
) {
    // 1. Conversation summary (fall back to the prompt when the summary is empty).
    let body = if summary.trim().is_empty() {
        prompt
    } else {
        summary
    };
    store_summary(app_handle, dir, session_id, body, prompt).await;

    // 2. Plan outcome / new plan.
    record_or_store_plan(app_handle, dir, prompt, summary, mode, success).await;

    // 3. Execution record for the reflection pass itself.
    if let Err(e) = crate::memory::execution::record_execution(
        app_handle.clone(),
        dir.to_string(),
        session_id.to_string(),
        "harness:reflect".to_string(),
        0,
        success,
        None,
        Some(truncate(prompt, 300)),
    )
    .await
    {
        tracing::debug!("reflection: execution record not written: {}", e);
    }

    // 4. Shared-memory runbook proposal (on success).
    if success && !summary.trim().is_empty() {
        let title = truncate(prompt, 80);
        let body = truncate(summary, 1200);
        if let Err(e) = crate::memory::shared::propose(
            app_handle,
            dir,
            "runbook",
            &title,
            &body,
            vec!["auto".into()],
        ) {
            tracing::debug!("reflection: runbook proposal skipped: {}", e);
        }
    }

    // 5. Signal that memory for this session was updated.
    crate::event_bus::publish(
        "session.memory.updated",
        serde_json::json!({
            "scope": "project",
            "kind": "reflection",
            "summary": "reflected",
            "session_id": session_id,
        }),
    );
}

/// Persist the summary produced by a compaction pass. Best-effort.
pub async fn persist_compaction_summary(
    app_handle: &tauri::AppHandle,
    dir: &str,
    session_id: &str,
    summary: &str,
) {
    store_summary(app_handle, dir, session_id, summary, summary).await;
}
