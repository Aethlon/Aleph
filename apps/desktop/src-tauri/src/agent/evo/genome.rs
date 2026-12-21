//! Structured per-Crew Agent Genome.
//!
//! The genome is a bounded, serializable description of *how* a Crew member or
//! project executes tasks: planning, context, execution, recovery,
//! verification, skills, and model routing. It never carries permissions,
//! security policy, or runtime limits — those remain outside the genome in the
//! kernel and host boundary.

use serde::{Deserialize, Serialize};

/// Hard bounds applied when normalizing a genome before use/storage.
pub const MIN_CONTEXT_TOKENS: u32 = 2_000;
pub const MAX_CONTEXT_TOKENS: u32 = 128_000;
pub const MAX_RECOVERY_RETRIES: u32 = 8;
pub const MAX_GENOME_SKILLS: usize = 16;
pub const MAX_GENOME_FIELD_CHARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanningGenome {
    pub strategy: String,
}

impl Default for PlanningGenome {
    fn default() -> Self {
        Self {
            strategy: "inspect-then-edit".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextGenome {
    pub strategy: String,
    pub max_tokens: u32,
}

impl Default for ContextGenome {
    fn default() -> Self {
        Self {
            strategy: "focused-files".to_string(),
            max_tokens: 24_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExecutionGenome {
    pub parallel_tools: bool,
    pub code_mode: String,
}

impl Default for ExecutionGenome {
    fn default() -> Self {
        Self {
            parallel_tools: true,
            code_mode: "auto".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecoveryGenome {
    pub max_retries: u32,
    pub strategy: String,
}

impl Default for RecoveryGenome {
    fn default() -> Self {
        Self {
            max_retries: 1,
            strategy: "repair-in-place".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VerificationGenome {
    pub strategy: String,
    pub full_suite_fallback: bool,
}

impl Default for VerificationGenome {
    fn default() -> Self {
        Self {
            strategy: "focused".to_string(),
            full_suite_fallback: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelRoutingGenome {
    pub default_model: Option<String>,
    pub fast_model: Option<String>,
    pub deep_model: Option<String>,
}

/// Full structured Agent Genome. `EvoGenome::default()` matches the `standard`
/// built-in genome.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EvoGenome {
    pub planning: PlanningGenome,
    pub context: ContextGenome,
    pub execution: ExecutionGenome,
    pub recovery: RecoveryGenome,
    pub verification: VerificationGenome,
    pub skills: Vec<String>,
    pub model_routing: ModelRoutingGenome,
}

fn bounded_field(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    let value = if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    };
    if value.chars().count() <= MAX_GENOME_FIELD_CHARS {
        value.to_string()
    } else {
        value.chars().take(MAX_GENOME_FIELD_CHARS).collect()
    }
}

fn bounded_model(raw: &Option<String>) -> Option<String> {
    raw.as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            if value.chars().count() <= MAX_GENOME_FIELD_CHARS {
                value.to_string()
            } else {
                value.chars().take(MAX_GENOME_FIELD_CHARS).collect()
            }
        })
}

impl EvoGenome {
    /// Clamp numeric fields and bound strings/skills so a mutated or persisted
    /// genome can never grow unbounded.
    pub fn normalized(&self) -> EvoGenome {
        let defaults = EvoGenome::default();
        let mut skills: Vec<String> = Vec::new();
        for skill in &self.skills {
            let trimmed = skill.trim();
            if trimmed.is_empty() {
                continue;
            }
            let bounded = if trimmed.chars().count() <= MAX_GENOME_FIELD_CHARS {
                trimmed.to_string()
            } else {
                trimmed.chars().take(MAX_GENOME_FIELD_CHARS).collect()
            };
            if !skills
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&bounded))
            {
                skills.push(bounded);
            }
            if skills.len() >= MAX_GENOME_SKILLS {
                break;
            }
        }
        EvoGenome {
            planning: PlanningGenome {
                strategy: bounded_field(&self.planning.strategy, &defaults.planning.strategy),
            },
            context: ContextGenome {
                strategy: bounded_field(&self.context.strategy, &defaults.context.strategy),
                max_tokens: self
                    .context
                    .max_tokens
                    .clamp(MIN_CONTEXT_TOKENS, MAX_CONTEXT_TOKENS),
            },
            execution: ExecutionGenome {
                parallel_tools: self.execution.parallel_tools,
                code_mode: bounded_field(&self.execution.code_mode, &defaults.execution.code_mode),
            },
            recovery: RecoveryGenome {
                max_retries: self.recovery.max_retries.min(MAX_RECOVERY_RETRIES),
                strategy: bounded_field(&self.recovery.strategy, &defaults.recovery.strategy),
            },
            verification: VerificationGenome {
                strategy: bounded_field(
                    &self.verification.strategy,
                    &defaults.verification.strategy,
                ),
                full_suite_fallback: self.verification.full_suite_fallback,
            },
            skills,
            model_routing: ModelRoutingGenome {
                default_model: bounded_model(&self.model_routing.default_model),
                fast_model: bounded_model(&self.model_routing.fast_model),
                deep_model: bounded_model(&self.model_routing.deep_model),
            },
        }
    }
}

/// Parse persisted `genome_json` defensively: old rows (`{}`, empty, invalid)
/// resolve to the default genome instead of failing the whole strategy read.
pub fn parse_genome_json(raw: &str) -> EvoGenome {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return EvoGenome::default();
    }
    serde_json::from_str::<EvoGenome>(trimmed)
        .map(|genome| genome.normalized())
        .unwrap_or_default()
}

/// Parse a candidate genome for evaluation; empty or invalid JSON is an error.
pub fn parse_genome_json_strict(raw: &str) -> Result<EvoGenome, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("EVO genome JSON must not be empty".to_string());
    }
    serde_json::from_str::<EvoGenome>(trimmed)
        .map(|genome| genome.normalized())
        .map_err(|error| format!("invalid EVO genome JSON: {error}"))
}

pub fn genome_to_json(genome: &EvoGenome) -> String {
    serde_json::to_string(&genome.normalized()).unwrap_or_else(|_| "{}".to_string())
}

/// Structured summary embedded in events, reports, and registry diffs.
pub fn genome_summary_json(genome: &EvoGenome) -> serde_json::Value {
    let genome = genome.normalized();
    serde_json::json!({
        "planning": { "strategy": genome.planning.strategy },
        "context": {
            "strategy": genome.context.strategy,
            "max_tokens": genome.context.max_tokens,
        },
        "execution": {
            "parallel_tools": genome.execution.parallel_tools,
            "code_mode": genome.execution.code_mode,
        },
        "recovery": {
            "max_retries": genome.recovery.max_retries,
            "strategy": genome.recovery.strategy,
        },
        "verification": {
            "strategy": genome.verification.strategy,
            "full_suite_fallback": genome.verification.full_suite_fallback,
        },
        "skills": genome.skills,
        "model_routing": {
            "default_model": genome.model_routing.default_model,
            "fast_model": genome.model_routing.fast_model,
            "deep_model": genome.model_routing.deep_model,
        },
    })
}

/// Verification guidance derived from the genome. This only adjusts guidance;
/// it never skips or weakens the runtime's existing verification gates.
pub fn verification_hint(genome: &EvoGenome) -> &'static str {
    match genome
        .verification
        .strategy
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "focused" => "Verify scope: focused — run checks covering the change; widen if they fail.",
        "affected_tests" | "affected-tests" => {
            "Verify scope: affected tests — run tests for touched modules and dependents."
        }
        "full" => "Verify scope: full — run the full relevant test/build suite before finishing.",
        _ => "Verify scope: run verification appropriate to the change.",
    }
}

/// Compact structured hints appended to the strategy guidance. Security,
/// permissions, and runtime limits are explicitly documented as outside the
/// genome.
pub fn genome_guidance_hints(genome: &EvoGenome) -> String {
    let genome = genome.normalized();
    let skills = if genome.skills.is_empty() {
        "none".to_string()
    } else {
        genome.skills.join(", ")
    };
    let routing = format!(
        "{}/{}/{}",
        genome
            .model_routing
            .default_model
            .as_deref()
            .unwrap_or("unset"),
        genome
            .model_routing
            .fast_model
            .as_deref()
            .unwrap_or("unset"),
        genome
            .model_routing
            .deep_model
            .as_deref()
            .unwrap_or("unset"),
    );
    let verification = verification_hint(&genome);
    format!(
        "Genome: plan={}; ctx={}/{}; exec=parallel:{},code_mode:{}; rec=retries:{},{}; ver={},fallback:{}; skills={}; route={}.\n{verification}",
        genome.planning.strategy,
        genome.context.strategy,
        genome.context.max_tokens,
        genome.execution.parallel_tools,
        genome.execution.code_mode,
        genome.recovery.max_retries,
        genome.recovery.strategy,
        genome.verification.strategy,
        genome.verification.full_suite_fallback,
        skills,
        routing,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_genome_has_sensible_structured_fields() {
        let genome = EvoGenome::default();
        assert_eq!(genome.planning.strategy, "inspect-then-edit");
        assert_eq!(genome.context.strategy, "focused-files");
        assert_eq!(genome.context.max_tokens, 24_000);
        assert!(genome.execution.parallel_tools);
        assert_eq!(genome.execution.code_mode, "auto");
        assert_eq!(genome.recovery.max_retries, 1);
        assert_eq!(genome.recovery.strategy, "repair-in-place");
        assert_eq!(genome.verification.strategy, "focused");
        assert!(genome.verification.full_suite_fallback);
        assert!(genome.skills.is_empty());
        assert!(genome.model_routing.default_model.is_none());
        assert!(genome.model_routing.fast_model.is_none());
        assert!(genome.model_routing.deep_model.is_none());
        assert_eq!(genome.normalized(), genome);
    }

    #[test]
    fn serde_defaults_fill_missing_fields_and_roundtrip() {
        let from_empty: EvoGenome = serde_json::from_str("{}").expect("empty object parses");
        assert_eq!(from_empty, EvoGenome::default());
        assert_eq!(parse_genome_json(""), EvoGenome::default());
        assert_eq!(parse_genome_json("not json"), EvoGenome::default());

        let partial: EvoGenome = serde_json::from_str(
            r#"{"planning":{"strategy":"plan-first"},"context":{"max_tokens":30000},"skills":["verify-before-finish"]}"#,
        )
        .expect("partial genome parses");
        assert_eq!(partial.planning.strategy, "plan-first");
        assert_eq!(partial.context.strategy, "focused-files");
        assert_eq!(partial.context.max_tokens, 30_000);
        assert_eq!(partial.skills, vec!["verify-before-finish".to_string()]);

        let json = genome_to_json(&partial);
        let roundtrip: EvoGenome = serde_json::from_str(&json).expect("roundtrip");
        assert_eq!(roundtrip, partial.normalized());
        assert!(parse_genome_json_strict("not json").is_err());
        assert!(parse_genome_json_strict("   ").is_err());
        assert_eq_strict_default("{}");
    }

    fn assert_eq_strict_default(raw: &str) {
        assert_eq!(
            parse_genome_json_strict(raw).expect("strict default"),
            EvoGenome::default()
        );
    }

    #[test]
    fn normalization_clamps_and_deduplicates_fields() {
        let genome = EvoGenome {
            planning: PlanningGenome {
                strategy: "x".repeat(500),
            },
            context: ContextGenome {
                strategy: "  ".to_string(),
                max_tokens: 999_999,
            },
            execution: ExecutionGenome {
                parallel_tools: false,
                code_mode: "".to_string(),
            },
            recovery: RecoveryGenome {
                max_retries: 999,
                strategy: "".to_string(),
            },
            verification: VerificationGenome {
                strategy: "".to_string(),
                full_suite_fallback: false,
            },
            skills: vec![
                "verify-before-finish".to_string(),
                "Verify-Before-Finish".to_string(),
                "".to_string(),
            ],
            model_routing: ModelRoutingGenome {
                default_model: Some("   ".to_string()),
                fast_model: Some("fast".to_string()),
                deep_model: None,
            },
        };
        let normalized = genome.normalized();
        assert_eq!(
            normalized.planning.strategy.chars().count(),
            MAX_GENOME_FIELD_CHARS
        );
        assert_eq!(normalized.context.strategy, "focused-files");
        assert_eq!(normalized.context.max_tokens, MAX_CONTEXT_TOKENS);
        assert_eq!(normalized.execution.code_mode, "auto");
        assert_eq!(normalized.recovery.max_retries, MAX_RECOVERY_RETRIES);
        assert_eq!(normalized.recovery.strategy, "repair-in-place");
        assert_eq!(normalized.verification.strategy, "focused");
        assert_eq!(normalized.skills, vec!["verify-before-finish".to_string()]);
        assert!(normalized.model_routing.default_model.is_none());
        assert_eq!(normalized.model_routing.fast_model.as_deref(), Some("fast"));
    }

    #[test]
    fn guidance_hints_include_verification_and_out_of_genome_boundary() {
        let genome = EvoGenome {
            verification: VerificationGenome {
                strategy: "affected_tests".to_string(),
                full_suite_fallback: true,
            },
            skills: vec!["verify-before-finish".to_string()],
            ..Default::default()
        };
        let hints = genome_guidance_hints(&genome);
        assert!(hints.contains("plan=inspect-then-edit"));
        assert!(hints.contains("ver=affected_tests"));
        assert!(hints.contains("Verify scope: affected tests"));
        assert!(hints.contains("skills=verify-before-finish"));
        assert!(verification_hint(&genome).contains("affected tests"));
        let summary = genome_summary_json(&genome);
        assert_eq!(summary["planning"]["strategy"], "inspect-then-edit");
        assert_eq!(summary["verification"]["strategy"], "affected_tests");
        assert_eq!(summary["skills"][0], "verify-before-finish");
    }
}
