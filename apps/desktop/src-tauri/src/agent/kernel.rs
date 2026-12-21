//! Workflow kernel — subtle stage markers + checkpoints (pi/opencode port).
//!
//! Stages are NOT enforced phases and are not a model-facing tool: the harness
//! infers them from the tools the model already calls (`detect_stage`) and the
//! model may revisit them freely. Spending a model turn on a stage marker was
//! pure overhead, so `stage` is no longer in the tool schema. `StageTracker`
//! keeps the current stage so the session UI can render progress without hard
//! gating; the `stage` execution arm stays for transcripts recorded before the
//! removal.

pub mod continuation;
pub mod dispatch;
pub mod engine;
pub mod ledger;
pub mod profile;
pub mod signals;
pub mod state;
pub mod tools;
pub mod transition;

pub const STAGES: [&str; 6] = [
    "understand",
    "explore",
    "plan",
    "build",
    "verify",
    "reflect",
];

/// Compact per-stage guidance injected into the system prompt.
pub fn checkpoint_contract(stage: &str) -> &'static str {
    match stage {
        "understand" => {
            "Restate the ask in 1-2 sentences. Note constraints from instructions/memory."
        }
        "explore" => {
            "Read the injected repo snapshot + memory first. Only deep-read what the task touches."
        }
        "plan" => {
            "If >3 files or >5 steps, write .haru/artifacts/plan-{slug}-{ts}.md AND commit a memory plan. Otherwise proceed without an artifact."
        }
        "build" => {
            "Make the smallest coherent change. Prefer edit_file/apply_patch. No broad test suite yet; add a focused regression test when this is a real bug fix or the user asked for one."
        }
        "verify" => {
            "Run the relevant validator (tsc/eslint/cargo test for code, build for web). Fix loops."
        }
        "reflect" => {
            "Optional memory: only when this run produced a durable decision or lesson, record it in the same turn as your last verification call. Never take a separate turn just to write memory."
        }
        _ => "",
    }
}

/// Tracks the current workflow stage of a harness session.
pub struct StageTracker {
    pub current: String,
    pub since_ms: u64,
    pub transitions: u32,
}

impl StageTracker {
    pub fn new() -> Self {
        Self {
            current: "understand".to_string(),
            since_ms: chrono::Utc::now().timestamp_millis() as u64,
            transitions: 0,
        }
    }

    /// Record a stage; returns true if the stage actually changed.
    pub fn record(&mut self, stage: &str) -> bool {
        if stage == self.current {
            return false;
        }
        self.transitions += 1;
        self.since_ms = chrono::Utc::now().timestamp_millis() as u64;
        self.current = stage.to_string();
        true
    }

    /// Best-effort stage inference from a tool name.
    pub fn detect_stage(tool_name: &str) -> Option<String> {
        let stage = match tool_name.to_lowercase().as_str() {
            "view_file" | "view_file_range" | "read_lines" | "batch_read" | "list_dir"
            | "grep_search" | "rg_search" | "find_files" | "memory_search" | "memory_graph"
            | "memory_overview" | "search_web" | "git_status" | "git_diff" => "explore",
            "browser_open" | "browser_snapshot" | "browser_click" | "browser_type"
            | "browser_press" | "browser_hover" | "browser_select" | "browser_check"
            | "browser_scroll" | "browser_evaluate" | "browser_find" | "browser_network"
            | "browser_wait" | "browser_drag" | "browser_perf" => "verify",
            "write_to_file" | "edit_file" | "apply_patch" | "edit_lines" => "build",
            "run_command" => "verify",
            "vanta_memory" | "vanta_note" => "reflect",
            "save_memory_item" => "reflect",
            "todo_write" => "understand",
            _ => return None,
        };
        Some(stage.to_string())
    }
}

impl Default for StageTracker {
    fn default() -> Self {
        Self::new()
    }
}

/// What an explicit turn budget allows on the next iteration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetState {
    /// Under budget (or no budget): run the normal tool-enabled turn.
    Continue,
    /// At budget: run exactly one turn with tools disabled so the work already
    /// done becomes an answer.
    Grace,
    /// The grace turn did not finish either: stop.
    Exhausted,
}

/// An explicit turn budget with one tools-disabled grace turn.
///
/// A hard stop at the cap discards a workspace that is often already correct:
/// the model only ran out of turns while verifying. One final answer turn costs
/// one request and turns "failed with no summary" into an honest partial
/// result. The grace turn can never call a tool, so it cannot extend the work
/// indefinitely.
pub struct TurnBudget {
    max: Option<u64>,
    grace_used: bool,
}

impl TurnBudget {
    pub fn new(max: Option<u64>) -> Self {
        Self {
            max,
            grace_used: false,
        }
    }

    /// Classify the next turn. `turns_used` is the count of turns already
    /// completed. Calling this again at the same count after a grace turn
    /// returns `Exhausted`.
    pub fn check(&mut self, turns_used: u64) -> BudgetState {
        let Some(max) = self.max else {
            return BudgetState::Continue;
        };
        if turns_used < max {
            return BudgetState::Continue;
        }
        if self.grace_used {
            BudgetState::Exhausted
        } else {
            self.grace_used = true;
            BudgetState::Grace
        }
    }

    /// True once the grace turn has begun: the loop must send no tools.
    pub fn tools_disabled(&self) -> bool {
        self.grace_used
    }

    pub fn max(&self) -> Option<u64> {
        self.max
    }

    /// The instruction for the grace turn. It asks for an honest partial report
    /// rather than a claim of completion.
    pub fn grace_prompt(&self) -> String {
        match self.max {
            Some(max) => format!(
                "You have used all {max} turns and no tools are available now. \
                 Do not claim work you did not do. Answer with: what is done, what \
                 remains unfinished, the exact commands you ran and their results, \
                 and any remaining risk. If the task is complete, set done:true."
            ),
            None => "No tools are available now. Answer with what is done, what \
                     remains unfinished, the commands you ran and their results."
                .to_string(),
        }
    }
}

impl Default for TurnBudget {
    fn default() -> Self {
        Self::new(None)
    }
}

/// Lowercase alphanumerics joined by underscores; collapses runs of separators.
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    let mut last_underscore = false;
    for c in s.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            out.push(c);
            last_underscore = false;
        } else if !out.is_empty() && !last_underscore {
            out.push('_');
            last_underscore = true;
        }
    }
    out.trim_end_matches('_').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contracts_cover_all_stages() {
        for stage in STAGES {
            assert!(!checkpoint_contract(stage).is_empty());
        }
        assert_eq!(checkpoint_contract("nope"), "");
    }

    #[test]
    fn build_contract_allows_focused_regression_coverage() {
        let contract = checkpoint_contract("build");
        assert!(contract.contains("No broad test suite"));
        assert!(contract.contains("focused regression test"));
    }

    #[test]
    fn tracker_records_changes() {
        let mut t = StageTracker::new();
        assert!(!t.record("understand"));
        assert!(t.record("explore"));
        assert!(t.record("build"));
        assert!(!t.record("build"));
        assert_eq!(t.transitions, 2);
        assert_eq!(t.current, "build");
    }

    #[test]
    fn detect_maps_tools() {
        assert_eq!(
            StageTracker::detect_stage("view_file").as_deref(),
            Some("explore")
        );
        assert_eq!(
            StageTracker::detect_stage("apply_patch").as_deref(),
            Some("build")
        );
        assert_eq!(
            StageTracker::detect_stage("run_command").as_deref(),
            Some("verify")
        );
        assert_eq!(
            StageTracker::detect_stage("save_memory_item").as_deref(),
            Some("reflect")
        );
        assert_eq!(StageTracker::detect_stage("stage"), None);
    }

    #[test]
    fn slug_clean() {
        assert_eq!(slugify("Fix the / bug!  NOW"), "fix_the_bug_now");
        assert_eq!(slugify("already_fine"), "already_fine");
        assert_eq!(slugify("  "), "");
    }

    #[test]
    fn no_budget_never_limits() {
        let mut budget = TurnBudget::new(None);
        assert_eq!(budget.check(0), BudgetState::Continue);
        assert_eq!(budget.check(10_000), BudgetState::Continue);
        assert!(!budget.tools_disabled());
    }

    #[test]
    fn a_budget_grants_one_tools_disabled_turn_then_stops() {
        let mut budget = TurnBudget::new(Some(3));
        assert_eq!(budget.check(0), BudgetState::Continue);
        assert!(!budget.tools_disabled());
        assert_eq!(budget.check(2), BudgetState::Continue);
        assert_eq!(budget.check(3), BudgetState::Grace);
        assert!(budget.tools_disabled());
        assert_eq!(budget.check(3), BudgetState::Exhausted);
        assert_eq!(budget.check(4), BudgetState::Exhausted);
    }

    #[test]
    fn the_grace_prompt_asks_for_an_honest_partial_report() {
        let prompt = TurnBudget::new(Some(4)).grace_prompt();
        assert!(prompt.contains("4 turns"));
        assert!(prompt.contains("no tools"));
        assert!(prompt.contains("remains unfinished"));
        assert!(prompt.contains("done:true"));
    }
}
