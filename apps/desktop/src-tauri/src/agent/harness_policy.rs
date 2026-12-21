//! Dynamic harness policy.
//!
//! The agent loop used to read a fixed set of constants for continuation
//! nudges, parallel read fan-out, context section budget and prompt guidance.
//! This module compiles the active EVO strategy genome into one typed
//! [`HarnessPolicy`] that the run loop consumes instead, so EVO can change how
//! the harness behaves without shipping a new build or editing `run_loop.rs`.
//!
//! Hard safety limits stay outside the genome: permissions, write scope,
//! security rules, cancellation, deadlines and runtime budgets are still owned
//! by the kernel and host boundary. The policy only tunes the levers the
//! genome already declares, and every value is clamped here before use.

use crate::agent::evo::{EvoGenome, EvoStrategy};

/// Default read fan-out when the genome enables parallel tools.
pub const DEFAULT_MAX_PARALLEL_READS: usize = 4;
/// Serial read fan-out when the genome disables parallel tools.
pub const SERIAL_MAX_PARALLEL_READS: usize = 1;
/// Floor for the genome context section budget.
pub const MIN_CONTEXT_SECTION_TOKENS: usize = 1_000;
/// Ceiling for the genome context section budget.
pub const MAX_CONTEXT_SECTION_TOKENS: usize = 128_000;

/// Runtime policy compiled from the active EVO strategy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessPolicy {
    pub strategy_id: String,
    pub strategy_name: String,
    pub planning_strategy: String,
    /// Start new tasks with an explicit purpose/plan pass before edits.
    pub plan_first: bool,
    /// Read the relevant code and repository context before editing.
    pub investigate_first: bool,
    /// Require concrete verification evidence before settling.
    pub verify_before_done: bool,
    /// Continuation nudges allowed for a blank or truncated turn.
    pub max_continuation_nudges: u32,
    /// Concurrent read tools the loop may prestart/drain.
    pub max_parallel_reads: usize,
    /// Upper bound for the context section budget on this run.
    pub context_budget_tokens: usize,
    /// Code-mode preference: `auto`, `prefer` or `off`.
    pub code_mode: String,
    /// Recovery retry allowance from the genome.
    pub max_recovery_retries: u32,
    /// Verification strategy label from the genome.
    pub verification_strategy: String,
    /// Whether the harness may fall back to the full suite.
    pub full_suite_fallback: bool,
    /// Skills attached to the genome (advisory prompt hints).
    pub skills: Vec<String>,
}

impl HarnessPolicy {
    /// Compile a policy from one strategy. Missing or unknown fields fall back
    /// to the same defaults the standard built-in genome uses.
    pub fn from_strategy(strategy: &EvoStrategy) -> Self {
        let genome: EvoGenome = strategy.genome.normalized();
        let planning_strategy = genome.planning.strategy.trim().to_ascii_lowercase();
        let plan_first = planning_strategy.contains("plan-then")
            || planning_strategy.contains("investigate-plan")
            || planning_strategy.contains("investigate-before")
            || planning_strategy.contains("plan-before")
            || planning_strategy.contains("plan-first");
        let code_mode = genome.execution.code_mode.trim().to_ascii_lowercase();
        let code_mode = if code_mode.is_empty() {
            "auto".to_string()
        } else {
            code_mode
        };
        let max_parallel_reads = if genome.execution.parallel_tools {
            DEFAULT_MAX_PARALLEL_READS
        } else {
            SERIAL_MAX_PARALLEL_READS
        };
        let context_budget_tokens = (genome.context.max_tokens as usize)
            .clamp(MIN_CONTEXT_SECTION_TOKENS, MAX_CONTEXT_SECTION_TOKENS);
        let nudges = if strategy.max_continuation_nudges == 0 {
            3
        } else {
            strategy.max_continuation_nudges
        };
        Self {
            strategy_id: strategy.id.clone(),
            strategy_name: strategy.name.clone(),
            planning_strategy: genome.planning.strategy,
            plan_first,
            investigate_first: strategy.investigate_first,
            verify_before_done: strategy.verify_before_done,
            max_continuation_nudges: nudges.min(super::evo::recovery::MAX_NUDGES_TOTAL),
            max_parallel_reads,
            context_budget_tokens,
            code_mode,
            max_recovery_retries: genome.recovery.max_retries,
            verification_strategy: genome.verification.strategy,
            full_suite_fallback: genome.verification.full_suite_fallback,
            skills: genome.skills,
        }
    }

    /// Cap a caller-computed context section budget with the genome ceiling.
    pub fn cap_context_sections(&self, default_sections: usize) -> usize {
        default_sections.min(self.context_budget_tokens)
    }

    /// Short single-line policy summary for telemetry and UI.
    pub fn summary_line(&self) -> String {
        format!(
            "strategy={} plan={} investigate={} verify={} nudges={} parallel_reads={} code_mode={} context_tokens={} retries={}",
            self.strategy_name,
            self.planning_strategy,
            self.investigate_first,
            self.verify_before_done,
            self.max_continuation_nudges,
            self.max_parallel_reads,
            self.code_mode,
            self.context_budget_tokens,
            self.max_recovery_retries
        )
    }

    /// Purpose-first briefing appended to the first-turn runtime guidance of a
    /// new task. It makes the model understand the purpose, consult the EVO
    /// strategy, memory and VANTA context already in the prompt, and write a
    /// todo checklist before acting.
    pub fn purpose_briefing(&self) -> String {
        let mut out = String::from(
            "## Purpose-first preflight\n\
             Before you answer or edit, take one quiet pass in this order:\n\
             1. State the purpose in one sentence: what outcome the person actually wants and what \"done\" means for this task.\n\
             2. Use the evidence already in this prompt: the active EVO strategy, memory/continuity, and VANTA repository context. Do not ask for facts they already contain.\n\
             3. Call `todo_write` with a short checklist of the next steps (status pending), mark the current step in_progress while working, and mark each step completed as evidence arrives. The list is shown live to the person beside the composer.\n\
             For a brand-new project, confirm the goal and constraints in the plan before writing files.",
        );
        out.push_str(&format!(
            "\nActive dynamic harness policy: strategy={}; planning={}; investigate_first={}; verify_before_done={}; continuation_nudges={}; parallel_reads={}; code_mode={}; context_budget={} tokens; recovery_retries={}; verification={}{}.",
            self.strategy_name,
            self.planning_strategy,
            self.investigate_first,
            self.verify_before_done,
            self.max_continuation_nudges,
            self.max_parallel_reads,
            self.code_mode,
            self.context_budget_tokens,
            self.max_recovery_retries,
            self.verification_strategy,
            if self.full_suite_fallback {
                " + full suite fallback"
            } else {
                ""
            }
        ));
        if self.plan_first {
            out.push_str(
                "\nThis strategy is plan-first: present the checklist plan before editing.",
            );
        }
        if self.investigate_first {
            out.push_str("\nThis strategy investigates first: read the relevant files and symbols before editing.");
        }
        if self.code_mode == "prefer" {
            out.push_str("\nThis strategy prefers code_mode for batches of related reads, searches, edits and commands.");
        }
        if !self.skills.is_empty() {
            out.push_str(&format!("\nGenome skills: {}.", self.skills.join(", ")));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::evo::{builtin_genome, EvoStrategy};

    fn strategy(name: &str) -> EvoStrategy {
        EvoStrategy {
            id: format!("builtin:{name}"),
            name: name.to_string(),
            description: String::new(),
            guidance: String::new(),
            verify_before_done: true,
            investigate_first: name.contains("investigate"),
            max_continuation_nudges: 3,
            generation: 1,
            bot_id: None,
            genome: builtin_genome(name),
            lessons: Vec::new(),
            source: "builtin".to_string(),
            scope: "test".to_string(),
            status: "active".to_string(),
            version: 1,
            score: 0.5,
            trials: 0,
            wins: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn standard_policy_keeps_default_loop_limits() {
        let policy = HarnessPolicy::from_strategy(&strategy("standard"));
        assert!(!policy.plan_first);
        assert!(!policy.investigate_first);
        assert!(policy.verify_before_done);
        assert_eq!(policy.max_continuation_nudges, 3);
        assert_eq!(policy.max_parallel_reads, DEFAULT_MAX_PARALLEL_READS);
        assert_eq!(policy.cap_context_sections(6_000), 6_000);
        assert_eq!(policy.code_mode, "auto");
        assert_eq!(policy.max_recovery_retries, 1);
    }

    #[test]
    fn careful_repair_policy_comes_from_the_genome() {
        let mut repair = strategy("careful-repair");
        repair.investigate_first = true;
        repair.max_continuation_nudges = 4;
        repair.genome.execution.parallel_tools = false;
        repair.genome.context.max_tokens = 2_000;
        let policy = HarnessPolicy::from_strategy(&repair);
        assert!(policy.plan_first);
        assert!(policy.investigate_first);
        assert_eq!(policy.max_continuation_nudges, 4);
        assert_eq!(policy.max_parallel_reads, SERIAL_MAX_PARALLEL_READS);
        assert_eq!(policy.cap_context_sections(6_000), 2_000);
        assert_eq!(policy.max_recovery_retries, 2);
    }

    #[test]
    fn nudges_are_bounded_by_the_recovery_ceiling() {
        let mut heavy = strategy("standard");
        heavy.max_continuation_nudges = 99;
        let policy = HarnessPolicy::from_strategy(&heavy);
        assert_eq!(
            policy.max_continuation_nudges,
            super::super::evo::recovery::MAX_NUDGES_TOTAL
        );
    }

    #[test]
    fn purpose_briefing_names_purpose_evidence_and_plan() {
        let policy = HarnessPolicy::from_strategy(&strategy("investigate-first"));
        let briefing = policy.purpose_briefing();
        assert!(briefing.contains("State the purpose"));
        assert!(briefing.contains("EVO strategy"));
        assert!(briefing.contains("memory"));
        assert!(briefing.contains("VANTA"));
        assert!(briefing.contains("todo_write"));
        assert!(briefing.contains("checklist"));
        assert!(briefing.contains("plan-first"));
        assert!(briefing.contains("investigates first"));
    }
}
