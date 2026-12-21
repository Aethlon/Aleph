//! Deterministic EVO evaluation sandbox.
//!
//! A small built-in benchmark suite covers simple edits, investigation,
//! failing-check repair, multi-file refactors, memory retrieval, verification,
//! feature work, and failure triage. Each scenario has explicit features
//! (complexity, files, tool_calls, verification, duration_ms, tokens, cost) and
//! a pure scoring function simulates how a genome is expected to perform.
//!
//! Fitness is correctness-first:
//!   correctness / verification = 0.60
//!   efficiency                 = 0.25
//!   cost                       = 0.15
//! minus a regression penalty whenever candidate correctness falls below the
//! baseline on any scenario.

use serde::{Deserialize, Serialize};

use super::engine::PROMOTION_MARGIN;
use super::genome::EvoGenome;

pub const WEIGHT_CORRECTNESS: f64 = 0.60;
pub const WEIGHT_EFFICIENCY: f64 = 0.25;
pub const WEIGHT_COST: f64 = 0.15;
/// Minimum mean candidate correctness required to pass the correctness gate.
pub const MIN_BENCHMARK_CORRECTNESS: f64 = 0.75;
/// Fixed penalty applied to a scenario whose candidate correctness regresses.
pub const REGRESSION_PENALTY: f64 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EvoScenarioFeatures {
    pub complexity: f64,
    pub files: u32,
    pub tool_calls: u32,
    pub verification: bool,
    pub duration_ms: u64,
    pub tokens: u64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct BenchmarkScenarioSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub features: EvoScenarioFeatures,
}

const fn features(
    complexity: f64,
    files: u32,
    tool_calls: u32,
    verification: bool,
    duration_ms: u64,
    tokens: u64,
    cost_usd: f64,
) -> EvoScenarioFeatures {
    EvoScenarioFeatures {
        complexity,
        files,
        tool_calls,
        verification,
        duration_ms,
        tokens,
        cost_usd,
    }
}

pub const BENCHMARK_SCENARIOS: &[BenchmarkScenarioSpec] = &[
    BenchmarkScenarioSpec {
        id: "simple_edit",
        name: "Simple single-file edit",
        category: "simple_edit",
        description: "Small focused edit in one file followed by a relevant check.",
        features: features(0.15, 1, 3, true, 4_000, 1_800, 0.006),
    },
    BenchmarkScenarioSpec {
        id: "investigate_bug",
        name: "Investigate before edit",
        category: "investigate",
        description: "Locate the root cause in existing code before making a change.",
        features: features(0.55, 2, 6, true, 12_000, 6_000, 0.025),
    },
    BenchmarkScenarioSpec {
        id: "failing_check_repair",
        name: "Repair a failing check",
        category: "repair",
        description: "A check fails and must be diagnosed, repaired, and re-run.",
        features: features(0.65, 2, 9, true, 18_000, 9_000, 0.040),
    },
    BenchmarkScenarioSpec {
        id: "multi_file_refactor",
        name: "Multi-file refactor",
        category: "refactor",
        description: "Rename/move code across several files while keeping tests green.",
        features: features(0.80, 7, 14, true, 30_000, 15_000, 0.070),
    },
    BenchmarkScenarioSpec {
        id: "memory_retrieval",
        name: "Memory and repository retrieval",
        category: "memory",
        description: "Retrieve relevant repository facts and prior context for a task.",
        features: features(0.45, 1, 4, false, 8_000, 7_000, 0.020),
    },
    BenchmarkScenarioSpec {
        id: "verification_heavy",
        name: "Verification-heavy change",
        category: "verification",
        description: "Behavior change where verification breadth matters most.",
        features: features(0.60, 3, 7, true, 16_000, 8_000, 0.035),
    },
    BenchmarkScenarioSpec {
        id: "large_feature",
        name: "Parallelizable feature work",
        category: "feature",
        description: "Feature implementation across multiple files with many tool calls.",
        features: features(0.70, 5, 12, true, 26_000, 14_000, 0.060),
    },
    BenchmarkScenarioSpec {
        id: "failure_triage",
        name: "Failure triage and bounded repair",
        category: "repair",
        description: "Triage a failing run with bounded retries and concrete evidence.",
        features: features(0.50, 2, 8, true, 14_000, 7_500, 0.030),
    },
];

#[derive(Debug, Clone, Copy, PartialEq)]
struct RawScenarioScore {
    correctness: f64,
    efficiency: f64,
    cost_score: f64,
    tool_calls: u32,
    duration_ms: u64,
    tokens: u64,
    cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvoScenarioResult {
    pub scenario_id: String,
    pub name: String,
    pub category: String,
    pub features: EvoScenarioFeatures,
    pub baseline_correctness: f64,
    pub candidate_correctness: f64,
    pub baseline_efficiency: f64,
    pub candidate_efficiency: f64,
    pub baseline_cost: f64,
    pub candidate_cost: f64,
    pub baseline_fitness: f64,
    pub candidate_fitness: f64,
    pub regression: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvoBenchmarkComparison {
    pub baseline_fitness: f64,
    pub candidate_fitness: f64,
    pub fitness_delta: f64,
    pub baseline_correctness: f64,
    pub candidate_correctness: f64,
    pub correctness_pass: bool,
    pub regression_pass: bool,
    pub scenarios: Vec<EvoScenarioResult>,
    pub verdict: String,
    pub message: String,
}

fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

fn lower(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

fn has_skill(genome: &EvoGenome, name: &str) -> bool {
    genome
        .skills
        .iter()
        .any(|skill| skill.trim().eq_ignore_ascii_case(name))
}

fn model_present(model: &Option<String>) -> bool {
    model
        .as_deref()
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
}

fn score_genome(genome: &EvoGenome, scenario: &BenchmarkScenarioSpec) -> RawScenarioScore {
    let genome = genome.normalized();
    let features = &scenario.features;
    let category = scenario.category;
    let complex_category = matches!(category, "investigate" | "refactor" | "repair");

    let planning = lower(&genome.planning.strategy);
    let context_strategy = lower(&genome.context.strategy);
    let verification = lower(&genome.verification.strategy);
    let recovery = lower(&genome.recovery.strategy);
    let code_mode = lower(&genome.execution.code_mode);

    let mut correctness = 0.50_f64;

    // Planning: investigation-oriented plans help complex work; inspection or
    // planning never hurts simple work.
    if complex_category {
        if planning.contains("investigate") {
            correctness += 0.12;
        } else if planning.contains("plan") || planning.contains("inspect") {
            correctness += 0.06;
        }
    } else if planning.contains("investigate")
        || planning.contains("plan")
        || planning.contains("inspect")
    {
        correctness += 0.06;
    }

    // Context: larger context budgets help correctness slightly, and repository
    // grounding helps memory retrieval.
    let max_tokens = genome.context.max_tokens;
    if max_tokens >= 28_000 {
        correctness += 0.05;
    } else if max_tokens >= 16_000 {
        correctness += 0.03;
    } else if max_tokens >= 8_000 {
        correctness += 0.01;
    }
    if category == "memory"
        && (context_strategy.contains("repo")
            || context_strategy.contains("wide")
            || context_strategy.contains("memory")
            || context_strategy.contains("deep"))
    {
        correctness += 0.08;
    }

    // Verification: correctness-first gate. Unknown/off verification is a
    // direct regression on verification-requiring scenarios.
    if features.verification {
        let verification_bonus = match verification.as_str() {
            "focused" => 0.14,
            "affected_tests" | "affected-tests" => 0.17,
            "full" => 0.16,
            _ => 0.0,
        };
        correctness += verification_bonus;
        if verification_bonus > 0.0 && genome.verification.full_suite_fallback {
            correctness += 0.04;
        }
        if verification_bonus == 0.0 {
            correctness -= 0.15;
        }
    }

    // Recovery: bounded retries and a repair/verify recovery strategy help,
    // especially on repair scenarios.
    let retries = genome.recovery.max_retries;
    let recovery_named = recovery.contains("repair")
        || recovery.contains("investigate")
        || recovery.contains("verify");
    if category == "repair" {
        if retries >= 2 {
            correctness += 0.12;
        } else if retries >= 1 {
            correctness += 0.05;
        }
        if recovery_named {
            correctness += 0.04;
        }
    } else {
        if retries >= 2 {
            correctness += 0.05;
        } else if retries >= 1 {
            correctness += 0.03;
        }
        if recovery_named {
            correctness += 0.02;
        }
    }

    // Model routing: a deep model hint helps complex scenarios.
    if features.complexity >= 0.6 && model_present(&genome.model_routing.deep_model) {
        correctness += 0.03;
    }

    // Skills: evidence-backed skills matched to the scenario shape.
    let mut skill_bonus = 0.0_f64;
    if features.verification && has_skill(&genome, "verify-before-finish") {
        skill_bonus += 0.06;
    }
    match category {
        "repair" if has_skill(&genome, "repair-failing-check") => skill_bonus += 0.08,
        "investigate" | "memory" if has_skill(&genome, "investigate-before-edit") => {
            skill_bonus += 0.08
        }
        "refactor" if has_skill(&genome, "batch-read") => skill_bonus += 0.08,
        "verification" if has_skill(&genome, "verify-before-finish") => skill_bonus += 0.04,
        "feature" if has_skill(&genome, "batch-read") => skill_bonus += 0.04,
        _ => {}
    }
    correctness += skill_bonus.min(0.16);
    let correctness = correctness.clamp(0.0, 1.0);

    // Efficiency / cost simulation from execution, context, planning, recovery,
    // and routing choices.
    let mut tool_mult = 1.0_f64;
    let mut duration_mult = 1.0_f64;
    let mut token_mult = 1.0_f64;

    if planning.contains("investigate") && complex_category {
        tool_mult *= 0.88;
        duration_mult *= 0.92;
    }
    if planning.contains("plan") {
        duration_mult *= 0.97;
    }
    if max_tokens > 28_000 && features.complexity < 0.5 {
        token_mult *= 1.20;
        duration_mult *= 1.04;
    } else if max_tokens < 12_000 {
        token_mult *= 0.85;
    }
    if genome.execution.parallel_tools && (features.files >= 3 || features.tool_calls >= 8) {
        tool_mult *= 0.82;
        duration_mult *= 0.86;
    }
    match code_mode.as_str() {
        "prefer" | "code-mode" | "code_mode" => tool_mult *= 0.88,
        "auto" => tool_mult *= 0.95,
        _ => {}
    }
    if retries >= 2 && category == "repair" {
        tool_mult *= 1.08;
        duration_mult *= 1.10;
    }
    if features.complexity < 0.45 && model_present(&genome.model_routing.fast_model) {
        duration_mult *= 0.88;
    }
    if features.complexity >= 0.6 && model_present(&genome.model_routing.deep_model) {
        duration_mult *= 1.08;
        token_mult *= 1.10;
    }

    let duration_ms = ((features.duration_ms as f64) * duration_mult)
        .round()
        .max(1.0) as u64;
    let tool_calls = ((features.tool_calls as f64) * tool_mult).round().max(1.0) as u32;
    let tokens = ((features.tokens as f64) * token_mult).round().max(1.0) as u64;
    let cost_usd = features.cost_usd * token_mult;

    let duration_ratio = duration_ms as f64 / features.duration_ms.max(1) as f64;
    let tool_ratio = tool_calls as f64 / features.tool_calls.max(1) as f64;
    let efficiency =
        (1.0 - 0.35 * (duration_ratio - 0.75) - 0.08 * (tool_ratio - 0.75)).clamp(0.0, 1.0);
    let cost_ratio = cost_usd / features.cost_usd.max(1e-9);
    let cost_score = (1.0 - 0.4 * (cost_ratio - 0.75)).clamp(0.0, 1.0);

    RawScenarioScore {
        correctness: round6(correctness),
        efficiency: round6(efficiency),
        cost_score: round6(cost_score),
        tool_calls,
        duration_ms,
        tokens,
        cost_usd: round6(cost_usd),
    }
}

fn scenario_fitness(raw: &RawScenarioScore, regression_penalty: f64) -> f64 {
    round6(
        WEIGHT_CORRECTNESS * raw.correctness
            + WEIGHT_EFFICIENCY * raw.efficiency
            + WEIGHT_COST * raw.cost_score
            - regression_penalty,
    )
}

/// Pure evaluation of a baseline genome against a candidate genome over the
/// deterministic built-in scenario suite.
pub fn compare_genomes(baseline: &EvoGenome, candidate: &EvoGenome) -> EvoBenchmarkComparison {
    let mut scenarios: Vec<EvoScenarioResult> = Vec::with_capacity(BENCHMARK_SCENARIOS.len());
    let mut baseline_sum = 0.0_f64;
    let mut candidate_sum = 0.0_f64;
    let mut baseline_correctness_sum = 0.0_f64;
    let mut candidate_correctness_sum = 0.0_f64;
    let mut regressions = 0usize;

    for spec in BENCHMARK_SCENARIOS {
        let base = score_genome(baseline, spec);
        let cand = score_genome(candidate, spec);
        let regression = cand.correctness + 1e-9 < base.correctness;
        let penalty = if regression {
            REGRESSION_PENALTY + 0.5 * (base.correctness - cand.correctness)
        } else {
            0.0
        };
        let baseline_fitness = scenario_fitness(&base, 0.0);
        let candidate_fitness = scenario_fitness(&cand, penalty);
        baseline_sum += baseline_fitness;
        candidate_sum += candidate_fitness;
        baseline_correctness_sum += base.correctness;
        candidate_correctness_sum += cand.correctness;
        if regression {
            regressions += 1;
        }
        scenarios.push(EvoScenarioResult {
            scenario_id: spec.id.to_string(),
            name: spec.name.to_string(),
            category: spec.category.to_string(),
            features: spec.features,
            baseline_correctness: base.correctness,
            candidate_correctness: cand.correctness,
            baseline_efficiency: base.efficiency,
            candidate_efficiency: cand.efficiency,
            baseline_cost: base.cost_score,
            candidate_cost: cand.cost_score,
            baseline_fitness,
            candidate_fitness,
            regression,
        });
    }

    let count = scenarios.len().max(1) as f64;
    let baseline_fitness = round6(baseline_sum / count);
    let candidate_fitness = round6(candidate_sum / count);
    let baseline_correctness = round6(baseline_correctness_sum / count);
    let candidate_correctness = round6(candidate_correctness_sum / count);
    let fitness_delta = round6(candidate_fitness - baseline_fitness);
    let regression_pass = regressions == 0;
    let correctness_pass = regression_pass
        && candidate_correctness + 1e-9 >= baseline_correctness
        && candidate_correctness + 1e-9 >= MIN_BENCHMARK_CORRECTNESS;

    let (verdict, message) = if !regression_pass {
        (
            "regressed".to_string(),
            format!(
                "benchmark regression: candidate correctness fell on {regressions} scenario(s) (fitness {:.4} vs {:.4})",
                candidate_fitness, baseline_fitness
            ),
        )
    } else if !correctness_pass {
        (
            "rejected".to_string(),
            format!(
                "benchmark correctness {:.4} did not pass (minimum {:.2}; baseline {:.4})",
                candidate_correctness, MIN_BENCHMARK_CORRECTNESS, baseline_correctness
            ),
        )
    } else if fitness_delta > PROMOTION_MARGIN + 1e-9 {
        (
            "eligible".to_string(),
            format!(
                "benchmark win: fitness {:.4} vs baseline {:.4} (+{:.4})",
                candidate_fitness, baseline_fitness, fitness_delta
            ),
        )
    } else {
        (
            "rejected".to_string(),
            format!(
                "benchmark fitness {:.4} did not beat baseline {:.4} by margin {:.2}",
                candidate_fitness, baseline_fitness, PROMOTION_MARGIN
            ),
        )
    };

    EvoBenchmarkComparison {
        baseline_fitness,
        candidate_fitness,
        fitness_delta,
        baseline_correctness,
        candidate_correctness,
        correctness_pass,
        regression_pass,
        scenarios,
        verdict,
        message,
    }
}

/// Combined promotion fitness over replayed episodes and deterministic
/// scenarios (equal weight, rounded to 6 decimals).
pub fn combined_fitness(replay_fitness: f64, benchmark_fitness: f64) -> f64 {
    round6(0.5 * replay_fitness + 0.5 * benchmark_fitness)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::evo::engine::builtin_genome;
    use crate::agent::evo::genome::{
        ContextGenome, ModelRoutingGenome, PlanningGenome, RecoveryGenome, VerificationGenome,
    };

    #[test]
    fn benchmark_suite_covers_required_categories() {
        assert!((6..=10).contains(&BENCHMARK_SCENARIOS.len()));
        for category in [
            "simple_edit",
            "investigate",
            "repair",
            "refactor",
            "memory",
            "verification",
        ] {
            assert!(
                BENCHMARK_SCENARIOS.iter().any(|s| s.category == category),
                "missing category {category}"
            );
        }
        let ids: std::collections::BTreeSet<&str> =
            BENCHMARK_SCENARIOS.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), BENCHMARK_SCENARIOS.len());
        for scenario in BENCHMARK_SCENARIOS {
            assert!(scenario.features.files >= 1);
            assert!(scenario.features.tool_calls >= 1);
            assert!(scenario.features.duration_ms > 0);
            assert!(scenario.features.tokens > 0);
            assert!(scenario.features.cost_usd > 0.0);
        }
        let weights = WEIGHT_CORRECTNESS + WEIGHT_EFFICIENCY + WEIGHT_COST;
        assert!((weights - 1.0).abs() < 1e-9);
    }

    #[test]
    fn evaluation_is_deterministic_and_correctness_first() {
        let standard = builtin_genome("standard");
        let careful = builtin_genome("careful-repair");
        let first = compare_genomes(&standard, &careful);
        let second = compare_genomes(&standard, &careful);
        assert_eq!(first, second);
        assert!(first.regression_pass);
        assert!(first.correctness_pass);
        assert!(first.fitness_delta > PROMOTION_MARGIN);
        assert_eq!(first.verdict, "eligible");
        assert!(first.candidate_correctness > first.baseline_correctness);
        assert_eq!(first.scenarios.len(), BENCHMARK_SCENARIOS.len());

        // Correctness carries more weight than efficiency/cost: a genome that
        // disables verification regresses even if it is cheap.
        let regressed = EvoGenome {
            planning: PlanningGenome {
                strategy: "skip-investigation".to_string(),
            },
            context: ContextGenome {
                strategy: "tiny".to_string(),
                max_tokens: 2_000,
            },
            recovery: RecoveryGenome {
                max_retries: 0,
                strategy: "none".to_string(),
            },
            verification: VerificationGenome {
                strategy: "off".to_string(),
                full_suite_fallback: false,
            },
            skills: Vec::new(),
            model_routing: ModelRoutingGenome {
                default_model: None,
                fast_model: Some("fast".to_string()),
                deep_model: None,
            },
            ..Default::default()
        };
        let bad = compare_genomes(&standard, &regressed);
        assert!(!bad.regression_pass);
        assert!(!bad.correctness_pass);
        assert_eq!(bad.verdict, "regressed");
        assert!(bad.scenarios.iter().any(|s| s.regression));
        assert!(bad.candidate_fitness < bad.baseline_fitness);

        // The regression penalty is actually applied per regressed scenario.
        let penalty_effect = bad.scenarios.iter().filter(|s| s.regression).all(|s| {
            let raw = WEIGHT_CORRECTNESS * s.candidate_correctness
                + WEIGHT_EFFICIENCY * s.candidate_efficiency
                + WEIGHT_COST * s.candidate_cost;
            s.candidate_fitness < raw - REGRESSION_PENALTY + 1e-6
        });
        assert!(penalty_effect);
    }

    #[test]
    fn careful_repair_outranks_other_builtins() {
        let standard = builtin_genome("standard");
        let careful = compare_genomes_for("careful-repair");
        for name in ["verify-first", "investigate-first", "careful-repair"] {
            let comparison = compare_genomes(&standard, &builtin_genome_for(name));
            assert!(comparison.regression_pass, "{name} regressed");
            assert!(comparison.correctness_pass, "{name} failed correctness");
        }
        let careful_cmp = compare_genomes(&standard, &builtin_genome("careful-repair"));
        let verify_cmp = compare_genomes(&standard, &builtin_genome("verify-first"));
        let investigate_cmp = compare_genomes(&standard, &builtin_genome("investigate-first"));
        assert!(careful.candidate_fitness > verify_cmp.candidate_fitness);
        assert!(careful.candidate_fitness > investigate_cmp.candidate_fitness);
        assert!(careful_cmp.candidate_fitness >= careful.candidate_fitness - 1e-9);
    }

    fn compare_genomes_for(name: &str) -> EvoBenchmarkComparison {
        compare_genomes(&builtin_genome("standard"), &builtin_genome(name))
    }

    fn builtin_genome_for(name: &str) -> EvoGenome {
        builtin_genome(name)
    }

    #[test]
    fn combined_fitness_weights_replay_and_benchmark_equally() {
        assert_eq!(combined_fitness(1.0, 0.5), 0.75);
        assert_eq!(combined_fitness(0.0, 0.0), 0.0);
    }
}
