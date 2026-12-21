//! Execution Continuation Frame: a bounded, derived projection of one run.
//!
//! A projection, not an authority: it never decides a turn, gates a tool or
//! settles a run. It keeps objective, requirement revision, bounded artifacts
//! and unresolved calls, the last verification verdict and an open goal gap,
//! and renders a compact continuation block. No raw tool output, arguments or
//! instructions are stored: an argument fingerprint is hashed on entry.

use std::collections::hash_map::DefaultHasher;
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};

use super::signals::VerificationVerdict;
use crate::swarm::tools::ToolOutcome;

/// Cap on one rendered frame, in UTF-8 bytes.
pub const MAX_RENDER_BYTES: usize = 1_024;
/// Distinct changed paths kept; the most recently touched path survives.
pub const MAX_ARTIFACTS: usize = 12;
/// Unresolved calls kept; a retry updates an entry instead of adding one.
pub const MAX_FAILURES: usize = 8;

const MAX_OBJECTIVE_CHARS: usize = 240;
const MAX_TOOL_CHARS: usize = 48;
const MAX_PATH_CHARS: usize = 160;
const TRUNCATION_MARKER: &str = "\n… (continuation frame truncated)";

#[derive(Debug, Clone, PartialEq, Eq)]
struct FailureEntry {
    tool: String,
    fingerprint: u64,
    outcome: Option<ToolOutcome>,
    attempts: u32,
}

/// A bounded, incremental projection of one run's execution state.
#[derive(Debug, Clone, Default)]
pub struct ContinuationFrame {
    objective: String,
    requirement_revision: i64,
    activity: bool,
    calls: u32,
    ok: u32,
    failed: u32,
    retried: u32,
    unresolved: VecDeque<FailureEntry>,
    artifacts: VecDeque<String>,
    verification: Option<VerificationVerdict>,
    goal_gap: bool,
    focus: Option<String>,
    replan_hint: Option<String>,
}

impl ContinuationFrame {
    pub fn new(objective: &str, requirement_revision: i64) -> Self {
        Self {
            objective: bound_line(objective, MAX_OBJECTIVE_CHARS),
            requirement_revision,
            ..Self::default()
        }
    }

    /// Retarget the frame to a superseding user steer and drop every stale
    /// run-scoped pressure projection (goal gap, old failures, changed files,
    /// verification verdict). Durable state elsewhere is untouched; the frame
    /// renders nothing until the new direction produces activity of its own.
    pub fn supersede(&mut self, objective: &str) {
        let requirement_revision = self.requirement_revision;
        *self = Self::new(objective, requirement_revision);
    }

    /// Record one tool result. `outcome` is `None` when the call never ran;
    /// `args_fingerprint` is the caller's normalized argument signature and is
    /// hashed here, never stored. A retry of the same call updates its entry.
    pub fn record_tool<'a>(
        &mut self,
        tool: &str,
        args_fingerprint: &str,
        outcome: Option<ToolOutcome>,
        artifacts: impl Iterator<Item = &'a String>,
    ) {
        self.activity = true;
        self.calls += 1;
        let tool = bound_line(tool, MAX_TOOL_CHARS);
        let mut hasher = DefaultHasher::new();
        args_fingerprint.hash(&mut hasher);
        let key = hasher.finish();
        let previous = self
            .unresolved
            .iter()
            .position(|entry| entry.tool == tool && entry.fingerprint == key)
            .and_then(|position| self.unresolved.remove(position));
        if previous.is_some() {
            self.retried += 1;
        }
        if outcome == Some(ToolOutcome::Succeeded) {
            self.ok += 1;
        } else {
            self.failed += 1;
            self.unresolved.push_back(FailureEntry {
                tool,
                fingerprint: key,
                outcome,
                attempts: previous.map_or(1, |entry| entry.attempts + 1),
            });
            if self.unresolved.len() > MAX_FAILURES {
                self.unresolved.pop_front();
            }
        }
        for path in artifacts {
            let path = bound_line(path, MAX_PATH_CHARS);
            if path.is_empty() {
                continue;
            }
            if let Some(position) = self.artifacts.iter().position(|entry| entry == &path) {
                self.artifacts.remove(position);
            }
            self.artifacts.push_back(path);
            if self.artifacts.len() > MAX_ARTIFACTS {
                self.artifacts.pop_front();
            }
            // A change after a check means the old verdict no longer holds.
            self.verification = None;
        }
    }

    pub fn note_verification(&mut self, verdict: VerificationVerdict) {
        self.activity = true;
        self.verification = Some(verdict);
    }

    pub fn set_goal_gap(&mut self, gap: bool) {
        self.goal_gap = gap;
        self.activity |= gap;
    }

    /// Surface the live dynamic goal's focus and replan hint. Bounded lines;
    /// never flips `activity` on its own, so a superseded frame still renders
    /// nothing until the new direction produces activity.
    pub fn set_dynamic_guidance(&mut self, focus: Option<&str>, replan_hint: Option<&str>) {
        let focus = focus
            .map(|value| bound_line(value, 200))
            .filter(|value| !value.is_empty());
        let replan_hint = replan_hint
            .map(|value| bound_line(value, 240))
            .filter(|value| !value.is_empty());
        self.focus = focus;
        self.replan_hint = replan_hint;
    }

    /// Render the frame, or an empty string before the first activity.
    pub fn render(&self) -> String {
        if !self.activity {
            return String::new();
        }
        let objective = if self.objective.is_empty() {
            "(not stated)"
        } else {
            self.objective.as_str()
        };
        let mut out = format!(
            "## Continuation frame\nObjective: {objective}\nRequirement revision: r{}\n\
             Progress: {} calls ({} ok, {} failed, {} retried)\n",
            self.requirement_revision, self.calls, self.ok, self.failed, self.retried
        );
        if self.goal_gap {
            out.push_str("Goal gap: open\n");
        }
        if let Some(focus) = &self.focus {
            out.push_str(&format!("Focus: {focus}\n"));
        }
        if let Some(replan_hint) = &self.replan_hint {
            out.push_str(&format!("Replan: {replan_hint}\n"));
        }
        if let Some(verdict) = self.verification {
            out.push_str(&format!("Verification: {}\n", verdict_label(verdict)));
        }
        if let Some(action) = self.next_action() {
            out.push_str(&format!("Next: {action}\n"));
        }
        if !self.unresolved.is_empty() {
            out.push_str("Unresolved:\n");
            for entry in &self.unresolved {
                let label = entry.outcome.map_or("not run", ToolOutcome::label);
                let attempts = (entry.attempts > 1)
                    .then(|| format!(" x{}", entry.attempts))
                    .unwrap_or_default();
                out.push_str(&format!("- {} {label}{attempts}\n", entry.tool));
            }
        }
        if !self.artifacts.is_empty() {
            let shown: Vec<&str> = self.artifacts.iter().map(String::as_str).collect();
            out.push_str(&format!("Changed files: {}\n", shown.join(", ")));
        }
        truncate_bytes(&out, MAX_RENDER_BYTES, TRUNCATION_MARKER)
    }

    /// The next concrete action implied by the recorded state.
    fn next_action(&self) -> Option<&'static str> {
        if self.goal_gap {
            return Some("close the goal gap");
        }
        match self.verification {
            Some(VerificationVerdict::Failed | VerificationVerdict::Unavailable) => {
                Some("repair the failed check and re-verify")
            }
            Some(VerificationVerdict::NotRun) | None if !self.artifacts.is_empty() => {
                Some("verify the changed files")
            }
            _ if !self.unresolved.is_empty() => Some("check prior effects before retrying"),
            _ => None,
        }
    }
}

fn verdict_label(verdict: VerificationVerdict) -> &'static str {
    match verdict {
        VerificationVerdict::NotRun => "not run",
        VerificationVerdict::Passed => "passed",
        VerificationVerdict::Skipped => "skipped",
        VerificationVerdict::Unavailable => "unavailable",
        VerificationVerdict::Failed => "failed",
    }
}

/// Collapse one field to a single bounded line.
fn bound_line(text: &str, max_chars: usize) -> String {
    let single: String = text
        .chars()
        .take(max_chars * 4)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = crate::llm::redact_secrets(&single)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let kept: String = collapsed
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect();
    format!("{kept}…")
}

fn truncate_bytes(text: &str, max_bytes: usize, marker: &str) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let marker = if marker.len() < max_bytes { marker } else { "" };
    let mut end = (max_bytes - marker.len()).min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{marker}", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> ContinuationFrame {
        ContinuationFrame::new("fix the parser", 7)
    }

    fn no_artifacts<'a>() -> std::iter::Empty<&'a String> {
        std::iter::empty()
    }

    #[test]
    fn an_empty_frame_renders_nothing_until_activity() {
        let mut frame = frame();
        assert!(frame.render().is_empty());
        frame.record_tool(
            "view_file",
            "path=src/main.rs",
            Some(ToolOutcome::Succeeded),
            no_artifacts(),
        );
        let render = frame.render();
        assert!(render.contains("Objective: fix the parser"));
        assert!(render.contains("Requirement revision: r7"));
        assert!(render.contains("1 calls (1 ok, 0 failed, 0 retried)"));
        assert!(!render.contains("complete") && !render.contains("done"));
    }

    #[test]
    fn a_retry_updates_one_failure_instead_of_duplicating_it() {
        let mut frame = frame();
        frame.record_tool("run_command", "cargo test", None, no_artifacts());
        frame.record_tool(
            "run_command",
            "cargo test",
            Some(ToolOutcome::Failed),
            no_artifacts(),
        );
        let render = frame.render();
        assert_eq!(render.matches("- run_command").count(), 1);
        assert!(render.contains("failed x2"));
        assert!(render.contains("1 retried"));
        assert!(render.contains("Next: check prior effects before retrying"));
        frame.set_goal_gap(true);
        assert!(frame.render().contains("Next: close the goal gap"));
        frame.record_tool(
            "run_command",
            "cargo test",
            Some(ToolOutcome::Succeeded),
            no_artifacts(),
        );
        assert!(!frame.render().contains("- run_command"));
        assert!(frame.render().contains("2 retried"));
    }

    #[test]
    fn changes_are_deduped_bounded_and_invalidate_the_verdict() {
        let mut frame = frame();
        frame.note_verification(VerificationVerdict::Passed);
        let changed = vec!["src/a.rs".to_string(), "src/a.rs".to_string()];
        frame.record_tool(
            "edit_file",
            "a",
            Some(ToolOutcome::Succeeded),
            changed.iter(),
        );
        assert_eq!(frame.artifacts.len(), 1);
        let render = frame.render();
        assert!(!render.contains("Verification:"));
        assert!(render.contains("Next: verify the changed files"));
        let many: Vec<String> = (0..MAX_ARTIFACTS + 4)
            .map(|i| format!("src/f{i}.rs"))
            .collect();
        frame.record_tool("edit_file", "b", Some(ToolOutcome::Succeeded), many.iter());
        assert_eq!(frame.artifacts.len(), MAX_ARTIFACTS);
        let newest = format!("src/f{}.rs", MAX_ARTIFACTS + 3);
        assert_eq!(frame.artifacts.back(), Some(&newest));
    }

    #[test]
    fn the_render_is_byte_bounded_and_char_safe() {
        let mut frame = ContinuationFrame::new(&"é".repeat(10_000), 1);
        let many: Vec<String> = (0..MAX_ARTIFACTS + 40).map(|i| format!("é{i}")).collect();
        for (index, path) in many.iter().enumerate() {
            frame.record_tool(
                "edit_file",
                &format!("args {index}"),
                Some(ToolOutcome::Failed),
                std::iter::once(path),
            );
        }
        let render = frame.render();
        assert!(render.len() <= MAX_RENDER_BYTES);
        assert!(render.is_char_boundary(render.len()));
    }

    #[test]
    fn superseding_steer_clears_stale_goal_gap_and_old_objective_pressure() {
        let mut frame = ContinuationFrame::new("OLD_OBJECTIVE fix the parser", 4);
        let changed = vec!["src/main.rs".to_string()];
        frame.record_tool(
            "edit_file",
            "path=src/main.rs",
            Some(ToolOutcome::Failed),
            changed.iter(),
        );
        frame.note_verification(VerificationVerdict::Failed);
        frame.set_goal_gap(true);
        let before = frame.render();
        assert!(before.contains("OLD_OBJECTIVE"));
        assert!(before.contains("Goal gap: open"));
        assert!(before.contains("Next: close the goal gap"));

        frame.supersede("okay nvm it is working fine right now :)");
        assert!(
            frame.render().is_empty(),
            "no stale continuation pressure before new activity"
        );
        assert!(!frame.render().contains("OLD_OBJECTIVE"));
        assert!(!frame.render().contains("Goal gap"));
        assert!(!frame.render().contains("src/main.rs"));

        frame.record_tool(
            "run_command",
            "cargo test",
            Some(ToolOutcome::Succeeded),
            no_artifacts(),
        );
        let after = frame.render();
        assert!(after.contains("okay nvm it is working fine right now :)"));
        assert!(after.contains("Requirement revision: r4"));
        assert!(!after.contains("OLD_OBJECTIVE"));
        assert!(!after.contains("Goal gap"));
        assert!(!after.contains("Next: close the goal gap"));
        assert!(!after.contains("repair the failed check"));
    }

    #[test]
    fn dynamic_focus_and_replan_render_only_with_activity_and_clear_on_supersede() {
        let mut frame = frame();
        frame.set_dynamic_guidance(Some("Change approach"), Some("try a different tool"));
        assert!(frame.render().is_empty(), "focus alone is not activity");
        frame.record_tool(
            "view_file",
            "path=src/main.rs",
            Some(ToolOutcome::Succeeded),
            no_artifacts(),
        );
        let render = frame.render();
        assert!(render.contains("Focus: Change approach"));
        assert!(render.contains("Replan: try a different tool"));
        frame.supersede("run tests");
        assert!(frame.render().is_empty());
        frame.record_tool(
            "run_command",
            "cargo test",
            Some(ToolOutcome::Succeeded),
            no_artifacts(),
        );
        let render = frame.render();
        assert!(!render.contains("Change approach"));
        assert!(!render.contains("Replan:"));
    }
}
