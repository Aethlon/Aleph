//! Phase 15: the strategy population as it actually performed.
//!
//! Members are computed from ground-truth episodes, not from stored win
//! counters, so a stale counter cannot make an arm look better. The frontier
//! is multi-objective: success against cost (duration and tool calls).

use serde::{Deserialize, Serialize};

use super::engine;
use super::pareto::{self, Objective, Scored};
use super::{EvoEpisode, EvoStrategy};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PopulationMember {
    pub id: String,
    pub name: String,
    pub generation: i64,
    pub trials: u32,
    pub wins: u32,
    pub success_rate: f64,
    pub mean_duration_ms: f64,
    pub tool_calls_per_solve: f64,
    /// Mean final token total per session, when traces measured it. `None`
    /// means no evidence, which never earns a frontier slot over measured cost.
    #[serde(default)]
    pub mean_tokens: Option<f64>,
}

/// One member per strategy, including arms with no decisive history yet.
pub fn members(episodes: &[EvoEpisode], strategies: &[EvoStrategy]) -> Vec<PopulationMember> {
    let mut out = Vec::with_capacity(strategies.len());
    for strategy in strategies {
        let own: Vec<&EvoEpisode> = episodes
            .iter()
            .filter(|episode| {
                episode.strategy_id == strategy.id && engine::counts_for_fitness(episode)
            })
            .collect();
        let trials = own.len() as u32;
        let wins = own
            .iter()
            .filter(|episode| engine::is_validated_episode(episode))
            .count() as u32;
        let total_ms: u64 = own.iter().map(|episode| episode.duration_ms).sum();
        let total_tools: u64 = own.iter().map(|episode| episode.tool_calls as u64).sum();
        out.push(PopulationMember {
            id: strategy.id.clone(),
            name: strategy.name.clone(),
            generation: strategy.generation,
            trials,
            wins,
            success_rate: if trials == 0 {
                0.0
            } else {
                wins as f64 / trials as f64
            },
            mean_duration_ms: if trials == 0 {
                0.0
            } else {
                total_ms as f64 / trials as f64
            },
            tool_calls_per_solve: if wins == 0 {
                total_tools as f64
            } else {
                total_tools as f64 / wins as f64
            },
            mean_tokens: None,
        });
    }
    out
}

/// Attach measured token cost (per session id) to each arm. Arms with no
/// measured session keep `None`; one high-cost session is averaged honestly
/// rather than hidden by a minimum.
pub fn members_with_token_costs(
    episodes: &[EvoEpisode],
    strategies: &[EvoStrategy],
    costs: &std::collections::HashMap<String, f64>,
) -> Vec<PopulationMember> {
    let mut out = members(episodes, strategies);
    for member in &mut out {
        let values: Vec<f64> = episodes
            .iter()
            .filter(|episode| episode.strategy_id == member.id)
            .filter_map(|episode| costs.get(&episode.session_id).copied())
            .filter(|value| value.is_finite() && *value > 0.0)
            .collect();
        if !values.is_empty() {
            member.mean_tokens = Some(values.iter().sum::<f64>() / values.len() as f64);
        }
    }
    out
}

pub fn scored(members: &[PopulationMember]) -> Vec<Scored> {
    members
        .iter()
        .filter(|member| member.trials > 0)
        .map(|member| Scored {
            id: member.id.clone(),
            objectives: vec![
                Objective::maximize("success_rate", member.success_rate),
                Objective::minimize("mean_duration_ms", member.mean_duration_ms),
                Objective::minimize("tool_calls_per_solve", member.tool_calls_per_solve),
                // Unmeasured cost is never better than a measured one; when no
                // arm has a measurement every value is equal and the frontier
                // is exactly what it was before.
                Objective::minimize("mean_tokens", member.mean_tokens.unwrap_or(f64::INFINITY)),
            ],
        })
        .collect()
}

pub fn frontier(members: &[PopulationMember]) -> Vec<String> {
    pareto::front(&scored(members))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PopulationSummary {
    pub generation: i64,
    pub size: usize,
    pub frontier: Vec<String>,
    pub best_success: Option<String>,
    pub success_spread: f64,
}

/// Deterministic summary: ties on success rate break by id.
pub fn summarize(members: &[PopulationMember]) -> PopulationSummary {
    let generation = members
        .iter()
        .map(|member| member.generation)
        .max()
        .unwrap_or(0);
    let best_success = members
        .iter()
        .filter(|member| member.trials > 0)
        .max_by(|a, b| {
            a.success_rate
                .partial_cmp(&b.success_rate)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.id.cmp(&a.id))
        })
        .filter(|member| member.trials > 0)
        .map(|member| member.id.clone());
    let rated: Vec<f64> = members
        .iter()
        .filter(|member| member.trials > 0)
        .map(|member| member.success_rate)
        .collect();
    let mean = if rated.is_empty() {
        0.0
    } else {
        rated.iter().sum::<f64>() / rated.len() as f64
    };
    let variance = if rated.is_empty() {
        0.0
    } else {
        rated
            .iter()
            .map(|rate| (rate - mean) * (rate - mean))
            .sum::<f64>()
            / rated.len() as f64
    };
    PopulationSummary {
        generation,
        size: members.len(),
        frontier: frontier(members),
        best_success,
        success_spread: variance.sqrt(),
    }
}

/// How many candidates one generation should create.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationConfig {
    pub elites: usize,
    pub mutations: usize,
    pub crossovers: usize,
    pub explorations: usize,
}

impl Default for GenerationConfig {
    fn default() -> Self {
        Self {
            elites: 3,
            mutations: 4,
            crossovers: 3,
            explorations: 2,
        }
    }
}

/// A deterministic plan for the next generation. It does not create
/// candidates itself: the caller feeds these slots to the existing mutation
/// and crossover entry points, each of which still has to earn its evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationPlan {
    pub generation: i64,
    pub elites: Vec<String>,
    pub mutation_slots: usize,
    pub crossover_slots: usize,
    pub exploration_slots: usize,
    pub frontier: Vec<String>,
}

pub fn plan_generation(members: &[PopulationMember], config: &GenerationConfig) -> GenerationPlan {
    let frontier = frontier(members);
    let mut ranked: Vec<&PopulationMember> = members.iter().collect();
    ranked.sort_by(|a, b| {
        b.success_rate
            .partial_cmp(&a.success_rate)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.mean_duration_ms
                    .partial_cmp(&b.mean_duration_ms)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut elites: Vec<String> = Vec::new();
    // The Pareto frontier is protected first, best success rate first.
    for member in &ranked {
        if elites.len() >= config.elites {
            break;
        }
        if member.trials > 0 && frontier.contains(&member.id) {
            elites.push(member.id.clone());
        }
    }
    // Then fill from the ranked list so a small frontier still yields elites.
    for member in &ranked {
        if elites.len() >= config.elites {
            break;
        }
        if member.trials > 0 && !elites.contains(&member.id) {
            elites.push(member.id.clone());
        }
    }
    GenerationPlan {
        generation: members
            .iter()
            .map(|member| member.generation)
            .max()
            .unwrap_or(0)
            + 1,
        elites,
        mutation_slots: config.mutations,
        crossover_slots: config.crossovers,
        exploration_slots: config.explorations,
        frontier,
    }
}

#[cfg(test)]
mod tests {
    use super::super::outcome::EpisodeOutcome;
    use super::super::test_support::episode;
    use super::super::EvoStrategy;
    use super::*;

    fn strategy(id: &str, name: &str) -> EvoStrategy {
        let mut strategy = super::super::fallback_standard("scope");
        strategy.id = id.to_string();
        strategy.name = name.to_string();
        strategy
    }

    #[test]
    fn measured_token_cost_enters_the_frontier_and_absence_does_not() {
        let strategies = vec![strategy("a", "standard"), strategy("b", "careful")];
        // Identical evidence for both arms: only token cost can separate them.
        let mut first = episode("a", EpisodeOutcome::VerifiedSuccess);
        first.session_id = "s-a".to_string();
        let mut second = episode("b", EpisodeOutcome::VerifiedSuccess);
        second.session_id = "s-b".to_string();
        let episodes = vec![first, second];
        let plain = members(&episodes, &strategies);
        assert_eq!(frontier(&plain).len(), 2);
        let mut costs = std::collections::HashMap::new();
        costs.insert("s-a".to_string(), 1_000.0);
        costs.insert("s-b".to_string(), 4_000.0);
        let measured = members_with_token_costs(&episodes, &strategies, &costs);
        let a = measured.iter().find(|m| m.id == "a").unwrap();
        let b = measured.iter().find(|m| m.id == "b").unwrap();
        assert_eq!(a.mean_tokens, Some(1_000.0));
        assert_eq!(b.mean_tokens, Some(4_000.0));
        let front = frontier(&measured);
        assert_eq!(front, vec!["a".to_string()]);
        // A cost map that misses every session leaves the frontier unchanged.
        let empty = members_with_token_costs(&episodes, &strategies, &Default::default());
        assert_eq!(frontier(&empty), frontier(&plain));
    }

    #[test]
    fn members_aggregate_ground_truth_per_strategy() {
        let strategies = vec![strategy("a", "standard"), strategy("b", "careful")];
        let episodes = vec![
            episode("a", EpisodeOutcome::VerifiedSuccess),
            episode("a", EpisodeOutcome::VerifiedSuccess),
            episode("a", EpisodeOutcome::FalseCompletion),
            episode("b", EpisodeOutcome::Timeout),
        ];
        let members = members(&episodes, &strategies);
        let a = members.iter().find(|member| member.id == "a").unwrap();
        assert_eq!(a.trials, 3);
        assert_eq!(a.wins, 2);
        assert!((a.success_rate - 2.0 / 3.0).abs() < 1e-9);
        let b = members.iter().find(|member| member.id == "b").unwrap();
        assert_eq!(b.trials, 1);
        assert_eq!(b.wins, 0);
    }

    #[test]
    fn unverified_episodes_do_not_count() {
        let strategies = vec![strategy("a", "standard")];
        let episodes = vec![episode("a", EpisodeOutcome::Unverified)];
        let members = members(&episodes, &strategies);
        assert_eq!(members[0].trials, 0);
        assert_eq!(members[0].success_rate, 0.0);
    }

    #[test]
    fn frontier_excludes_a_strictly_worse_arm() {
        let strategies = vec![
            strategy("a", "standard"),
            strategy("b", "careful"),
            strategy("c", "slow"),
        ];
        let mut good = episode("b", EpisodeOutcome::VerifiedSuccess);
        good.duration_ms = 100;
        good.tool_calls = 2;
        let mut bad = episode("c", EpisodeOutcome::FalseCompletion);
        bad.duration_ms = 5000;
        bad.tool_calls = 90;
        let episodes = vec![episode("a", EpisodeOutcome::FalseCompletion), good, bad];
        let members = members(&episodes, &strategies);
        let frontier = frontier(&members);
        assert!(frontier.contains(&"b".to_string()));
        assert!(!frontier.contains(&"c".to_string()));
    }

    #[test]
    fn summary_is_deterministic_and_reports_spread() {
        let strategies = vec![strategy("a", "standard"), strategy("b", "careful")];
        let episodes = vec![
            episode("a", EpisodeOutcome::VerifiedSuccess),
            episode("b", EpisodeOutcome::FalseCompletion),
        ];
        let members = members(&episodes, &strategies);
        let first = summarize(&members);
        let second = summarize(&members);
        assert_eq!(first, second);
        assert_eq!(first.best_success.as_deref(), Some("a"));
        assert!(first.success_spread > 0.0);
    }

    #[test]
    fn a_generation_plan_protects_the_frontier_and_is_bounded() {
        let strategies = vec![
            strategy("a", "standard"),
            strategy("b", "careful"),
            strategy("c", "slow"),
        ];
        let mut good = episode("b", EpisodeOutcome::VerifiedSuccess);
        good.duration_ms = 100;
        good.tool_calls = 2;
        let mut bad = episode("c", EpisodeOutcome::FalseCompletion);
        bad.duration_ms = 5000;
        bad.tool_calls = 90;
        let episodes = vec![episode("a", EpisodeOutcome::FalseCompletion), good, bad];
        let members = members(&episodes, &strategies);
        let config = GenerationConfig {
            elites: 2,
            mutations: 4,
            crossovers: 3,
            explorations: 2,
        };
        let plan = plan_generation(&members, &config);
        assert_eq!(plan.elites.len(), 2);
        assert!(plan.elites.contains(&"b".to_string()));
        assert!(plan
            .elites
            .iter()
            .all(|id| members.iter().any(|m| &m.id == id && m.trials > 0)));
        assert_eq!(plan.mutation_slots, 4);
        assert_eq!(plan.generation, 2);
        assert_eq!(plan, plan_generation(&members, &config));
    }
}
