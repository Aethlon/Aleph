//! Contextual Thompson sampling for EVO strategy selection (Phase 4).
//!
//! Selection treats each strategy in a scope as a Bernoulli arm: a decisive
//! ground-truth outcome is a win (`verified_success`) or a loss (verification
//! failure, false completion, regression, user correction, timeout).
//! Infrastructure failures, cancellations and unverified runs carry no
//! evidence about the agent and are excluded.
//!
//! The posterior for an arm is Beta and hierarchical:
//!
//! * a weak prior centred on the *active* strategy's observed rate keeps
//!   exploration proportional to demonstrated quality instead of assuming
//!   every untouched arm is average;
//! * per-context-bucket counts are shrunk toward the arm's overall rate, so a
//!   bucket with one observation cannot dominate the arm's whole record.
//!
//! Sampling is seeded by the caller. Production seeds from entropy; tests seed
//! deterministically. Exploration only starts after a scope has accumulated
//! [`MIN_EVIDENCE_TO_EXPLORE`] decisive outcomes, and a sampled challenger never
//! moves the persisted active pointer - it only applies to the current session.

use rand::Rng;

use super::engine::context_bucket;
use super::outcome::EpisodeOutcome;
use super::{EvoEpisode, EvoStrategy};

/// Decisive outcomes in a scope required before an alternative arm may be
/// tried. Below this, selection always keeps the active strategy.
pub const MIN_EVIDENCE_TO_EXPLORE: usize = 8;
/// Pseudo-observations pulling a bucket record toward the arm's overall rate.
pub const SHRINKAGE_PRIOR_TRIALS: f64 = 4.0;
/// Pseudo-observations in the prior centred on the active strategy's rate.
pub const PRIOR_STRENGTH: f64 = 2.0;
/// Probability that a challenger is genuinely better, required to promote it.
pub const PROMOTION_CONFIDENCE: f64 = 0.95;
/// Trials each arm needs before the confidence gate judges a promotion.
pub const MIN_CONFIDENCE_TRIALS: u32 = 4;

/// Context bucket for a task, derived from its goal and intent/context text.
pub fn task_bucket(goal: &str, context: &str) -> &'static str {
    let bucket = context_bucket(&format!("{} {}", goal, context));
    match (context.ends_with(" [vanta:large]"), bucket) {
        (true, "refactor") => "large-refactor",
        (true, "repair") => "large-repair",
        _ => bucket,
    }
}

#[test]
fn repository_size_only_splits_known_repair_and_refactor_contexts() {
    assert_eq!(task_bucket("fix", "code [vanta:large]"), "large-repair");
    assert_eq!(
        task_bucket("rename", "code [vanta:large]"),
        "large-refactor"
    );
    assert_eq!(task_bucket("fix [vanta:large]", "code"), "repair");
    assert_eq!(task_bucket("verify", "code [vanta:large]"), "verification");
}

/// One arm's decisive record, overall and inside one context bucket.
#[derive(Debug, Clone, PartialEq)]
pub struct ArmRecord {
    pub strategy_id: String,
    pub bucket_trials: u32,
    pub bucket_wins: u32,
    pub trials: u32,
    pub wins: u32,
}

impl ArmRecord {
    fn empty(strategy_id: &str) -> Self {
        Self {
            strategy_id: strategy_id.to_string(),
            bucket_trials: 0,
            bucket_wins: 0,
            trials: 0,
            wins: 0,
        }
    }

    pub fn losses(&self) -> u32 {
        self.trials.saturating_sub(self.wins)
    }

    pub fn bucket_losses(&self) -> u32 {
        self.bucket_trials.saturating_sub(self.bucket_wins)
    }
}

/// Classify one episode for the bandit: `Some(true)` win, `Some(false)` loss,
/// `None` when the outcome is not evidence about the strategy. Legacy rows
/// without a ground-truth outcome count only when their own claim fields say
/// the run succeeded with evidence - the same rule replay fitness uses.
pub fn decisive(outcome: EpisodeOutcome, evidence: &str, validated: bool) -> Option<bool> {
    if evidence.trim().is_empty() {
        return None;
    }
    if outcome == EpisodeOutcome::Unverified {
        return if validated { Some(true) } else { None };
    }
    if outcome.is_excluded_from_learning() {
        return None;
    }
    Some(outcome.counts_as_win())
}

/// Build one record per strategy from the scope's episodes. Episodes whose
/// strategy is not in `strategies` are ignored.
pub fn arm_records(
    episodes: &[EvoEpisode],
    strategies: &[EvoStrategy],
    bucket: &str,
) -> Vec<ArmRecord> {
    let mut records: Vec<ArmRecord> = strategies.iter().map(|s| ArmRecord::empty(&s.id)).collect();
    for episode in episodes {
        let Some(record) = records
            .iter_mut()
            .find(|r| r.strategy_id == episode.strategy_id)
        else {
            continue;
        };
        let Some(win) = decisive(
            episode.outcome,
            &episode.evidence,
            super::engine::is_validated_episode(episode),
        ) else {
            continue;
        };
        record.trials += 1;
        if win {
            record.wins += 1;
        }
        if task_bucket(&episode.goal, &episode.context) == bucket {
            record.bucket_trials += 1;
            if win {
                record.bucket_wins += 1;
            }
        }
    }
    records
}

/// Total decisive outcomes across all arms.
pub fn decisive_total(records: &[ArmRecord]) -> usize {
    records.iter().map(|r| r.trials as usize).sum()
}

/// Beta posterior parameters for one arm in one bucket.
///
/// The prior is centred on the active strategy's rate (with `PRIOR_STRENGTH`
/// pseudo-observations), and the bucket record is shrunk toward the arm's
/// overall rate with `SHRINKAGE_PRIOR_TRIALS` pseudo-observations.
pub fn posterior(arm: &ArmRecord, active_rate: f64) -> (f64, f64) {
    let rate = active_rate.clamp(0.0, 1.0);
    let prior_w = PRIOR_STRENGTH * rate;
    let prior_l = PRIOR_STRENGTH * (1.0 - rate);
    let overall_w = arm.wins as f64 + prior_w;
    let overall_l = arm.losses() as f64 + prior_l;
    let overall_rate = overall_w / (overall_w + overall_l);
    let alpha = prior_w + arm.bucket_wins as f64 + SHRINKAGE_PRIOR_TRIALS * overall_rate;
    let beta = prior_l + arm.bucket_losses() as f64 + SHRINKAGE_PRIOR_TRIALS * (1.0 - overall_rate);
    (alpha.max(0.5), beta.max(0.5))
}

/// Draw from Gamma(shape, 1) with the Marsaglia-Tsang method.
fn sample_gamma(rng: &mut impl Rng, shape: f64) -> f64 {
    if shape < 1.0 {
        let u: f64 = rng.gen_range(f64::MIN_POSITIVE..1.0);
        return sample_gamma(rng, shape + 1.0) * u.powf(1.0 / shape);
    }
    let d = shape - 1.0 / 3.0;
    let c = 1.0 / (9.0 * d).sqrt();
    loop {
        let x = standard_normal(rng);
        let v = (1.0 + c * x).powi(3);
        if v <= 0.0 {
            continue;
        }
        let u: f64 = rng.gen();
        if u < 1.0 - 0.0331 * x.powi(4) || u.ln() < 0.5 * x * x + d * (1.0 - v + v.ln()) {
            return d * v;
        }
    }
}

fn standard_normal(rng: &mut impl Rng) -> f64 {
    // Box-Muller; `u` is kept away from zero so the logarithm is finite.
    let u: f64 = rng.gen_range(f64::MIN_POSITIVE..1.0);
    let v: f64 = rng.gen::<f64>();
    (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
}

/// Draw from Beta(a, b) as the ratio of two Gamma draws.
pub fn sample_beta(rng: &mut impl Rng, a: f64, b: f64) -> f64 {
    let x = sample_gamma(rng, a.max(f64::MIN_POSITIVE));
    let y = sample_gamma(rng, b.max(f64::MIN_POSITIVE));
    let total = x + y;
    if total <= 0.0 || !total.is_finite() {
        0.5
    } else {
        (x / total).clamp(0.0, 1.0)
    }
}

/// One selection decision, including the sampled values for observability.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub bucket: &'static str,
    pub chosen: String,
    pub explored: bool,
    pub samples: Vec<(String, f64)>,
}

/// Choose a strategy for one session with Thompson sampling.
///
/// Returns the active strategy unchanged when the scope has too little
/// evidence, when only one arm exists, or when the active arm samples highest.
/// Ties keep the active strategy.
pub fn decide(
    rng: &mut impl Rng,
    active_id: &str,
    records: &[ArmRecord],
    bucket: &'static str,
) -> Decision {
    let keep = Decision {
        bucket,
        chosen: active_id.to_string(),
        explored: false,
        samples: Vec::new(),
    };
    if decisive_total(records) < MIN_EVIDENCE_TO_EXPLORE || records.len() < 2 {
        return keep;
    }
    let active = records.iter().find(|r| r.strategy_id == active_id);
    let Some(active) = active else {
        return keep;
    };
    let active_rate = (active.wins as f64 + 1.0) / (active.trials as f64 + 2.0);
    let mut samples = Vec::with_capacity(records.len());
    let mut best: Option<(String, f64)> = None;
    for record in records {
        let (a, b) = posterior(record, active_rate);
        let value = sample_beta(rng, a, b);
        samples.push((record.strategy_id.clone(), value));
        let better = match &best {
            None => true,
            Some((_, current)) => value > *current + 1e-12,
        };
        if better {
            best = Some((record.strategy_id.clone(), value));
        }
    }
    let chosen = best
        .map(|(id, _)| id)
        .unwrap_or_else(|| active_id.to_string());
    Decision {
        bucket,
        explored: chosen != active_id,
        chosen,
        samples,
    }
}

// ---------------------------------------------------------------------------
// Beta distribution for Bayesian confidence.
// ---------------------------------------------------------------------------

/// Lanczos approximation of `ln Γ(x)`.
fn ln_gamma(x: f64) -> f64 {
    const COEFFICIENTS: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    if x < 0.5 {
        return (std::f64::consts::PI / (std::f64::consts::PI * x).sin().abs()).ln()
            - ln_gamma(1.0 - x);
    }
    let x = x - 1.0;
    let mut sum = COEFFICIENTS[0];
    for (i, coefficient) in COEFFICIENTS.iter().enumerate().skip(1) {
        sum += coefficient / (x + i as f64);
    }
    let t = x + 7.5;
    0.5 * (2.0 * std::f64::consts::PI).ln() + (x + 0.5) * t.ln() - t + sum.ln()
}

/// Continued fraction for the incomplete beta function (Lentz's method).
fn betacf(a: f64, b: f64, x: f64) -> f64 {
    const MAX_ITERATIONS: usize = 200;
    const EPSILON: f64 = 3e-14;
    const TINY: f64 = 1e-300;
    let qab = a + b;
    let qap = a + 1.0;
    let qam = a - 1.0;
    let mut c = 1.0;
    let mut d = 1.0 - qab * x / qap;
    if d.abs() < TINY {
        d = TINY;
    }
    d = 1.0 / d;
    let mut h = d;
    for m in 1..=MAX_ITERATIONS {
        let m = m as f64;
        let m2 = 2.0 * m;
        let mut aa = m * (b - m) * x / ((qam + m2) * (a + m2));
        d = 1.0 + aa * d;
        if d.abs() < TINY {
            d = TINY;
        }
        c = 1.0 + aa / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        h *= d * c;
        aa = -(a + m) * (qab + m) * x / ((a + m2) * (qap + m2));
        d = 1.0 + aa * d;
        if d.abs() < TINY {
            d = TINY;
        }
        c = 1.0 + aa / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        let delta = d * c;
        h *= delta;
        if (delta - 1.0).abs() < EPSILON {
            break;
        }
    }
    h
}

/// Regularized incomplete beta `I_x(a, b)`, the Beta(a, b) CDF.
pub fn beta_cdf(x: f64, a: f64, b: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let ln_front = ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln();
    let front = ln_front.exp();
    let value = if x < (a + 1.0) / (a + b + 2.0) {
        front * betacf(a, b, x) / a
    } else {
        1.0 - front * betacf(b, a, 1.0 - x) / b
    };
    value.clamp(0.0, 1.0)
}

/// Beta(a, b) density.
pub fn beta_pdf(x: f64, a: f64, b: f64) -> f64 {
    if x == 1.0 && b == 1.0 {
        return a;
    }
    if x == 0.0 && a == 1.0 {
        return b;
    }
    if x <= 0.0 || x >= 1.0 {
        return 0.0;
    }
    let ln = ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b)
        + (a - 1.0) * x.ln()
        + (b - 1.0) * (1.0 - x).ln();
    ln.exp()
}

/// Quantile of Beta(a, b) by bisection on the CDF.
pub fn beta_quantile(p: f64, a: f64, b: f64) -> f64 {
    if p <= 0.0 {
        return 0.0;
    }
    if p >= 1.0 {
        return 1.0;
    }
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..120 {
        let mid = 0.5 * (low + high);
        if beta_cdf(mid, a, b) < p {
            low = mid;
        } else {
            high = mid;
        }
    }
    0.5 * (low + high)
}

/// Lower bound of a `level` credible interval for a win rate with `wins` of
/// `trials` (Beta(wins + 1, trials - wins + 1) posterior).
pub fn lower_credible_bound(wins: u32, trials: u32, level: f64) -> f64 {
    let wins = wins.min(trials) as f64;
    let losses = trials as f64 - wins;
    beta_quantile(1.0 - level, wins + 1.0, losses + 1.0)
}

/// `P(rate_a > rate_b)` under independent Beta posteriors with uniform priors.
pub fn probability_better(a_wins: u32, a_trials: u32, b_wins: u32, b_trials: u32) -> f64 {
    let a_wins = a_wins.min(a_trials) as f64;
    let b_wins = b_wins.min(b_trials) as f64;
    let (alpha_a, beta_a) = (a_wins + 1.0, a_trials as f64 - a_wins + 1.0);
    let (alpha_b, beta_b) = (b_wins + 1.0, b_trials as f64 - b_wins + 1.0);
    if (alpha_a, beta_a) == (1.0, 1.0) || (alpha_b, beta_b) == (1.0, 1.0) {
        // One arm has no evidence: the posterior means differ by at most the
        // prior, so the comparison is exactly the mean of the informed CDF.
        return if (alpha_b, beta_b) == (1.0, 1.0) && (alpha_a, beta_a) != (1.0, 1.0) {
            alpha_a / (alpha_a + beta_a)
        } else if (alpha_a, beta_a) == (1.0, 1.0) && (alpha_b, beta_b) != (1.0, 1.0) {
            1.0 - alpha_b / (alpha_b + beta_b)
        } else {
            0.5
        };
    }
    // Simpson integration of f_a(x) * F_b(x) over [0, 1].
    const STEPS: usize = 512;
    let mut total = 0.0;
    for i in 0..=STEPS {
        let x = i as f64 / STEPS as f64;
        let weight = if i == 0 || i == STEPS {
            1.0
        } else if i % 2 == 0 {
            2.0
        } else {
            4.0
        };
        total += weight * beta_pdf(x, alpha_a, beta_a) * beta_cdf(x, alpha_b, beta_b);
    }
    (total / (3.0 * STEPS as f64)).clamp(0.0, 1.0)
}

/// Whether a promotion clears the Bayesian confidence gate.
///
/// The gate only objects when both arms have at least
/// [`MIN_CONFIDENCE_TRIALS`] trials and the challenger lacks confidence.
/// Missing data on either side always blocks promotion.
pub fn meets_bayes_promotion(
    candidate_wins: u32,
    candidate_trials: u32,
    baseline_wins: u32,
    baseline_trials: u32,
) -> bool {
    if candidate_trials < MIN_CONFIDENCE_TRIALS || baseline_trials < MIN_CONFIDENCE_TRIALS {
        return false;
    }
    probability_better(
        candidate_wins,
        candidate_trials,
        baseline_wins,
        baseline_trials,
    ) >= PROMOTION_CONFIDENCE
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::SeedableRng;

    fn episode(strategy: &str, outcome: EpisodeOutcome, bucket_goal: &str) -> EvoEpisode {
        EvoEpisode {
            id: format!("e-{strategy}-{outcome:?}-{bucket_goal}"),
            thread_id: None,
            session_id: format!("s-{strategy}"),
            strategy_id: strategy.to_string(),
            goal: bucket_goal.to_string(),
            context: String::new(),
            success: outcome == EpisodeOutcome::VerifiedSuccess,
            verified: outcome == EpisodeOutcome::VerifiedSuccess,
            validated: outcome == EpisodeOutcome::VerifiedSuccess,
            files_changed: 1,
            tool_calls: 2,
            had_error: false,
            duration_ms: 10,
            evidence: if outcome == EpisodeOutcome::Unverified {
                String::new()
            } else {
                "outcome=independent".to_string()
            },
            created_at_ms: 1,
            outcome,
        }
    }

    fn strategy(id: &str) -> EvoStrategy {
        EvoStrategy {
            id: id.to_string(),
            name: id.to_string(),
            description: String::new(),
            guidance: String::new(),
            verify_before_done: false,
            investigate_first: false,
            max_continuation_nudges: 3,
            generation: 1,
            bot_id: None,
            genome: Default::default(),
            lessons: Vec::new(),
            source: "builtin".to_string(),
            scope: "C:/work".to_string(),
            status: "candidate".to_string(),
            version: 1,
            score: 0.5,
            trials: 0,
            wins: 0,
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    #[test]
    fn bucket_classifies_task_text() {
        assert_eq!(task_bucket("fix the failing test", ""), "repair");
        assert_eq!(task_bucket("refactor module", ""), "refactor");
        assert_eq!(task_bucket("verify the migration", ""), "verification");
        assert_eq!(task_bucket("investigate the crash", ""), "investigation");
        assert_eq!(task_bucket("implement login", ""), "feature");
        assert_eq!(task_bucket("hello world", ""), "general");
    }

    #[test]
    fn decisive_outcomes_exclude_non_evidence() {
        assert_eq!(
            decisive(EpisodeOutcome::VerifiedSuccess, "x", true),
            Some(true)
        );
        assert_eq!(
            decisive(EpisodeOutcome::FalseCompletion, "x", false),
            Some(false)
        );
        assert_eq!(decisive(EpisodeOutcome::Timeout, "x", false), Some(false));
        assert_eq!(decisive(EpisodeOutcome::Cancelled, "x", false), None);
        assert_eq!(
            decisive(EpisodeOutcome::InfrastructureFailure, "x", false),
            None
        );
        assert_eq!(decisive(EpisodeOutcome::Unverified, "", false), None);
        assert_eq!(
            decisive(EpisodeOutcome::Unverified, "legacy", true),
            Some(true)
        );
        assert_eq!(decisive(EpisodeOutcome::VerifiedSuccess, "  ", true), None);
    }

    #[test]
    fn records_split_overall_and_bucket() {
        let strategies = vec![strategy("a"), strategy("b")];
        let episodes = vec![
            episode("a", EpisodeOutcome::VerifiedSuccess, "fix bug"),
            episode("a", EpisodeOutcome::FalseCompletion, "fix bug"),
            episode("a", EpisodeOutcome::VerifiedSuccess, "add feature"),
            episode("a", EpisodeOutcome::Cancelled, "fix bug"),
            episode("b", EpisodeOutcome::VerifiedSuccess, "fix bug"),
        ];
        let records = arm_records(&episodes, &strategies, "repair");
        assert_eq!(records[0].trials, 3);
        assert_eq!(records[0].wins, 2);
        assert_eq!(records[0].bucket_trials, 2);
        assert_eq!(records[0].bucket_wins, 1);
        assert_eq!(records[1].trials, 1);
        assert_eq!(decisive_total(&records), 4);
    }

    #[test]
    fn posterior_is_centred_on_active_rate() {
        let arm = ArmRecord {
            strategy_id: "a".to_string(),
            bucket_trials: 0,
            bucket_wins: 0,
            trials: 10,
            wins: 10,
        };
        let (alpha, beta) = posterior(&arm, 1.0);
        assert!(alpha / (alpha + beta) > 0.85);
        let (alpha, beta) = posterior(&arm, 0.0);
        assert!(alpha / (alpha + beta) < 0.65);
    }

    #[test]
    fn posterior_shrinks_small_bucket_samples() {
        let arm = ArmRecord {
            strategy_id: "a".to_string(),
            bucket_trials: 1,
            bucket_wins: 1,
            trials: 20,
            wins: 5,
        };
        let (alpha, beta) = posterior(&arm, 0.25);
        let rate = alpha / (alpha + beta);
        // One bucket win must not lift the arm to near-certainty.
        assert!(rate < 0.65, "rate {rate}");
        assert!(rate > 0.25, "rate {rate}");
    }

    #[test]
    fn beta_cdf_matches_closed_forms() {
        assert!((beta_cdf(0.3, 1.0, 1.0) - 0.3).abs() < 1e-12);
        assert!((beta_cdf(0.5, 2.0, 1.0) - 0.25).abs() < 1e-10);
        assert!((beta_cdf(0.5, 2.0, 3.0) - 0.6875).abs() < 1e-10);
        assert_eq!(beta_cdf(0.0, 2.0, 3.0), 0.0);
        assert_eq!(beta_cdf(1.0, 2.0, 3.0), 1.0);
    }

    #[test]
    fn quantile_inverts_cdf() {
        for (a, b) in [(2.0, 3.0), (1.0, 9.0), (12.0, 5.0)] {
            for p in [0.05, 0.4, 0.9] {
                let x = beta_quantile(p, a, b);
                assert!((beta_cdf(x, a, b) - p).abs() < 1e-6, "{a} {b} {p}");
            }
        }
    }

    #[test]
    fn credible_bound_orders_with_evidence() {
        let weak = lower_credible_bound(2, 3, 0.95);
        let strong = lower_credible_bound(18, 20, 0.95);
        assert!(strong > weak, "{strong} vs {weak}");
        assert!(strong < 0.9);
        // Uniform prior: the fifth percentile is 0.05.
        assert!((lower_credible_bound(0, 0, 0.95) - 0.05).abs() < 1e-10);
    }

    #[test]
    fn probability_better_is_calibrated() {
        assert!((probability_better(3, 5, 3, 5) - 0.5).abs() < 0.02);
        let strong = probability_better(9, 10, 1, 10);
        assert!(strong > 0.98, "{strong}");
        let reverse = probability_better(1, 10, 9, 10);
        assert!((strong + reverse - 1.0).abs() < 0.02);
        assert!((probability_better(0, 0, 0, 0) - 0.5).abs() < 1e-12);
        assert!(probability_better(5, 5, 0, 0) > 0.7);
        assert!(probability_better(0, 0, 5, 5) < 0.3);
    }

    #[test]
    fn bayes_promotion_requires_confidence_with_enough_data() {
        assert!(!meets_bayes_promotion(1, 2, 1, 2));
        // Enough data and clearly worse: refuse.
        assert!(!meets_bayes_promotion(1, 10, 9, 10));
        // Enough data and clearly better: allow.
        assert!(meets_bayes_promotion(9, 10, 1, 10));
        // Marginal evidence: refuse rather than promote noise.
        assert!(!meets_bayes_promotion(5, 10, 4, 10));
    }

    #[test]
    fn thompson_needs_evidence_before_exploring() {
        let mut rng = StdRng::seed_from_u64(7);
        let records = vec![
            ArmRecord {
                strategy_id: "a".to_string(),
                bucket_trials: 2,
                bucket_wins: 2,
                trials: 2,
                wins: 2,
            },
            ArmRecord {
                strategy_id: "b".to_string(),
                bucket_trials: 0,
                bucket_wins: 0,
                trials: 0,
                wins: 0,
            },
        ];
        let decision = decide(&mut rng, "a", &records, "repair");
        assert_eq!(decision.chosen, "a");
        assert!(!decision.explored);
        assert!(decision.samples.is_empty());
    }

    #[test]
    fn thompson_keeps_a_clearly_better_active() {
        let mut explored = 0;
        for seed in 0..40 {
            let mut rng = StdRng::seed_from_u64(seed);
            let records = vec![
                ArmRecord {
                    strategy_id: "a".to_string(),
                    bucket_trials: 18,
                    bucket_wins: 16,
                    trials: 20,
                    wins: 17,
                },
                ArmRecord {
                    strategy_id: "b".to_string(),
                    bucket_trials: 1,
                    bucket_wins: 0,
                    trials: 10,
                    wins: 2,
                },
            ];
            let decision = decide(&mut rng, "a", &records, "repair");
            assert_eq!(decision.samples.len(), 2);
            if decision.explored {
                explored += 1;
                assert_eq!(decision.chosen, "b");
            }
        }
        assert!(explored <= 8, "explored {explored} of 40");
    }

    #[test]
    fn thompson_tries_a_clearly_better_challenger() {
        let mut wins = 0;
        for seed in 0..40 {
            let mut rng = StdRng::seed_from_u64(seed);
            let records = vec![
                ArmRecord {
                    strategy_id: "a".to_string(),
                    bucket_trials: 1,
                    bucket_wins: 0,
                    trials: 10,
                    wins: 2,
                },
                ArmRecord {
                    strategy_id: "b".to_string(),
                    bucket_trials: 8,
                    bucket_wins: 8,
                    trials: 10,
                    wins: 9,
                },
            ];
            if decide(&mut rng, "a", &records, "repair").chosen == "b" {
                wins += 1;
            }
        }
        assert!(wins >= 30, "challenger chosen {wins} of 40");
    }

    #[test]
    fn thompson_is_deterministic_for_a_seed() {
        let records = vec![
            ArmRecord {
                strategy_id: "a".to_string(),
                bucket_trials: 2,
                bucket_wins: 1,
                trials: 12,
                wins: 7,
            },
            ArmRecord {
                strategy_id: "b".to_string(),
                bucket_trials: 1,
                bucket_wins: 1,
                trials: 12,
                wins: 8,
            },
        ];
        let first = decide(&mut StdRng::seed_from_u64(11), "a", &records, "repair");
        let second = decide(&mut StdRng::seed_from_u64(11), "a", &records, "repair");
        assert_eq!(first, second);
    }
}
