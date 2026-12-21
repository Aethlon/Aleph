//! Pure EVO logic: built-in strategy definitions, failure clustering,
//! mutation proposals, deterministic replay fitness and selection rules.
//!
//! Nothing in this module touches SQLite, the runtime, or any tool. EVO is a
//! learning layer over the ARK kernel; it only produces bounded strategy
//! parameters and evidence-backed recommendations for the caller.

use std::collections::BTreeMap;

use rand::Rng;

use super::genome::{
    ContextGenome, EvoGenome, ExecutionGenome, ModelRoutingGenome, PlanningGenome, RecoveryGenome,
    VerificationGenome,
};
use super::{EvoEpisode, EvoStrategy};

/// A promotion needs at least this many validated episodes in the scope.
pub const MIN_VALIDATED_EPISODES: usize = 2;
/// A candidate must beat the baseline replay fitness by strictly more than this.
pub const PROMOTION_MARGIN: f64 = 0.05;
/// An active strategy whose score/fitness trails its predecessor by more than
/// this (after enough trials) is automatically rolled back.
pub const REGRESSION_MARGIN: f64 = 0.05;
/// Minimum trials under the active strategy before empirical regression is
/// trusted enough to trigger auto-rollback.
pub const MIN_REGRESSION_TRIALS: u32 = 4;
/// Maximum episodes loaded/replayed by one `evolve` pass.
pub const MAX_EPISODES_LOADED: usize = 500;
/// Episodes retained per scope; older rows are pruned additively.
pub const MAX_EPISODES_PER_SCOPE: i64 = 2000;
/// Hard cap on persisted strategies (built-ins + candidates + history) per scope.
pub const MAX_STRATEGIES_PER_SCOPE: usize = 32;
/// Hard cap on candidates considered in one `evolve` pass.
pub const MAX_CANDIDATES_PER_EVOLVE: usize = 6;
/// Guidance injected into prompts is always bounded to this many characters.
pub const MAX_GUIDANCE_CHARS: usize = 700;

/// A built-in strategy template. Built-ins are seeded lazily per scope.
#[derive(Debug, Clone, Copy)]
pub struct BuiltinSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub guidance: &'static str,
    pub verify_before_done: bool,
    pub investigate_first: bool,
    pub max_continuation_nudges: u32,
}

pub const BUILTINS: &[BuiltinSpec] = &[
    BuiltinSpec {
        name: "standard",
        description: "Baseline execution strategy.",
        guidance: "Follow the baseline workflow: inspect the task, make focused changes, run relevant checks, and finish with concrete evidence.",
        verify_before_done: true,
        investigate_first: false,
        max_continuation_nudges: 3,
    },
    BuiltinSpec {
        name: "verify-first",
        description: "Verify each change before declaring completion.",
        guidance: "Run the relevant build, tests, or checks for every change before declaring the task complete; repair failures instead of reporting success early.",
        verify_before_done: true,
        investigate_first: false,
        max_continuation_nudges: 4,
    },
    BuiltinSpec {
        name: "investigate-first",
        description: "Investigate repository context before editing.",
        guidance: "Search and read the relevant code and repository context before editing; ground every change in observed files, symbols, and behavior.",
        verify_before_done: true,
        investigate_first: true,
        max_continuation_nudges: 3,
    },
    BuiltinSpec {
        name: "careful-repair",
        description: "Repair failures with grounded investigation, smaller edits, and an extra verification cycle.",
        guidance: "When something fails, investigate the cause first, make smaller targeted edits, and allow an extra verification cycle before settling.",
        verify_before_done: true,
        investigate_first: true,
        max_continuation_nudges: 4,
    },
];

pub fn builtin_spec(name: &str) -> Option<&'static BuiltinSpec> {
    BUILTINS.iter().find(|spec| spec.name == name)
}

/// Structured genome for each built-in strategy. `standard` equals
/// `EvoGenome::default()`; the others carry distinct planning, context,
/// execution, recovery, verification, skills, and model-routing parameters.
pub fn builtin_genome(name: &str) -> EvoGenome {
    match name {
        "verify-first" => EvoGenome {
            planning: PlanningGenome {
                strategy: "plan-then-verify".to_string(),
            },
            context: ContextGenome {
                strategy: "targeted-tests".to_string(),
                max_tokens: 20_000,
            },
            execution: ExecutionGenome {
                parallel_tools: true,
                code_mode: "off".to_string(),
            },
            recovery: RecoveryGenome {
                max_retries: 2,
                strategy: "verify-repair".to_string(),
            },
            verification: VerificationGenome {
                strategy: "focused".to_string(),
                full_suite_fallback: true,
            },
            skills: vec!["verify-before-finish".to_string()],
            model_routing: ModelRoutingGenome {
                default_model: None,
                fast_model: None,
                deep_model: Some("deep".to_string()),
            },
        },
        "investigate-first" => EvoGenome {
            planning: PlanningGenome {
                strategy: "investigate-before-edit".to_string(),
            },
            context: ContextGenome {
                strategy: "repo-grounded".to_string(),
                max_tokens: 32_000,
            },
            execution: ExecutionGenome {
                parallel_tools: true,
                code_mode: "prefer".to_string(),
            },
            recovery: RecoveryGenome {
                max_retries: 1,
                strategy: "investigate-then-repair".to_string(),
            },
            verification: VerificationGenome {
                strategy: "affected_tests".to_string(),
                full_suite_fallback: true,
            },
            skills: vec![
                "investigate-before-edit".to_string(),
                "batch-read".to_string(),
            ],
            model_routing: ModelRoutingGenome {
                default_model: None,
                fast_model: Some("fast".to_string()),
                deep_model: None,
            },
        },
        "careful-repair" => EvoGenome {
            planning: PlanningGenome {
                strategy: "investigate-plan-small-steps".to_string(),
            },
            context: ContextGenome {
                strategy: "wide-context".to_string(),
                max_tokens: 32_000,
            },
            execution: ExecutionGenome {
                parallel_tools: true,
                code_mode: "auto".to_string(),
            },
            recovery: RecoveryGenome {
                max_retries: 2,
                strategy: "repair-cycle".to_string(),
            },
            verification: VerificationGenome {
                strategy: "focused".to_string(),
                full_suite_fallback: true,
            },
            skills: vec![
                "verify-before-finish".to_string(),
                "investigate-before-edit".to_string(),
                "repair-failing-check".to_string(),
            ],
            model_routing: ModelRoutingGenome {
                default_model: None,
                fast_model: Some("fast".to_string()),
                deep_model: Some("deep".to_string()),
            },
        },
        _ => EvoGenome::default(),
    }
}

/// One cluster of failed/invalid episodes produced by the Failure Analyzer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureCluster {
    pub key: String,
    pub context: String,
    pub kind: String,
    pub count: usize,
    pub episode_ids: Vec<String>,
    pub proposal: String,
}

/// A bounded mutation proposal produced by the Mutation Engine.
#[derive(Debug, Clone, PartialEq)]
pub struct MutationSpec {
    pub name: String,
    pub description: String,
    pub guidance: String,
    pub verify_before_done: bool,
    pub investigate_first: bool,
    pub max_continuation_nudges: u32,
    pub genome: EvoGenome,
    pub source: String,
    pub reason: String,
}

/// Deterministic replay fitness result for one strategy over stored episodes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitnessResult {
    pub score: f64,
    pub validated_count: usize,
    pub failed_count: usize,
}

/// Only episodes whose ground-truth outcome is a verified success and that
/// carry concrete evidence may support a promotion or count as wins. Rows
/// recorded before the outcome ledger existed (or built by in-memory callers)
/// carry the legacy shape and are accepted only while the outcome is unknown;
/// any recorded negative outcome always wins over the old claim fields.
pub fn is_validated_episode(episode: &EvoEpisode) -> bool {
    if episode.evidence.trim().is_empty() {
        return false;
    }
    match episode.outcome {
        super::outcome::EpisodeOutcome::VerifiedSuccess => true,
        super::outcome::EpisodeOutcome::Unverified => {
            episode.validated && episode.success && episode.verified
        }
        _ => false,
    }
}

pub fn context_bucket(context: &str) -> &'static str {
    let lower = context.to_ascii_lowercase();
    if lower.contains("repair")
        || lower.contains("fix")
        || lower.contains("bug")
        || lower.contains("error")
        || lower.contains("fail")
    {
        "repair"
    } else if lower.contains("refactor")
        || lower.contains("cleanup")
        || lower.contains("rename")
        || lower.contains("move")
    {
        "refactor"
    } else if lower.contains("test") || lower.contains("verify") || lower.contains("check") {
        "verification"
    } else if lower.contains("investigate")
        || lower.contains("research")
        || lower.contains("search")
        || lower.contains("find")
    {
        "investigation"
    } else if lower.contains("feature")
        || lower.contains("implement")
        || lower.contains("add")
        || lower.contains("build")
    {
        "feature"
    } else {
        "general"
    }
}

fn cluster_proposal(context: &str, kind: &str, count: usize) -> String {
    match kind {
        "had_error" => format!(
            "context '{context}': {count} failed episode(s) hit errors — investigate the root cause before editing and verify before done."
        ),
        "high_tool_calls" => format!(
            "context '{context}': {count} failed episode(s) used many tool calls — prefer smaller steps and allow an extra continuation/repair cycle."
        ),
        "wide_change" => format!(
            "context '{context}': {count} failed episode(s) touched many files — investigate first to narrow the edit surface."
        ),
        "unverified" => format!(
            "context '{context}': {count} failed episode(s) ended unverified — require verification evidence before completion."
        ),
        "missing_evidence" => format!(
            "context '{context}': {count} failed episode(s) lacked evidence — cite tests or command output before completion."
        ),
        "slow_run" => format!(
            "context '{context}': {count} failed episode(s) ran slowly — investigate first and avoid repeated broad tool calls."
        ),
        _ => format!(
            "context '{context}': {count} invalidated episode(s) — require verified evidence before declaring success."
        ),
    }
}

/// Cluster failed/invalid episodes by context and observable failure shape.
/// Output is deterministic and bounded. Failure clusters only produce
/// proposals; they never count as wins in fitness.
pub fn analyze_failures(episodes: &[EvoEpisode]) -> Vec<FailureCluster> {
    let mut clusters: BTreeMap<String, (String, String, Vec<String>)> = BTreeMap::new();
    let mut record = |context: &str, kind: &str, episode_id: &str| {
        let key = format!("{context}|{kind}");
        let entry = clusters
            .entry(key)
            .or_insert_with(|| (context.to_string(), kind.to_string(), Vec::new()));
        if !entry.2.iter().any(|id| id == episode_id) {
            entry.2.push(episode_id.to_string());
        }
    };

    for episode in episodes {
        if is_validated_episode(episode) {
            continue;
        }
        // Infrastructure failures and cancellations say nothing about the
        // strategy; they neither support a mutation nor count against it.
        if episode.outcome.is_excluded_from_learning()
            && episode.outcome != super::outcome::EpisodeOutcome::Unverified
        {
            continue;
        }
        let context = context_bucket(&episode.context);
        let mut triggered = false;
        if episode.outcome == super::outcome::EpisodeOutcome::FalseCompletion {
            record(context, "false_completion", &episode.id);
            triggered = true;
        }
        if episode.had_error {
            record(context, "had_error", &episode.id);
            triggered = true;
        }
        if episode.tool_calls >= 8 {
            record(context, "high_tool_calls", &episode.id);
            triggered = true;
        }
        if episode.files_changed >= 3 {
            record(context, "wide_change", &episode.id);
            triggered = true;
        }
        if !episode.verified || !episode.success {
            record(context, "unverified", &episode.id);
            triggered = true;
        }
        if episode.evidence.trim().is_empty() {
            record(context, "missing_evidence", &episode.id);
            triggered = true;
        }
        if episode.duration_ms >= 120_000 {
            record(context, "slow_run", &episode.id);
            triggered = true;
        }
        if !triggered {
            record(context, "invalidated", &episode.id);
        }
    }

    let mut out: Vec<FailureCluster> = clusters
        .into_iter()
        .map(|(key, (context, kind, episode_ids))| {
            let count = episode_ids.len();
            let proposal = cluster_proposal(&context, &kind, count);
            FailureCluster {
                key,
                context,
                kind,
                count,
                episode_ids,
                proposal,
            }
        })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.key.cmp(&b.key)));
    out.truncate(12);
    out
}

fn same_params(
    baseline: &EvoStrategy,
    verify_before_done: bool,
    investigate_first: bool,
    max_continuation_nudges: u32,
) -> bool {
    baseline.verify_before_done == verify_before_done
        && baseline.investigate_first == investigate_first
        && baseline.max_continuation_nudges == max_continuation_nudges
}

fn same_shape(
    baseline: &EvoStrategy,
    verify_before_done: bool,
    investigate_first: bool,
    max_continuation_nudges: u32,
    genome: &EvoGenome,
) -> bool {
    same_params(
        baseline,
        verify_before_done,
        investigate_first,
        max_continuation_nudges,
    ) && baseline.genome.normalized() == genome.normalized()
}

fn add_skill(genome: &mut EvoGenome, skill: &str) {
    if !genome
        .skills
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(skill))
    {
        genome.skills.push(skill.to_string());
    }
}

fn failure_kinds_summary(failures: &[FailureCluster]) -> String {
    let mut kinds: Vec<String> = failures
        .iter()
        .map(|cluster| format!("{}:{}", cluster.context, cluster.kind))
        .collect();
    kinds.sort();
    kinds.dedup();
    kinds.truncate(4);
    kinds.join(", ")
}

/// Build bounded candidate mutations from built-in templates plus
/// baseline-adapted variants suggested by the failure clusters.
pub fn propose_mutations(baseline: &EvoStrategy, failures: &[FailureCluster]) -> Vec<MutationSpec> {
    let mut specs: Vec<MutationSpec> = Vec::new();
    for spec in BUILTINS {
        if spec.name == "standard" {
            continue;
        }
        let genome = builtin_genome(spec.name);
        if same_shape(
            baseline,
            spec.verify_before_done,
            spec.investigate_first,
            spec.max_continuation_nudges,
            &genome,
        ) {
            continue;
        }
        specs.push(MutationSpec {
            name: spec.name.to_string(),
            description: spec.description.to_string(),
            guidance: spec.guidance.to_string(),
            verify_before_done: spec.verify_before_done,
            investigate_first: spec.investigate_first,
            max_continuation_nudges: spec.max_continuation_nudges,
            genome,
            source: "builtin".to_string(),
            reason: "built-in candidate template".to_string(),
        });
    }

    let kinds: Vec<&str> = failures
        .iter()
        .map(|cluster| cluster.kind.as_str())
        .collect();
    let has_error = kinds.contains(&"had_error");
    let has_wide = kinds.contains(&"wide_change");
    let has_tool_pressure = kinds.contains(&"high_tool_calls") || kinds.contains(&"slow_run");
    let has_unverified = kinds.contains(&"unverified")
        || kinds.contains(&"missing_evidence")
        || kinds.contains(&"invalidated");
    let variant_nudges = baseline.max_continuation_nudges.max(4).min(5);

    if has_error || has_wide {
        let (verify, investigate, nudges) = (true, true, variant_nudges);
        let mut genome = baseline.genome.normalized();
        genome.planning.strategy = "investigate-before-edit".to_string();
        genome.context.max_tokens = genome.context.max_tokens.max(32_000);
        if genome.context.strategy.trim().is_empty() {
            genome.context.strategy = "repo-grounded".to_string();
        }
        genome.execution.parallel_tools = true;
        if genome.execution.code_mode.trim().is_empty()
            || genome.execution.code_mode.eq_ignore_ascii_case("off")
        {
            genome.execution.code_mode = "prefer".to_string();
        }
        genome.recovery.max_retries = genome.recovery.max_retries.max(2);
        genome.recovery.strategy = "investigate-then-repair".to_string();
        genome.verification.strategy = "affected_tests".to_string();
        genome.verification.full_suite_fallback = true;
        add_skill(&mut genome, "investigate-before-edit");
        add_skill(&mut genome, "repair-failing-check");
        if genome.model_routing.deep_model.is_none() {
            genome.model_routing.deep_model = Some("deep".to_string());
        }
        genome = genome.normalized();
        if !same_shape(baseline, verify, investigate, nudges, &genome) {
            specs.push(MutationSpec {
                name: "repair-adapted".to_string(),
                description: format!(
                    "Adapted from '{}' after recurring error/wide-change failures: investigate first and verify before done.",
                    baseline.name
                ),
                guidance: format!(
                    "{} Focus on investigating causes and narrowing edits before changing files.",
                    baseline.guidance.trim()
                ),
                verify_before_done: verify,
                investigate_first: investigate,
                max_continuation_nudges: nudges,
                genome,
                source: "mutation".to_string(),
                reason: format!("failure clusters: {}", failure_kinds_summary(failures)),
            });
        }
    }
    if has_tool_pressure || has_unverified {
        let (verify, investigate, nudges) = (true, baseline.investigate_first, variant_nudges);
        let mut genome = baseline.genome.normalized();
        if genome.planning.strategy.trim().is_empty() {
            genome.planning.strategy = "inspect-then-edit".to_string();
        }
        genome.context.max_tokens = genome.context.max_tokens.max(24_000);
        if genome.execution.code_mode.trim().is_empty()
            || genome.execution.code_mode.eq_ignore_ascii_case("off")
        {
            genome.execution.code_mode = "prefer".to_string();
        }
        genome.recovery.max_retries = genome.recovery.max_retries.max(2);
        genome.recovery.strategy = "repair-cycle".to_string();
        genome.verification.strategy = "focused".to_string();
        genome.verification.full_suite_fallback = true;
        add_skill(&mut genome, "verify-before-finish");
        add_skill(&mut genome, "batch-read");
        if genome.model_routing.fast_model.is_none() {
            genome.model_routing.fast_model = Some("fast".to_string());
        }
        genome = genome.normalized();
        if !same_shape(baseline, verify, investigate, nudges, &genome) {
            specs.push(MutationSpec {
                name: "guarded-adapted".to_string(),
                description: format!(
                    "Adapted from '{}' after tool-pressure or unverified failures: require evidence and allow an extra verification cycle.",
                    baseline.name
                ),
                guidance: format!(
                    "{} Require concrete verification evidence and use smaller tool steps.",
                    baseline.guidance.trim()
                ),
                verify_before_done: verify,
                investigate_first: investigate,
                max_continuation_nudges: nudges,
                genome,
                source: "mutation".to_string(),
                reason: format!("failure clusters: {}", failure_kinds_summary(failures)),
            });
        }
    }

    specs.truncate(MAX_CANDIDATES_PER_EVOLVE);
    specs
}

/// Uniform crossover: every genome field is inherited from one parent. The
/// result is normalized, so the child stays inside the same bounds as a
/// mutation. Skills are inherited as a set from both parents.
pub fn crossover_genomes(
    parent_a: &EvoGenome,
    parent_b: &EvoGenome,
    rng: &mut impl Rng,
) -> EvoGenome {
    fn pick<T: Clone>(rng: &mut impl Rng, a: &T, b: &T) -> T {
        if rng.gen_bool(0.5) {
            a.clone()
        } else {
            b.clone()
        }
    }
    let a = parent_a.normalized();
    let b = parent_b.normalized();
    let mut skills: Vec<String> = Vec::new();
    for skill in a.skills.iter().chain(b.skills.iter()) {
        if !skills
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(skill))
        {
            skills.push(skill.clone());
        }
    }
    EvoGenome {
        planning: PlanningGenome {
            strategy: pick(rng, &a.planning.strategy, &b.planning.strategy),
        },
        context: ContextGenome {
            strategy: pick(rng, &a.context.strategy, &b.context.strategy),
            max_tokens: pick(rng, &a.context.max_tokens, &b.context.max_tokens),
        },
        execution: ExecutionGenome {
            parallel_tools: pick(
                rng,
                &a.execution.parallel_tools,
                &b.execution.parallel_tools,
            ),
            code_mode: pick(rng, &a.execution.code_mode, &b.execution.code_mode),
        },
        recovery: RecoveryGenome {
            max_retries: pick(rng, &a.recovery.max_retries, &b.recovery.max_retries),
            strategy: pick(rng, &a.recovery.strategy, &b.recovery.strategy),
        },
        verification: VerificationGenome {
            strategy: pick(rng, &a.verification.strategy, &b.verification.strategy),
            full_suite_fallback: pick(
                rng,
                &a.verification.full_suite_fallback,
                &b.verification.full_suite_fallback,
            ),
        },
        skills,
        model_routing: ModelRoutingGenome {
            fast_model: pick(
                rng,
                &a.model_routing.fast_model,
                &b.model_routing.fast_model,
            ),
            deep_model: pick(
                rng,
                &a.model_routing.deep_model,
                &b.model_routing.deep_model,
            ),
            default_model: pick(
                rng,
                &a.model_routing.default_model,
                &b.model_routing.default_model,
            ),
        },
    }
    .normalized()
}

fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

fn validated_episode_alignment(strategy: &EvoStrategy, episode: &EvoEpisode) -> f64 {
    let mut bonus: f64 = 0.0;
    if strategy.verify_before_done {
        bonus += 0.02;
    }
    let complex = episode.had_error
        || episode.files_changed >= 3
        || episode.tool_calls >= 8
        || episode.duration_ms >= 120_000;
    if strategy.investigate_first {
        bonus += 0.04;
        if complex {
            bonus += 0.02;
        }
    }
    if strategy.max_continuation_nudges >= 4 {
        bonus += 0.03;
    } else if strategy.max_continuation_nudges >= 3 {
        bonus += 0.01;
    }
    bonus.min(0.15)
}

fn failed_episode_penalty(strategy: &EvoStrategy, episode: &EvoEpisode) -> f64 {
    let mut penalty: f64 = 0.05;
    if episode.outcome == super::outcome::EpisodeOutcome::FalseCompletion {
        // Claimed success that independent evidence disproved is the most
        // costly failure shape: the caller stopped trusting a wrong result.
        penalty += 0.10;
    }
    if episode.outcome == super::outcome::EpisodeOutcome::Regression {
        penalty += 0.05;
    }
    if (!episode.verified || !episode.success) && !strategy.verify_before_done {
        penalty += 0.05;
    }
    if episode.had_error && !strategy.investigate_first {
        penalty += 0.05;
    }
    if (episode.tool_calls >= 8 || episode.duration_ms >= 120_000)
        && strategy.max_continuation_nudges < 4
    {
        penalty += 0.03;
    }
    if episode.files_changed >= 3 && !strategy.investigate_first {
        penalty += 0.03;
    }
    if episode.evidence.trim().is_empty() {
        penalty += 0.02;
    }
    penalty.min(0.25)
}

/// Compare observed validation rates against the same replay population.
/// Shrink small samples toward the scope mean. Even opposite adjustments
/// cannot bridge the promotion margin without independent replay support.
fn outcome_adjustment(strategy: &EvoStrategy, episodes: &[EvoEpisode]) -> f64 {
    let mut trials = 0;
    let mut wins = 0;
    let mut total = 0u32;
    let mut validated = 0;
    for episode in episodes {
        if episode.evidence.trim().is_empty() || !counts_for_fitness(episode) {
            continue;
        }
        let win = usize::from(is_validated_episode(episode));
        total += 1;
        validated += win;
        if episode.strategy_id == strategy.id {
            trials += 1;
            wins += win;
        }
    }
    if trials < MIN_REGRESSION_TRIALS || total - trials < MIN_REGRESSION_TRIALS {
        return 0.0;
    }
    let expected = trials as f64 * validated as f64 / total as f64;
    0.02 * (wins as f64 - expected) / (trials as f64 + 8.0)
}

/// Whether an episode carries evidence about strategy quality. Unverified
/// runs are unjudged unless their legacy claim fields establish a validated
/// success; infrastructure failures and cancellations are never evidence.
pub fn counts_for_fitness(episode: &EvoEpisode) -> bool {
    match episode.outcome {
        super::outcome::EpisodeOutcome::Unverified => is_validated_episode(episode),
        outcome => !outcome.is_excluded_from_learning(),
    }
}

/// Deterministic replay fitness over stored episodes.
///
/// * Validated episodes contribute `1.0 + alignment bonus`, where the bonus is
///   driven by the strategy's safety parameters (`verify_before_done`,
///   `investigate_first`, `max_continuation_nudges`) and episode complexity
///   (`had_error`, `tool_calls`, `files_changed`, `duration_ms`). Validated
///   evidence is the only positive support.
/// * Failed episodes never add wins. They subtract an average penalty (bounded
///   at 0.25 per episode) that shrinks when the strategy's parameters address
///   the observed failure shape (unverified completion, errors, tool pressure,
///   wide changes, missing evidence).
/// * With zero validated episodes the score is `0.0`; promotion also requires
///   `MIN_VALIDATED_EPISODES` validated episodes in the scope.
pub fn evaluate_fitness(strategy: &EvoStrategy, episodes: &[EvoEpisode]) -> FitnessResult {
    let mut validated_count = 0usize;
    let mut validated_sum = 0.0f64;
    let mut failed_count = 0usize;
    let mut penalty_sum = 0.0f64;
    for episode in episodes {
        if !counts_for_fitness(episode) {
            continue;
        }
        if is_validated_episode(episode) {
            validated_count += 1;
            validated_sum += 1.0 + validated_episode_alignment(strategy, episode);
        } else {
            failed_count += 1;
            penalty_sum += failed_episode_penalty(strategy, episode);
        }
    }
    if validated_count == 0 {
        return FitnessResult {
            score: 0.0,
            validated_count,
            failed_count,
        };
    }
    let validated_score = validated_sum / validated_count as f64;
    let failure_penalty = if failed_count == 0 {
        0.0
    } else {
        penalty_sum / failed_count as f64
    };
    FitnessResult {
        score: round6(validated_score - failure_penalty + outcome_adjustment(strategy, episodes)),
        validated_count,
        failed_count,
    }
}

/// Promotion rule: enough validated evidence and a strict margin over baseline.
pub fn meets_promotion_threshold(
    validated_count: usize,
    baseline_fitness: f64,
    candidate_fitness: f64,
) -> bool {
    validated_count >= MIN_VALIDATED_EPISODES
        && candidate_fitness > baseline_fitness + PROMOTION_MARGIN + 1e-9
}

/// Regression rule used by the Selection Engine before proposing new mutations.
/// The active strategy must have enough trials; it rolls back if its empirical
/// smoothed score or replay fitness trails the previous baseline by the margin.
pub fn should_auto_rollback(
    active: &EvoStrategy,
    previous: &EvoStrategy,
    active_fitness: f64,
    previous_fitness: f64,
    validated_count: usize,
) -> bool {
    if active.id == previous.id || active.trials < MIN_REGRESSION_TRIALS {
        return false;
    }
    let empirical_degraded = active.score + REGRESSION_MARGIN + 1e-9 < previous.score;
    let replay_degraded = validated_count >= MIN_VALIDATED_EPISODES
        && active_fitness + REGRESSION_MARGIN + 1e-9 < previous_fitness;
    empirical_degraded || replay_degraded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::evo::outcome::EpisodeOutcome;

    fn strategy(name: &str, verify: bool, investigate: bool, nudges: u32) -> EvoStrategy {
        let spec = builtin_spec(name);
        EvoStrategy {
            id: format!("test-{name}"),
            name: name.to_string(),
            description: spec.map(|s| s.description).unwrap_or("test").to_string(),
            guidance: spec.map(|s| s.guidance).unwrap_or("test").to_string(),
            verify_before_done: verify,
            investigate_first: investigate,
            max_continuation_nudges: nudges,
            generation: 1,
            bot_id: None,
            genome: builtin_genome(name),
            lessons: Vec::new(),
            source: "test".to_string(),
            scope: "scope".to_string(),
            status: "candidate".to_string(),
            version: 1,
            score: 0.5,
            trials: 0,
            wins: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    fn episode(
        id: &str,
        success: bool,
        verified: bool,
        validated: bool,
        had_error: bool,
        tool_calls: u32,
        files_changed: usize,
        context: &str,
    ) -> EvoEpisode {
        EvoEpisode {
            id: id.to_string(),
            thread_id: None,
            session_id: format!("session-{id}"),
            strategy_id: "test-standard".to_string(),
            goal: "goal".to_string(),
            context: context.to_string(),
            success,
            verified,
            validated,
            files_changed,
            tool_calls,
            had_error,
            duration_ms: 1000,
            evidence: if validated {
                "cargo test passed".to_string()
            } else {
                String::new()
            },
            created_at_ms: 0,
            outcome: if validated {
                EpisodeOutcome::VerifiedSuccess
            } else {
                EpisodeOutcome::Unverified
            },
        }
    }

    #[test]
    fn measured_outcomes_only_break_close_replay_ties() {
        let good = strategy("standard", true, true, 3);
        let mut poor = good.clone();
        poor.id = "other".into();
        let mut history = Vec::new();
        for i in 0..40 {
            let win = i % 2 == 0;
            let mut item = episode(&i.to_string(), win, true, win, false, 2, 1, "code");
            item.strategy_id = if win {
                good.id.clone()
            } else {
                poor.id.clone()
            };
            item.evidence = if win { "passed" } else { "failed" }.into();
            if !win {
                item.outcome = EpisodeOutcome::VerificationFailed;
            }
            history.push(item);
        }
        assert_eq!(outcome_adjustment(&good, &history[..7]), 0.0);
        let better = evaluate_fitness(&good, &history).score;
        let worse = evaluate_fitness(&poor, &history).score;
        assert!(better > worse && better - worse < PROMOTION_MARGIN);
        for item in &mut history {
            if !item.success {
                item.evidence.clear();
            }
        }
        assert_eq!(outcome_adjustment(&poor, &history), 0.0);
    }

    #[test]
    fn builtins_cover_required_strategies() {
        for name in [
            "standard",
            "verify-first",
            "investigate-first",
            "careful-repair",
        ] {
            let spec = builtin_spec(name).expect("builtin exists");
            assert!(!spec.guidance.trim().is_empty());
            assert!(!spec.description.trim().is_empty());
        }
        let standard = builtin_spec("standard").unwrap();
        assert!(standard.verify_before_done);
        assert!(!standard.investigate_first);
        assert_eq!(standard.max_continuation_nudges, 3);
    }

    #[test]
    fn failure_analyzer_clusters_and_proposes_bounded_mutations() {
        let failed = vec![
            episode("f1", false, false, false, true, 12, 5, "fix bug in parser"),
            episode(
                "f2",
                false,
                false,
                false,
                true,
                10,
                4,
                "fix parser regression",
            ),
            episode("f3", true, false, false, false, 2, 1, "verify tests"),
        ];
        let clusters = analyze_failures(&failed);
        assert!(!clusters.is_empty());
        assert!(clusters
            .iter()
            .any(|c| c.kind == "had_error" && c.count == 2));
        assert!(clusters
            .iter()
            .any(|c| c.proposal.contains("context 'repair'")));
        assert!(clusters.len() <= 12);

        let baseline = strategy("standard", true, false, 3);
        let specs = propose_mutations(&baseline, &clusters);
        assert!(!specs.is_empty());
        assert!(specs.len() <= MAX_CANDIDATES_PER_EVOLVE);
        assert!(specs.iter().any(|s| s.name == "careful-repair"));
        assert!(specs.iter().any(|s| s.name == "repair-adapted"));
        assert!(specs
            .iter()
            .all(|s| !(s.verify_before_done == baseline.verify_before_done
                && s.investigate_first == baseline.investigate_first
                && s.max_continuation_nudges == baseline.max_continuation_nudges)));
        // Structured genome fields are mutated, not just legacy flags.
        let repair = specs
            .iter()
            .find(|s| s.name == "repair-adapted")
            .expect("repair-adapted mutation");
        assert_eq!(repair.genome.planning.strategy, "investigate-before-edit");
        assert_eq!(repair.genome.verification.strategy, "affected_tests");
        assert!(repair.genome.recovery.max_retries >= 2);
        assert!(repair
            .genome
            .skills
            .iter()
            .any(|skill| skill == "repair-failing-check"));
        assert!(repair.genome.model_routing.deep_model.is_some());
        let guarded = specs
            .iter()
            .find(|s| s.name == "guarded-adapted")
            .expect("guarded-adapted mutation");
        assert_eq!(guarded.genome.verification.strategy, "focused");
        assert!(guarded.genome.verification.full_suite_fallback);
        assert!(guarded
            .genome
            .skills
            .iter()
            .any(|skill| skill == "verify-before-finish"));
        assert!(guarded.genome.model_routing.fast_model.is_some());
    }

    #[test]
    fn fitness_rewards_validated_evidence_and_penalizes_failures() {
        let standard = strategy("standard", true, false, 3);
        let careful = strategy("careful-repair", true, true, 4);
        let episodes = vec![
            episode("v1", true, true, true, false, 2, 1, "implement feature"),
            episode("v2", true, true, true, false, 2, 1, "implement feature"),
            EvoEpisode {
                outcome: EpisodeOutcome::VerificationFailed,
                evidence: "check failed".into(),
                ..episode("f1", false, false, false, true, 12, 4, "fix bug")
            },
        ];
        let base = evaluate_fitness(&standard, &episodes);
        let cand = evaluate_fitness(&careful, &episodes);
        assert_eq!(base.validated_count, 2);
        assert_eq!(base.failed_count, 1);
        assert!(cand.score > base.score + PROMOTION_MARGIN);
        assert!(meets_promotion_threshold(2, base.score, cand.score));
        assert!(!meets_promotion_threshold(1, base.score, cand.score));

        let failures_only = vec![episode("f1", false, false, false, true, 12, 4, "fix bug")];
        assert_eq!(evaluate_fitness(&careful, &failures_only).score, 0.0);
    }

    #[test]
    fn auto_rollback_detects_empirical_and_replay_regression() {
        let mut active = strategy("careful-repair", true, true, 4);
        active.trials = MIN_REGRESSION_TRIALS;
        active.score = 0.2;
        let mut previous = strategy("standard", true, false, 3);
        previous.trials = 2;
        previous.score = 0.75;
        assert!(should_auto_rollback(&active, &previous, 1.0, 1.0, 2));

        active.score = 0.75;
        assert!(should_auto_rollback(&active, &previous, 0.5, 1.0, 2));
        assert!(!should_auto_rollback(&active, &previous, 0.5, 0.52, 2));
        active.trials = 1;
        active.score = 0.0;
        assert!(!should_auto_rollback(&active, &previous, 0.0, 1.0, 2));
    }

    #[test]
    fn crossover_inherits_only_parent_fields() {
        use rand::rngs::StdRng;
        use rand::SeedableRng;

        let a = builtin_genome("careful-repair");
        let b = builtin_genome("standard");
        let mut rng = StdRng::seed_from_u64(3);
        let child = crossover_genomes(&a, &b, &mut rng);
        assert_eq!(child, child.normalized());
        for (field, from_a, from_b) in [
            (
                child.planning.strategy.clone(),
                a.planning.strategy.clone(),
                b.planning.strategy.clone(),
            ),
            (
                child.verification.strategy.clone(),
                a.verification.strategy.clone(),
                b.verification.strategy.clone(),
            ),
            (
                child.execution.code_mode.clone(),
                a.execution.code_mode.clone(),
                b.execution.code_mode.clone(),
            ),
        ] {
            assert!(field == from_a || field == from_b, "{field}");
        }
        // Skills are the union, deduplicated by normalization.
        for skill in a.skills.iter().chain(b.skills.iter()) {
            assert!(child.skills.iter().any(|s| s.eq_ignore_ascii_case(skill)));
        }
        // Same seed, same child; a parent crossed with itself is itself.
        let mut rng = StdRng::seed_from_u64(3);
        assert_eq!(crossover_genomes(&a, &b, &mut rng), child);
        let mut rng = StdRng::seed_from_u64(9);
        assert_eq!(crossover_genomes(&a, &a, &mut rng), a.normalized());
    }
}
