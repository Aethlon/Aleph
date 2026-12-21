//! Real-time cross-position loop detection for the harness turn engine.
//!
//! The existing no-progress guard in `run_loop.rs` only compares a turn's
//! canonicalized tool signature against the *immediately previous* turn.
//! That misses two common failure modes:
//!
//!   1. Alternating loops: `read_file(a) -> grep(b) -> read_file(a) -> grep(b) -> ...`
//!      Every turn differs from its immediate predecessor, so the adjacent
//!      check never fires even though the agent is stuck.
//!   2. Delayed repeats: the same call resurfaces a few turns later after an
//!      unrelated detour, which is still a real loop but not adjacent.
//!
//! `ActionTracker` keeps short, bounded histories of individual tool calls
//! (not whole turns) and can:
//!   - block a call outright once it has been made 3+ times with the same
//!     normalized arguments inside the window (regardless of position),
//!   - detect A?B?A?B alternation across the last few calls,
//!   - block a tool that keeps failing in a row, and
//!   - remember *identical ineffective* calls across progress resets, so an
//!     agent cannot launder a failing edit by succeeding at something else
//!     in between.
//!
//! Results are recorded with the harness's typed [`ToolOutcome`] plus whether
//! the call mutated the workspace; the outcome is never re-inferred from the
//! model-facing output text. Only a mutation that actually succeeded counts
//! as progress - a partial or failed mutation never resets the repeat window.
//!
//! Argument signatures are hashed, never stored: a single `write_to_file`
//! signature can be a whole file body, and only equality is ever needed.
//!
//! It is intentionally dependency-free (no LLM calls, no embeddings) so it
//! runs inline in the hot path before a tool executes.

use std::collections::VecDeque;
use std::hash::Hasher;
use std::time::{Duration, Instant};

use twox_hash::XxHash64;

use crate::swarm::tools::ToolOutcome;

/// Default cap on calls tracked in the rolling window.
const DEFAULT_MAX_RECORDS: usize = 60;
/// Cap on the ineffective-call ledger, which outlives progress resets.
const MAX_INEFFECTIVE_ENTRIES: usize = 24;
/// Identical ineffective attempts tolerated before the next one is blocked.
const INEFFECTIVE_ATTEMPT_LIMIT: u32 = 2;
/// Consecutive failures of one tool that trigger the variation-loop block.
const CONSECUTIVE_ERROR_LIMIT: usize = 4;

/// One tool invocation, tracked for a bounded window.
#[derive(Debug, Clone)]
struct ActionRecord {
    at: Instant,
    tool_name: String,
    /// Hash of the canonicalized argument signature (see
    /// `normalize_tool_args`). Only equality is ever needed, and a signature
    /// can be a whole file body, so the string itself is never retained.
    args_hash: u64,
    /// Hash of the tool's output, filled in via `record_result` once the
    /// tool has actually run. `None` for calls tracked before execution.
    output_hash: Option<u64>,
    /// Typed result, filled in alongside `output_hash`.
    outcome: Option<ToolOutcome>,
}

/// One ineffective call remembered across progress resets.
#[derive(Debug, Clone)]
struct IneffectiveRepeat {
    tool_name: String,
    args_hash: u64,
    /// Output of the most recent attempt. `attempts` only accumulates while
    /// this stays byte-identical.
    output_hash: u64,
    attempts: u32,
    last_seen: Instant,
    /// Observation epoch at the last attempt. A changed observation since
    /// then grants the call one more attempt instead of blocking it.
    epoch: u64,
}

/// Last output hash seen for a successful non-mutating call, used to notice
/// that an observation actually changed.
#[derive(Debug, Clone)]
struct ObservationMark {
    tool_name: String,
    args_hash: u64,
    output_hash: u64,
    seen_at: Instant,
}

pub struct ActionTracker {
    window: Duration,
    max_records: usize,
    records: VecDeque<ActionRecord>,
    /// Deliberately survives progress resets: it catches stagnation that
    /// straddles them (fail, succeed elsewhere, fail the same way again).
    ineffective: VecDeque<IneffectiveRepeat>,
    observations: VecDeque<ObservationMark>,
    /// Bumped whenever a repeated observation returns different output.
    observation_epoch: u64,
}

/// Outcome of a pre-execution check. `None` means "proceed normally".
pub struct LoopBlock {
    pub message: String,
}

impl ActionTracker {
    pub fn new(window: Duration) -> Self {
        Self {
            window,
            max_records: DEFAULT_MAX_RECORDS,
            records: VecDeque::new(),
            ineffective: VecDeque::new(),
            observations: VecDeque::new(),
            observation_epoch: 0,
        }
    }

    fn prune(&mut self) {
        let now = Instant::now();
        while let Some(front) = self.records.front() {
            if now.duration_since(front.at) > self.window {
                self.records.pop_front();
            } else {
                break;
            }
        }
        while self.records.len() > self.max_records {
            self.records.pop_front();
        }

        let window = self.window;
        self.ineffective
            .retain(|entry| now.duration_since(entry.last_seen) <= window);
        while self.ineffective.len() > MAX_INEFFECTIVE_ENTRIES {
            self.ineffective.pop_front();
        }

        self.observations
            .retain(|mark| now.duration_since(mark.seen_at) <= window);
        while self.observations.len() > self.max_records {
            self.observations.pop_front();
        }
    }

    /// Call before executing a tool. Returns a block message when the same
    /// tool+args has already been attempted 3+ times in the current window,
    /// at ANY position (not just the previous turn) - when the last two
    /// matching attempts produced byte-identical output, when the same tool
    /// keeps failing, or when an identical ineffective call keeps coming back
    /// across progress resets.
    pub fn should_block(&mut self, tool_name: &str, args_sig: &str) -> Option<LoopBlock> {
        self.prune();
        let args_hash = hash_args(args_sig);

        let matching: Vec<&ActionRecord> = self
            .records
            .iter()
            .filter(|r| r.tool_name == tool_name && r.args_hash == args_hash)
            .collect();

        // Rules A and B need a matching call. Rule C does not: it catches a
        // tool that keeps failing with slightly different arguments, which is
        // exactly the "try a variation" loop that has no identical signature.
        if !matching.is_empty() {
            // Rule A: identical output twice already -> block the 3rd identical call.
            let hashes: Vec<u64> = matching.iter().filter_map(|r| r.output_hash).collect();
            if hashes.len() >= 2 && hashes[hashes.len() - 1] == hashes[hashes.len() - 2] {
                return Some(LoopBlock {
                    message: format!(
                        "Blocked: `{tool_name}` was just called with the same arguments and \
                         returned byte-identical output twice in a row. The underlying resource \
                         hasn't changed since your last check - re-reading it again will not \
                         reveal anything new. Use what you already have and take a different \
                         action, or finish the task.",
                    ),
                });
            }

            // Rule B: same tool+args attempted 3+ times in the window, regardless
            // of what ran in between (catches delayed repeats and A-B-A-B). Two
            // completed calls whose output actually changed are progress, so they
            // are allowed to reach a third attempt.
            let outputs_improved =
                hashes.len() >= 2 && hashes[hashes.len() - 1] != hashes[hashes.len() - 2];
            if matching.len() >= 2 && !outputs_improved {
                let span = Instant::now().duration_since(matching[0].at);
                return Some(LoopBlock {
                    message: format!(
                        "Blocked: `{tool_name}` has been called with these exact arguments {} times \
                         in the last {:.0}s, including non-adjacent turns. Repeating it again will not \
                         make progress - change your approach, use a different tool, or finish with \
                         your current findings.",
                        matching.len() + 1,
                        span.as_secs_f32(),
                    ),
                });
            }
        }

        // Rule C: block repeating consecutive errors for the same tool (even with
        // tweaked flags/arguments) once enough failures occur in a row without
        // success. Partial outcomes count as failures.
        let consec_errors = self.consecutive_tool_errors(tool_name);
        if consec_errors >= CONSECUTIVE_ERROR_LIMIT {
            return Some(LoopBlock {
                message: format!(
                    "Blocked: `{tool_name}` has failed {consec_errors} times in a row without succeeding. \
                     Stop retrying variations of `{tool_name}` - inspect the error root cause, read the \
                     failing file/logs, or change strategy.",
                ),
            });
        }

        // Rule D: identical ineffective calls that survived a progress reset.
        // The ledger is not cleared by successful edits, so this catches
        // "fail -> succeed elsewhere -> fail the same way" laundering. A
        // changed observation since the last attempt grants one more try
        // instead of blocking a write that may now be valid.
        //
        // The grant is deliberately NOT consumed here: only `record_result`
        // advances an entry's epoch, so a check for a call that is cancelled
        // or never executes cannot burn the one retry the observation earned.
        if let Some(index) = self
            .ineffective
            .iter()
            .rposition(|e| e.tool_name == tool_name && e.args_hash == args_hash)
        {
            let attempts = self.ineffective[index].attempts;
            if attempts >= INEFFECTIVE_ATTEMPT_LIMIT
                && self.ineffective[index].epoch == self.observation_epoch
            {
                return Some(LoopBlock {
                    message: format!(
                        "Blocked: `{tool_name}` keeps returning the same ineffective result \
                         ({attempts} identical attempts) for these exact arguments, even across \
                         other progress in between. Nothing it depends on has changed, so \
                         repeating it will not make progress - inspect the current state, adjust \
                         the arguments, or try a different approach.",
                    ),
                });
            }
        }

        None
    }

    /// Count contiguous recent failures for `tool_name` looking backwards.
    pub fn consecutive_tool_errors(&self, tool_name: &str) -> usize {
        let mut count = 0usize;
        for rec in self.records.iter().rev() {
            if rec.tool_name != tool_name {
                continue;
            }
            match rec.outcome {
                Some(outcome) if outcome.is_error() => count += 1,
                Some(_) => break,
                // Recorded but not finished yet: it neither proves nor clears
                // a failure streak.
                None => {}
            }
        }
        count
    }

    /// Record a call that was allowed to execute, before its output is known.
    /// Returns a slot index used by `record_result` to attach the result once
    /// the tool call comes back.
    pub fn record_call(&mut self, tool_name: &str, args_sig: &str) -> usize {
        self.prune();
        self.records.push_back(ActionRecord {
            at: Instant::now(),
            tool_name: tool_name.to_string(),
            args_hash: hash_args(args_sig),
            output_hash: None,
            outcome: None,
        });
        while self.records.len() > self.max_records {
            self.records.pop_front();
        }
        self.records.len().saturating_sub(1)
    }

    /// Record the typed result of a call that executed.
    ///
    /// `outcome` is the harness's authoritative [`ToolOutcome`] and `mutated`
    /// says whether any workspace path actually changed. Only a *successful*
    /// mutation is progress: a partial or failed mutation never resets the
    /// repeat window, and an identical ineffective call is remembered even
    /// after unrelated progress.
    pub fn record_result(
        &mut self,
        tool_name: &str,
        args_sig: &str,
        output: &str,
        outcome: ToolOutcome,
        mutated: bool,
    ) {
        self.prune();
        let args_hash = hash_args(args_sig);
        let output_hash = hash_output(output);
        let now = Instant::now();

        if let Some(rec) = self.records.iter_mut().rev().find(|r| {
            r.tool_name == tool_name && r.args_hash == args_hash && r.output_hash.is_none()
        }) {
            rec.output_hash = Some(output_hash);
            rec.outcome = Some(outcome);
        }

        if outcome == ToolOutcome::Succeeded && mutated {
            // A write that landed is progress: the repeat window no longer
            // applies, and this exact call is no longer ineffective.
            self.records.clear();
            self.ineffective
                .retain(|entry| !(entry.tool_name == tool_name && entry.args_hash == args_hash));
            return;
        }

        // A partial or failed mutation changed something but did not succeed.
        // It must never launder the repeat counter, so fall through and keep
        // tracking it as ineffective.

        if outcome == ToolOutcome::Succeeded {
            // A successful non-mutating call is an observation. It also breaks
            // any ineffective streak for the same call.
            self.ineffective
                .retain(|entry| !(entry.tool_name == tool_name && entry.args_hash == args_hash));
            if let Some(index) = self
                .observations
                .iter()
                .rposition(|m| m.tool_name == tool_name && m.args_hash == args_hash)
            {
                // Refresh freshness on every sighting, not only on a change:
                // otherwise an actively used mark ages out of the window and
                // the next real change can no longer be detected.
                self.observations[index].seen_at = now;
                if self.observations[index].output_hash != output_hash {
                    self.observation_epoch = self.observation_epoch.wrapping_add(1);
                    self.observations[index].output_hash = output_hash;
                }
            } else {
                self.observations.push_back(ObservationMark {
                    tool_name: tool_name.to_string(),
                    args_hash,
                    output_hash,
                    seen_at: now,
                });
                while self.observations.len() > self.max_records {
                    self.observations.pop_front();
                }
            }
            return;
        }

        // Failed or Partial: track the identical ineffective repeat.
        if let Some(index) = self
            .ineffective
            .iter()
            .rposition(|e| e.tool_name == tool_name && e.args_hash == args_hash)
        {
            let entry = &mut self.ineffective[index];
            if entry.output_hash == output_hash {
                entry.attempts = entry.attempts.saturating_add(1);
            } else {
                entry.attempts = 1;
            }
            entry.output_hash = output_hash;
            entry.last_seen = now;
            entry.epoch = self.observation_epoch;
        } else {
            self.ineffective.push_back(IneffectiveRepeat {
                tool_name: tool_name.to_string(),
                args_hash,
                output_hash,
                attempts: 1,
                last_seen: now,
                epoch: self.observation_epoch,
            });
            while self.ineffective.len() > MAX_INEFFECTIVE_ENTRIES {
                self.ineffective.pop_front();
            }
        }
    }

    /// Detect A?B?A?B alternation across the last 6 tool calls (3+ full
    /// cycles worth of history). Independent of the exact-signature checks
    /// above so it also catches alternation between tools with slightly
    /// different args each time (e.g. `read_file` at different offsets).
    pub fn detect_alternation(&self) -> Option<(String, String, usize)> {
        let recent: Vec<&str> = self
            .records
            .iter()
            .rev()
            .take(6)
            .map(|r| r.tool_name.as_str())
            .collect();
        if recent.len() < 4 {
            return None;
        }
        // recent[0] is most-recent. Check the A-B-A-B shape.
        if recent[0] == recent[2] && recent[1] == recent[3] && recent[0] != recent[1] {
            let mut cycles = 2usize;
            let mut i = 4;
            while i + 1 < recent.len() && recent[i] == recent[0] && recent[i + 1] == recent[1] {
                cycles += 1;
                i += 2;
            }
            return Some((recent[0].to_string(), recent[1].to_string(), cycles));
        }
        None
    }
}

fn hash_args(args_sig: &str) -> u64 {
    let mut hasher = XxHash64::with_seed(0);
    hasher.write(args_sig.as_bytes());
    hasher.finish()
}

fn hash_output(output: &str) -> u64 {
    let mut hasher = XxHash64::with_seed(0);
    hasher.write(output.as_bytes());
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swarm::tools::ToolOutcome;

    fn tracker() -> ActionTracker {
        ActionTracker::new(Duration::from_secs(300))
    }

    #[test]
    fn allows_first_two_calls() {
        let mut t = tracker();
        assert!(t.should_block("read_file", "path=a.rs").is_none());
        t.record_call("read_file", "path=a.rs");
        assert!(t.should_block("read_file", "path=a.rs").is_none());
        t.record_call("read_file", "path=a.rs");
    }

    #[test]
    fn blocks_third_call_with_same_args() {
        let mut t = tracker();
        t.record_call("read_file", "path=a.rs");
        t.record_call("read_file", "path=a.rs");
        let block = t.should_block("read_file", "path=a.rs");
        assert!(block.is_some());
        assert!(block.unwrap().message.contains("3 times"));
    }

    #[test]
    fn blocks_on_delayed_repeat_not_just_adjacent() {
        let mut t = tracker();
        t.record_call("read_file", "path=a.rs");
        t.record_call("grep_search", "query=foo");
        t.record_call("read_file", "path=a.rs");
        // Two read_file(a.rs) attempts separated by an unrelated tool. The next
        // attempt is the third, so it is blocked even though it is not adjacent.
        let block = t.should_block("read_file", "path=a.rs");
        assert!(block.is_some());
    }

    #[test]
    fn blocks_on_identical_output_before_third_attempt_count() {
        let mut t = tracker();
        for _ in 0..2 {
            t.record_call("read_file", "path=a.rs");
            t.record_result(
                "read_file",
                "path=a.rs",
                "same content",
                ToolOutcome::Succeeded,
                false,
            );
        }
        let block = t.should_block("read_file", "path=a.rs");
        assert!(block.is_some());
        assert!(block.unwrap().message.contains("byte-identical"));
    }

    #[test]
    fn does_not_block_when_output_changes() {
        let mut t = tracker();
        t.record_call("read_file", "path=a.rs");
        t.record_result(
            "read_file",
            "path=a.rs",
            "version 1",
            ToolOutcome::Succeeded,
            false,
        );
        t.record_call("read_file", "path=a.rs");
        t.record_result(
            "read_file",
            "path=a.rs",
            "version 2 - changed",
            ToolOutcome::Succeeded,
            false,
        );
        // Different output each time -> not an identical-output block yet
        // (still allowed until the 3rd raw-count block triggers).
        assert!(t.should_block("read_file", "path=a.rs").is_none());
    }

    #[test]
    fn detects_alternating_pattern() {
        let mut t = tracker();
        t.record_call("read_file", "path=a.rs");
        t.record_call("grep_search", "query=foo");
        t.record_call("read_file", "path=a.rs");
        t.record_call("grep_search", "query=foo");
        let pattern = t.detect_alternation();
        assert!(pattern.is_some());
        let (a, b, cycles) = pattern.unwrap();
        assert_eq!(a, "grep_search"); // most recent tool
        assert_eq!(b, "read_file");
        assert_eq!(cycles, 2);
    }

    #[test]
    fn no_alternation_for_distinct_tools() {
        let mut t = tracker();
        t.record_call("read_file", "path=a.rs");
        t.record_call("grep_search", "query=foo");
        t.record_call("write_to_file", "path=b.rs");
        t.record_call("get_diagnostics", "path=b.rs");
        assert!(t.detect_alternation().is_none());
    }

    #[test]
    fn window_expiry_prunes_old_records() {
        let mut t = ActionTracker::new(Duration::from_millis(10));
        t.record_call("read_file", "path=a.rs");
        t.record_call("read_file", "path=a.rs");
        std::thread::sleep(Duration::from_millis(30));
        // Both prior records should have aged out of the window.
        assert!(t.should_block("read_file", "path=a.rs").is_none());
    }

    #[test]
    fn typed_outcome_counts_consecutive_failures() {
        let mut t = tracker();
        for i in 0..4 {
            let sig = format!("command=test-{i}");
            t.record_call("run_command", &sig);
            t.record_result(
                "run_command",
                &sig,
                "exit code 1",
                ToolOutcome::Failed,
                false,
            );
        }
        let block = t
            .should_block("run_command", "command=test-4")
            .expect("blocked");
        assert!(block.message.contains("4 times in a row"));
    }

    #[test]
    fn partial_or_failed_mutations_never_reset_the_window() {
        for outcome in [ToolOutcome::Partial, ToolOutcome::Failed] {
            let mut t = tracker();
            for _ in 0..2 {
                t.record_call("apply_patch", "patch=abc");
                t.record_result(
                    "apply_patch",
                    "patch=abc",
                    "Patch failed: 1 of 2 hunks applied",
                    outcome,
                    true,
                );
            }
            assert_eq!(
                t.records.len(),
                2,
                "{outcome:?} mutation must not count as progress"
            );
            assert!(t.should_block("apply_patch", "patch=abc").is_some());
        }
    }

    #[test]
    fn successful_mutation_resets_the_window() {
        let mut t = tracker();
        for _ in 0..2 {
            t.record_call("edit_file", "path=a.rs");
            t.record_result(
                "edit_file",
                "path=a.rs",
                "edited",
                ToolOutcome::Succeeded,
                true,
            );
        }
        assert!(t.records.is_empty());
        assert!(t.should_block("edit_file", "path=a.rs").is_none());
    }

    #[test]
    fn detects_identical_ineffective_edit_across_progress_resets() {
        let mut t = tracker();
        for _ in 0..2 {
            t.record_call("edit_file", "path=a.rs old=x new=y");
            t.record_result(
                "edit_file",
                "path=a.rs old=x new=y",
                "Edit failed: old string not found",
                ToolOutcome::Failed,
                false,
            );
        }
        // A successful edit elsewhere clears the rolling window...
        t.record_call("edit_file", "path=b.rs old=1 new=2");
        t.record_result(
            "edit_file",
            "path=b.rs old=1 new=2",
            "edited",
            ToolOutcome::Succeeded,
            true,
        );
        assert!(t.records.is_empty());
        // ...but the identical ineffective edit is still remembered.
        let block = t
            .should_block("edit_file", "path=a.rs old=x new=y")
            .expect("blocked across progress reset");
        assert!(block.message.contains("ineffective"));
    }

    #[test]
    fn changed_observation_grants_ineffective_edit_another_attempt() {
        let mut t = tracker();
        for _ in 0..2 {
            t.record_call("edit_file", "path=a.rs old=x new=y");
            t.record_result(
                "edit_file",
                "path=a.rs old=x new=y",
                "Edit failed: old string not found",
                ToolOutcome::Failed,
                false,
            );
        }
        // Progress elsewhere clears the rolling window but not the ledger.
        t.record_call("edit_file", "path=b.rs old=1 new=2");
        t.record_result(
            "edit_file",
            "path=b.rs old=1 new=2",
            "edited",
            ToolOutcome::Succeeded,
            true,
        );
        // The agent re-reads a.rs and the content has changed since.
        t.record_call("read_file", "path=a.rs");
        t.record_result(
            "read_file",
            "path=a.rs",
            "version 1",
            ToolOutcome::Succeeded,
            false,
        );
        t.record_call("read_file", "path=a.rs");
        t.record_result(
            "read_file",
            "path=a.rs",
            "version 2 - changed",
            ToolOutcome::Succeeded,
            false,
        );

        assert!(
            t.should_block("edit_file", "path=a.rs old=x new=y")
                .is_none(),
            "a changed observation must not block a write that may now be valid"
        );

        // The retry now succeeds and clears the ledger entry.
        t.record_call("edit_file", "path=a.rs old=x new=y");
        t.record_result(
            "edit_file",
            "path=a.rs old=x new=y",
            "edited",
            ToolOutcome::Succeeded,
            true,
        );
        assert!(t.ineffective.is_empty());
    }

    #[test]
    fn unchanged_observation_does_not_grant_another_attempt() {
        let mut t = tracker();
        for _ in 0..2 {
            t.record_call("edit_file", "path=a.rs old=x new=y");
            t.record_result(
                "edit_file",
                "path=a.rs old=x new=y",
                "Edit failed: old string not found",
                ToolOutcome::Failed,
                false,
            );
        }
        t.record_call("edit_file", "path=b.rs old=1 new=2");
        t.record_result(
            "edit_file",
            "path=b.rs old=1 new=2",
            "edited",
            ToolOutcome::Succeeded,
            true,
        );
        // Re-reading the same unchanged content is not new information.
        for _ in 0..2 {
            t.record_call("read_file", "path=a.rs");
            t.record_result(
                "read_file",
                "path=a.rs",
                "unchanged content",
                ToolOutcome::Succeeded,
                false,
            );
        }
        assert!(t
            .should_block("edit_file", "path=a.rs old=x new=y")
            .is_some());
    }

    #[test]
    fn repeated_unchanged_observation_stays_fresh() {
        let mut t = tracker();
        t.record_call("read_file", "path=a.rs");
        t.record_result(
            "read_file",
            "path=a.rs",
            "content",
            ToolOutcome::Succeeded,
            false,
        );
        let first_seen = t.observations.front().unwrap().seen_at;
        std::thread::sleep(Duration::from_millis(2));
        t.record_call("read_file", "path=a.rs");
        t.record_result(
            "read_file",
            "path=a.rs",
            "content",
            ToolOutcome::Succeeded,
            false,
        );
        assert!(
            t.observations.front().unwrap().seen_at > first_seen,
            "an unchanged observation must refresh its mark, or it ages out while still in use"
        );
    }

    #[test]
    fn observation_grant_is_not_consumed_by_a_check() {
        let mut t = tracker();
        for _ in 0..2 {
            t.record_call("edit_file", "path=a.rs old=x new=y");
            t.record_result(
                "edit_file",
                "path=a.rs old=x new=y",
                "Edit failed",
                ToolOutcome::Failed,
                false,
            );
        }
        t.record_call("edit_file", "path=b.rs old=1 new=2");
        t.record_result(
            "edit_file",
            "path=b.rs old=1 new=2",
            "edited",
            ToolOutcome::Succeeded,
            true,
        );
        t.record_call("read_file", "path=a.rs");
        t.record_result(
            "read_file",
            "path=a.rs",
            "version 1",
            ToolOutcome::Succeeded,
            false,
        );
        t.record_call("read_file", "path=a.rs");
        t.record_result(
            "read_file",
            "path=a.rs",
            "version 2",
            ToolOutcome::Succeeded,
            false,
        );

        // The changed observation grants a retry; merely checking for it twice,
        // with no call in between, must not spend it.
        assert!(t
            .should_block("edit_file", "path=a.rs old=x new=y")
            .is_none());
        assert!(t
            .should_block("edit_file", "path=a.rs old=x new=y")
            .is_none());

        // Once an attempt actually runs and fails identically, the grant is spent.
        t.record_call("edit_file", "path=a.rs old=x new=y");
        t.record_result(
            "edit_file",
            "path=a.rs old=x new=y",
            "Edit failed",
            ToolOutcome::Failed,
            false,
        );
        assert!(t
            .should_block("edit_file", "path=a.rs old=x new=y")
            .is_some());
    }

    #[test]
    fn successful_call_breaks_the_ineffective_streak() {
        let mut t = tracker();
        for _ in 0..2 {
            t.record_call("run_command", "command=check");
            t.record_result(
                "run_command",
                "command=check",
                "exit code 1",
                ToolOutcome::Failed,
                false,
            );
        }
        t.record_call("run_command", "command=check");
        t.record_result(
            "run_command",
            "command=check",
            "exit code 0",
            ToolOutcome::Succeeded,
            false,
        );
        assert!(t.should_block("run_command", "command=check").is_none());
    }

    #[test]
    fn window_expiry_prunes_the_ineffective_ledger() {
        let mut t = ActionTracker::new(Duration::from_millis(10));
        for _ in 0..2 {
            t.record_call("edit_file", "a");
            t.record_result("edit_file", "a", "Edit failed", ToolOutcome::Failed, false);
        }
        std::thread::sleep(Duration::from_millis(30));
        assert!(t.should_block("edit_file", "a").is_none());
    }

    #[test]
    fn blocked_call_recorded_as_failure_without_a_prior_record_call_is_tracked() {
        // Policy-blocked calls never reached `record_call` (plan guardrail,
        // kernel deny, loop block). The run loop records their failure from
        // the NotRun funnel instead; that must still land in the ineffective
        // ledger so the identical call is blocked on its next attempt.
        let mut t = tracker();
        for _ in 0..2 {
            t.record_result(
                "run_command",
                "command=rm -rf /etc/haru",
                "Blocked: recursive delete outside the project is blocked for Pilot",
                ToolOutcome::Failed,
                false,
            );
        }
        assert_eq!(t.ineffective.len(), 1);
        assert_eq!(t.ineffective.front().unwrap().attempts, 2);
        let block = t
            .should_block("run_command", "command=rm -rf /etc/haru")
            .expect("identical blocked call tracked as ineffective");
        assert!(block.message.contains("ineffective"), "{}", block.message);
    }

    #[test]
    fn gate_denied_call_with_record_call_counts_toward_consecutive_errors() {
        // The other shape: the call was recorded before the gate denied it,
        // and the denial is recorded as its result. Four in a row must trip
        // the consecutive-error block for the next variant.
        let mut t = tracker();
        for i in 0..4 {
            let sig = format!("command=blocked-variant-{i}");
            t.record_call("run_command", &sig);
            t.record_result(
                "run_command",
                &sig,
                "Blocked: paths outside the project root are blocked for Pilot",
                ToolOutcome::Failed,
                false,
            );
        }
        let block = t
            .should_block("run_command", "command=blocked-variant-4")
            .expect("blocked");
        assert!(
            block.message.contains("4 times in a row"),
            "{}",
            block.message
        );
    }

    #[test]
    fn records_are_bounded() {
        let mut t = tracker();
        for i in 0..(DEFAULT_MAX_RECORDS * 3) {
            t.record_call("read_file", &format!("path={i}"));
        }
        assert!(t.records.len() <= t.max_records);
    }

    #[test]
    fn ineffective_ledger_is_bounded() {
        let mut t = tracker();
        for i in 0..(MAX_INEFFECTIVE_ENTRIES * 3) {
            let sig = format!("path=file-{i}.rs");
            t.record_call("edit_file", &sig);
            t.record_result(
                "edit_file",
                &sig,
                "Edit failed: old string not found",
                ToolOutcome::Failed,
                false,
            );
        }
        assert!(t.ineffective.len() <= MAX_INEFFECTIVE_ENTRIES);
    }

    #[test]
    fn keeps_argument_hashes_not_argument_strings() {
        let mut t = tracker();
        let huge_args = format!("content={}", "x".repeat(1024 * 1024));
        t.record_call("write_to_file", &huge_args);
        let record = t.records.front().expect("recorded");
        assert_eq!(record.args_hash, hash_args(&huge_args));
        // The only string retained for a call is the (short) tool name.
        let retained: usize = t.records.iter().map(|r| r.tool_name.len()).sum();
        assert_eq!(retained, "write_to_file".len());
    }
}
