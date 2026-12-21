//! Task-type model routing.
//!
//! Which model should answer this? The answer depends on what the task is
//! (does it need tool calls? vision? long context? reasoning?), what it is
//! allowed to cost, and whether the user wants it to stay on their machine.
//! That is a scoring problem, not a lookup, so it lives here as one
//! deterministic function with an explainable `reason` string - the harness
//! logs it, and a routing decision nobody can explain is a routing decision
//! nobody can debug.
//!
//! No network, no clock, no RNG: same inputs always produce the same decision.

use std::fmt::Write as _;

use serde::Serialize;

use super::catalog::{self, ModelInfo, ProviderKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Planning,
    Coding,
    FastSearch,
    Summarization,
    Vision,
    Review,
    Classification,
}

impl TaskKind {
    /// Native tool calling is required (or strongly preferred) for this kind.
    pub fn needs_tools(&self) -> bool {
        matches!(
            self,
            TaskKind::Planning | TaskKind::Coding | TaskKind::Review
        )
    }

    /// The task's value depends on the model actually reasoning rather than
    /// pattern-matching.
    pub fn needs_reasoning(&self) -> bool {
        matches!(
            self,
            TaskKind::Planning | TaskKind::Coding | TaskKind::Review
        )
    }

    pub fn needs_vision(&self) -> bool {
        matches!(self, TaskKind::Vision)
    }

    /// Latency matters more than per-call quality.
    pub fn latency_sensitive(&self) -> bool {
        matches!(
            self,
            TaskKind::FastSearch | TaskKind::Classification | TaskKind::Summarization
        )
    }

    /// Refusal to use context is far worse than a slightly wrong answer here.
    pub fn context_sensitive(&self) -> bool {
        matches!(
            self,
            TaskKind::Coding | TaskKind::Planning | TaskKind::Review
        )
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            TaskKind::Planning => "planning",
            TaskKind::Coding => "coding",
            TaskKind::FastSearch => "fast_search",
            TaskKind::Summarization => "summarization",
            TaskKind::Vision => "vision",
            TaskKind::Review => "review",
            TaskKind::Classification => "classification",
        }
    }
}

/// Default candidate ordering per task kind, best-first.
///
/// These are curated starting points, not a hardcoded routing table: callers
/// pass their configured models in `candidates` and the router scores them.
/// The ordering below only supplies (a) the ordering bonus for models the
/// catalog agrees are good at this job and (b) the candidate set when a caller
/// has no preference at all.
pub fn candidates_for_kind(kind: TaskKind) -> &'static [&'static str] {
    match kind {
        TaskKind::Coding => &[
            "anthropic/claude-sonnet-5",
            "kimi/kimi-k2.7-code",
            "openai/gpt-5.6-sol",
            "deepseek/deepseek-v4-pro",
            "glm/glm-5.2",
            "ollama/qwen3-coder:30b",
        ],
        TaskKind::Planning => &[
            "anthropic/claude-opus-5",
            "openai/gpt-5.6-sol",
            "anthropic/claude-sonnet-5",
            "deepseek/deepseek-v4-pro",
            "glm/glm-5.2",
        ],
        TaskKind::FastSearch => &[
            "openai/gpt-5.6-luna",
            "gemini/gemini-3.5-flash-lite",
            "deepseek/deepseek-v4-flash",
            "glm/glm-4.7-flashx",
            "groq/llama-3.3-70b-versatile",
        ],
        TaskKind::Summarization => &[
            "gemini/gemini-3.5-flash",
            "openai/gpt-5.6-luna",
            "anthropic/claude-haiku-4-5",
            "grok/grok-4.3",
        ],
        TaskKind::Vision => &[
            "gemini/gemini-3.5-pro",
            "openai/gpt-5.6-sol",
            "anthropic/claude-sonnet-5",
            "ollama/llama3.2-vision",
        ],
        TaskKind::Review => &[
            "anthropic/claude-opus-5",
            "anthropic/claude-sonnet-5",
            "openai/gpt-5.6-sol",
            "deepseek/deepseek-v4-pro",
        ],
        TaskKind::Classification => &[
            "glm/glm-4.7-flashx",
            "openai/gpt-5.6-luna",
            "deepseek/deepseek-v4-flash",
            "mistral/ministral-8b-latest",
        ],
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteRequest {
    pub kind: TaskKind,
    /// Candidates as `"<provider>/<model>"` or a bare model id (resolved
    /// across the whole catalog). Empty means "use
    /// [`candidates_for_kind`]".
    pub candidates: Vec<String>,
    /// Prefer a local server. Local models are free and private, so this is a
    /// strong preference, not a tiebreak - but a candidate that cannot do the
    /// job still loses.
    pub prefer_local: bool,
    /// Hard ceiling on the estimated cost of one call. A candidate over budget
    /// is excluded rather than scored down, so a price drop never silently
    /// violates a stated budget.
    pub max_cost_usd: Option<f64>,
    /// Context window the task needs. Zero means "no constraint".
    pub min_context_tokens: u32,
    /// Volumes used to price a candidate against `max_cost_usd`.
    pub est_input_tokens: u32,
    pub est_output_tokens: u32,
}

/// Reference volumes when a caller does not estimate. ~4k in / ~1k out is a
/// typical harness turn once context assembly is counted.
const DEFAULT_EST_INPUT_TOKENS: u32 = 4_000;
const DEFAULT_EST_OUTPUT_TOKENS: u32 = 1_000;

impl Default for RouteRequest {
    fn default() -> Self {
        RouteRequest {
            kind: TaskKind::Coding,
            candidates: Vec::new(),
            prefer_local: false,
            max_cost_usd: None,
            min_context_tokens: 0,
            est_input_tokens: DEFAULT_EST_INPUT_TOKENS,
            est_output_tokens: DEFAULT_EST_OUTPUT_TOKENS,
        }
    }
}

impl RouteRequest {
    pub fn for_kind(kind: TaskKind) -> Self {
        RouteRequest {
            kind,
            ..Default::default()
        }
    }

    pub fn with_candidates(mut self, candidates: &[&str]) -> Self {
        self.candidates = candidates.iter().map(|s| s.to_string()).collect();
        self
    }

    pub fn with_budget(mut self, max_cost_usd: f64) -> Self {
        self.max_cost_usd = Some(max_cost_usd);
        self
    }

    pub fn with_min_context(mut self, tokens: u32) -> Self {
        self.min_context_tokens = tokens;
        self
    }

    pub fn with_prefer_local(mut self, prefer_local: bool) -> Self {
        self.prefer_local = prefer_local;
        self
    }

    pub fn with_volumes(mut self, input: u32, output: u32) -> Self {
        self.est_input_tokens = input;
        self.est_output_tokens = output;
        self
    }

    /// True when no explicit candidate was supplied.
    pub fn uses_defaults(&self) -> bool {
        self.candidates.is_empty()
    }

    fn candidate_list(&self) -> Vec<String> {
        if self.candidates.is_empty() {
            candidates_for_kind(self.kind)
                .iter()
                .map(|s| s.to_string())
                .collect()
        } else {
            self.candidates.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RouteDecision {
    pub provider: String,
    pub model: String,
    /// Human-readable justification. Names the deciding factors and the
    /// runner-up so a surprising choice is visible in the log.
    pub reason: String,
}

/// Per-candidate scoring, exposed so a UI can explain a choice and tests can
/// assert on the factors rather than on a magic number.
#[derive(Debug, Clone, PartialEq)]
pub struct Scored {
    pub provider: &'static ProviderKind,
    pub model: &'static ModelInfo,
    pub candidate: String,
    pub score: f64,
    pub est_cost_usd: Option<f64>,
    pub eligible: bool,
    pub disqualifier: Option<&'static str>,
    pub factors: Vec<String>,
}

// Weights. Named so the trade-off is legible and tweakable in one place.
const W_TOOLS: f64 = 14.0;
const W_REASONING: f64 = 26.0;
const W_VISION: f64 = 30.0;
const W_CONTEXT: f64 = 12.0;
const W_CONTEXT_HEADROOM: f64 = 8.0;
/// prefer_local is a first-class preference, not a tiebreak: a local server
/// is free and private, so it has to outweigh even a frontier model's
/// reasoning bonus. It still loses to a hard capability requirement, because
/// that is checked before any score is added.
const W_LOCAL: f64 = 60.0;
const W_CURATED_ORDER: f64 = 4.0;
const W_CALLER_ORDER: f64 = 0.5;
/// Cheap models get a small bonus even with no budget, because the default
/// posture should be "do not pay frontier prices for a grep".
const W_CHEAP: f64 = 10.0;

/// Pick a model for `req`. Deterministic: ties break on (score, cost, id).
pub fn route(req: &RouteRequest) -> Option<RouteDecision> {
    let scored = score_all(req);
    let best = scored.iter().filter(|s| s.eligible).max_by(|a, b| {
        a.score
            .partial_cmp(&b.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                // Cheaper wins a tie.
                a.est_cost_usd
                    .partial_cmp(&b.est_cost_usd)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| b.model.id.cmp(a.model.id))
    })?;

    let runner_up = scored
        .iter()
        .filter(|s| {
            s.eligible && !(s.model.id == best.model.id && s.provider.id == best.provider.id)
        })
        .max_by(|a, b| {
            a.score
                .partial_cmp(&b.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

    let mut reason = String::new();
    let _ = write!(
        reason,
        "{} ({} task): score {:.1} from {}",
        best.model.id,
        best.provider.id,
        best.score,
        best.factors.join(", ")
    );
    match best.est_cost_usd {
        Some(c) if req.max_cost_usd.is_some() => {
            let _ = write!(
                reason,
                "; est ${c:.6}/call under ${:.6} budget",
                req.max_cost_usd.unwrap_or(0.0)
            );
        }
        Some(c) => {
            let _ = write!(reason, "; est ${c:.6}/call");
        }
        None => {
            reason.push_str("; no catalog price (treated as unpriced, not free)");
        }
    }
    if let Some(alt) = runner_up {
        let _ = write!(
            reason,
            "; runner-up {} @ {} scored {:.1}",
            alt.model.id, alt.provider.id, alt.score
        );
    }
    if let Some(rejected) = scored.iter().find(|s| !s.eligible) {
        if let Some(why) = rejected.disqualifier {
            let _ = write!(reason, "; excluded {} ({why})", rejected.candidate);
        }
    }

    Some(RouteDecision {
        provider: best.provider.id.to_string(),
        model: best.model.id.to_string(),
        reason,
    })
}

/// Score every candidate. Exposed (rather than private) so the settings UI can
/// show a table instead of a black box.
pub fn score_all(req: &RouteRequest) -> Vec<Scored> {
    let candidates = req.candidate_list();
    let curated = candidates_for_kind(req.kind);
    let out: Vec<Scored> = candidates
        .iter()
        .enumerate()
        .map(|(i, candidate)| score_one(req, candidate, i, curated))
        .collect();
    out
}

fn score_one(
    req: &RouteRequest,
    candidate: &str,
    index: usize,
    curated: &[&'static str],
) -> Scored {
    let (provider, model) = match resolve(candidate) {
        Some(v) => v,
        None => {
            let provider = &catalog::PROVIDERS[0];
            return Scored {
                provider,
                model: provider.models.first().unwrap_or(&UNKNOWN_MODEL),
                candidate: candidate.to_string(),
                score: 0.0,
                est_cost_usd: None,
                eligible: false,
                disqualifier: Some("not in the catalog"),
                factors: Vec::new(),
            };
        }
    };

    let pricing = model.pricing();
    let est_cost_usd = Some(pricing.cost_usd(
        req.est_input_tokens,
        req.est_output_tokens,
        req.est_input_tokens / 4,
    ));

    let mut factors: Vec<String> = Vec::new();
    let mut score = 0.0;
    let mut disqualifier: Option<&'static str> = None;

    // --- hard requirements: unmet means the model cannot do the job at all ---
    if req.kind.needs_vision() && !model.vision {
        disqualifier = Some("no vision");
    } else if req.kind.needs_tools() && !model.tools {
        disqualifier = Some("no tool calling");
    } else if req.min_context_tokens > 0 && model.context_window < req.min_context_tokens {
        disqualifier = Some("context window too small");
    } else if req
        .max_cost_usd
        .map(|budget| {
            pricing.cost_usd(
                req.est_input_tokens,
                req.est_output_tokens,
                req.est_input_tokens / 4,
            ) > budget
        })
        .unwrap_or(false)
    {
        disqualifier = Some("over budget");
    }

    if disqualifier.is_some() {
        return Scored {
            provider,
            model,
            candidate: candidate.to_string(),
            score: 0.0,
            est_cost_usd,
            eligible: false,
            disqualifier,
            factors: Vec::new(),
        };
    }

    // --- soft factors ---
    if req.kind.needs_tools() && model.tools {
        score += W_TOOLS;
        factors.push("native tools".to_string());
    }
    if req.kind.needs_reasoning() && model.reasoning {
        score += W_REASONING;
        factors.push("reasoning".to_string());
    }
    if req.kind.needs_vision() && model.vision {
        score += W_VISION;
        factors.push("vision".to_string());
    }
    if req.min_context_tokens > 0 {
        score += W_CONTEXT;
        let headroom = model.context_window as f64 / req.min_context_tokens as f64;
        let bonus = W_CONTEXT_HEADROOM * ((headroom.min(8.0) - 1.0) / 7.0).max(0.0);
        score += bonus;
        factors.push(format!(
            "ctx {}k/{:.0}k",
            model.context_window / 1000,
            req.min_context_tokens as f64 / 1000.0
        ));
    } else if req.kind.context_sensitive() {
        // Even unconstrained, a larger window reduces the chance of compaction.
        let ctx = model.context_window as f64;
        score += W_CONTEXT * ((ctx / 1_048_576.0).min(1.0));
        factors.push(format!("ctx {}k", model.context_window / 1000));
    }

    if req.prefer_local && provider.local {
        score += W_LOCAL;
        factors.push("local".to_string());
    }

    if let Some(est) = est_cost_usd {
        match req.max_cost_usd {
            Some(budget) if budget > 0.0 => {
                // Headroom under budget is worth something, but never more than
                // being the right model for the job.
                let headroom = (budget - est).max(0.0) / budget;
                score += 12.0 * headroom;
            }
            _ => {
                // No budget: prefer cheap, on a log scale so the difference
                // between $1 and $10 per Mtok matters more than $1 vs $2.
                let blended = pricing.blended_per_token(0.25);
                let cheapness = if blended <= 0.0 {
                    1.0
                } else {
                    1.0 / (1.0 + blended * 1_000_000.0 / 3.0)
                };
                score += W_CHEAP * cheapness;
            }
        }
        factors.push(format!("cost ${est:.6}/call"));
    } else {
        factors.push("price unknown".to_string());
    }

    // Latency-sensitive kinds prefer the smaller-output model.
    if req.kind.latency_sensitive() {
        let weight = if req.kind == TaskKind::FastSearch {
            6.0
        } else {
            2.0
        };
        let per_tok = pricing.output_per_mtok;
        score += weight * (1.0 / (1.0 + per_tok / 2.0));
    }

    let curated_id = format!("/{}", model.id);
    if let Some(pos) = curated
        .iter()
        .position(|c| c.eq_ignore_ascii_case(candidate) || c.ends_with(&curated_id))
    {
        let rank = curated.len().saturating_sub(pos) as f64;
        score += W_CURATED_ORDER * (rank / curated.len().max(1) as f64);
        factors.push(format!("catalog rank {pos} for {}", req.kind.as_str()));
    }
    // Respect caller ordering as a gentle tiebreak.
    let total = req.candidate_list().len().max(1) as f64;
    score += W_CALLER_ORDER * ((total - index as f64) / total);

    Scored {
        provider,
        model,
        candidate: candidate.to_string(),
        score,
        est_cost_usd,
        eligible: true,
        disqualifier: None,
        factors,
    }
}

const UNKNOWN_MODEL: ModelInfo = ModelInfo {
    id: "unknown",
    label: "unknown",
    context_window: 0,
    max_output: 0,
    input_cost_per_mtok: 0.0,
    output_cost_per_mtok: 0.0,
    cached_input_cost_per_mtok: 0.0,
    reasoning: false,
    tools: false,
    vision: false,
};

/// Resolve a candidate string. `"provider/model"` wins; otherwise the model id
/// is looked up across the catalog.
///
/// A slash is the separator rather than a colon because model ids themselves
/// contain colons (`qwen3-coder:480b`).
fn resolve(candidate: &str) -> Option<(&'static ProviderKind, &'static ModelInfo)> {
    let candidate = candidate.trim();
    if candidate.is_empty() {
        return None;
    }
    if let Some((prov, model)) = candidate.split_once('/') {
        let target = catalog::resolve_provider(prov.trim())?;
        let provider = catalog::PROVIDERS.iter().find(|p| p.id == target.id)?;
        let model = provider
            .models
            .iter()
            .find(|m| m.id.eq_ignore_ascii_case(model.trim()))?;
        return Some((provider, model));
    }
    catalog::find_model(candidate)
}

/// One-call cost estimate for a model, for a caller's budget check.
pub fn estimate_call_cost_usd(model: &str, input: u32, output: u32) -> Option<f64> {
    catalog::price_for(model).map(|p| p.cost_usd(input, output, input / 4))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coding_picks_a_reasoning_model() {
        let req = RouteRequest::for_kind(TaskKind::Coding).with_candidates(&[
            "deepseek/deepseek-chat",
            "anthropic/claude-sonnet-5",
            "openai/gpt-5.6-sol",
        ]);
        let d = route(&req).expect("a decision");
        assert!(
            catalog::find_model(&d.model)
                .map(|(_, m)| m.reasoning)
                .unwrap_or(false),
            "picked non-reasoning model {}: {}",
            d.model,
            d.reason
        );
    }

    #[test]
    fn reasoning_is_not_the_only_factor() {
        // A non-reasoning model that is far cheaper still wins FastSearch.
        let req = RouteRequest::for_kind(TaskKind::FastSearch)
            .with_candidates(&["anthropic/claude-opus-5", "glm/glm-4.7-flashx"]);
        let d = route(&req).expect("a decision");
        assert_eq!(d.model, "glm-4.7-flashx", "{}", d.reason);
    }

    #[test]
    fn budget_is_respected() {
        let expensive = RouteRequest::for_kind(TaskKind::Planning)
            .with_candidates(&["anthropic/claude-opus-5"])
            .with_budget(0.000001);
        assert!(route(&expensive).is_none(), "no model fits that budget");

        let req = RouteRequest::for_kind(TaskKind::Planning)
            .with_candidates(&[
                "anthropic/claude-opus-5",
                "glm/glm-4.7-flashx",
                "openai/gpt-5.6-sol",
            ])
            .with_budget(0.005);
        let d = route(&req).expect("a decision");
        let cost = estimate_call_cost_usd(&d.model, 4_000, 1_000).unwrap();
        assert!(cost <= 0.005, "picked {} at ${cost}", d.model);
    }

    #[test]
    fn prefers_local_when_asked() {
        let req = RouteRequest::for_kind(TaskKind::Coding)
            .with_candidates(&["anthropic/claude-sonnet-5", "ollama/qwen3-coder:30b"])
            .with_prefer_local(true);
        let d = route(&req).expect("a decision");
        assert_eq!(d.provider, "ollama", "{}", d.reason);
        assert!(d.reason.contains("local"), "{}", d.reason);
    }

    #[test]
    fn local_loses_when_the_job_needs_a_capability_it_lacks() {
        let req = RouteRequest::for_kind(TaskKind::Vision)
            .with_candidates(&["anthropic/claude-sonnet-5", "ollama/qwen3-coder:30b"])
            .with_prefer_local(true);
        let d = route(&req).expect("a decision");
        assert_eq!(d.provider, "anthropic", "{}", d.reason);
        assert!(
            d.reason
                .contains("excluded ollama/qwen3-coder:30b (no vision)"),
            "reason should name the exclusion: {}",
            d.reason
        );
    }

    #[test]
    fn context_constraint_is_enforced() {
        let req = RouteRequest::for_kind(TaskKind::Coding)
            .with_candidates(&[
                "lmstudio/qwen2.5-coder-32b-instruct",
                "anthropic/claude-sonnet-5",
            ])
            .with_min_context(500_000);
        let d = route(&req).expect("a decision");
        assert_eq!(d.model, "claude-sonnet-5", "{}", d.reason);
        assert!(
            d.reason.contains("context window too small"),
            "{}",
            d.reason
        );
    }

    #[test]
    fn reason_is_non_empty_and_names_the_factors() {
        let req = RouteRequest::for_kind(TaskKind::Coding);
        let d = route(&req).expect("a decision");
        assert!(d.reason.len() > 20, "reason too thin: {}", d.reason);
        assert!(d.reason.contains("score"), "{}", d.reason);
        assert!(d.reason.contains(&d.model), "{}", d.reason);
        assert!(d.reason.contains(&d.provider), "{}", d.reason);
    }

    #[test]
    fn routing_is_deterministic() {
        let req = RouteRequest::for_kind(TaskKind::Review)
            .with_candidates(&["anthropic/claude-opus-5", "openai/gpt-5.6-sol"]);
        let first = route(&req);
        for _ in 0..25 {
            assert_eq!(route(&req), first);
        }
    }

    #[test]
    fn unknown_candidate_is_reported_not_panicked() {
        let req = RouteRequest::for_kind(TaskKind::Coding)
            .with_candidates(&["nope/made-up", "glm/glm-5.2"]);
        let d = route(&req).expect("the good candidate still wins");
        assert_eq!(d.model, "glm-5.2");
        assert!(d.reason.contains("not in the catalog"), "{}", d.reason);
    }

    #[test]
    fn defaults_cover_every_kind() {
        for kind in [
            TaskKind::Planning,
            TaskKind::Coding,
            TaskKind::FastSearch,
            TaskKind::Summarization,
            TaskKind::Vision,
            TaskKind::Review,
            TaskKind::Classification,
        ] {
            let cands = candidates_for_kind(kind);
            assert!(!cands.is_empty(), "{kind:?} has no default candidates");
            let req = RouteRequest::for_kind(kind);
            let d = route(&req).unwrap_or_else(|| panic!("no route for {}", kind.as_str()));
            assert!(!d.reason.is_empty());
            assert!(!d.provider.is_empty() && !d.model.is_empty());
        }
    }

    #[test]
    fn default_candidates_all_resolve() {
        for kind in [
            TaskKind::Planning,
            TaskKind::Coding,
            TaskKind::FastSearch,
            TaskKind::Summarization,
            TaskKind::Vision,
            TaskKind::Review,
            TaskKind::Classification,
        ] {
            for c in candidates_for_kind(kind) {
                assert!(
                    resolve(c).is_some(),
                    "{kind:?} default {c} does not resolve"
                );
            }
        }
    }

    #[test]
    fn cost_estimate_matches_catalog() {
        let cost = estimate_call_cost_usd("gpt-5.6-sol", 4_000, 1_000).unwrap();
        // 3k fresh input @ 1.25 + 1k cached @ 0.125 + 1k output @ 10 / 1e6.
        let expected = (3_000.0 * 1.25 + 1_000.0 * 0.125 + 1_000.0 * 10.0) / 1_000_000.0;
        assert!((cost - expected).abs() < 1e-12, "{cost} vs {expected}");
        assert!(estimate_call_cost_usd("made-up", 10, 10).is_none());
    }
}
