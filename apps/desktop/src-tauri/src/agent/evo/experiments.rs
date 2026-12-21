//! Phase 18: matched experiments with an acceptance gate.
//!
//! An experiment compares two or more arms on the same task set. The first
//! arm is the baseline. Acceptance needs enough decisive runs per arm, a
//! posterior probability of superiority at the configured confidence, no arm
//! beating the baseline on success while regressing tokens beyond the cap,
//! and a strict improvement over the baseline.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{selection, store};

pub const DEFAULT_MIN_TRIALS: u32 = 4;
pub const DEFAULT_CONFIDENCE: f64 = super::selection::PROMOTION_CONFIDENCE;
pub const DEFAULT_TOKEN_REGRESSION_CAP: f64 = 0.10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmResult {
    pub strategy_id: String,
    pub trials: u32,
    pub successes: u32,
    pub tokens: u64,
}

impl ArmResult {
    pub fn win_rate(&self) -> f64 {
        if self.trials == 0 {
            0.0
        } else {
            self.successes.min(self.trials) as f64 / self.trials as f64
        }
    }

    pub fn tokens_per_trial(&self) -> f64 {
        if self.trials == 0 {
            0.0
        } else {
            self.tokens as f64 / self.trials as f64
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Experiment {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub status: String,
    pub arms: Vec<ArmResult>,
    pub min_trials: u32,
    pub confidence: f64,
    pub token_regression_cap: f64,
}

impl Experiment {
    pub fn new(id: &str, name: &str, kind: &str, arms: Vec<ArmResult>) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            kind: kind.to_string(),
            status: "running".to_string(),
            arms,
            min_trials: DEFAULT_MIN_TRIALS,
            confidence: DEFAULT_CONFIDENCE,
            token_regression_cap: DEFAULT_TOKEN_REGRESSION_CAP,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub winner: Option<String>,
    pub probability: f64,
    pub accepted: bool,
    pub reasons: Vec<String>,
}

/// Evaluate one experiment. The first arm is the baseline.
pub fn evaluate(experiment: &Experiment) -> Verdict {
    if experiment.arms.len() < 2 {
        return Verdict {
            winner: None,
            probability: 0.0,
            accepted: false,
            reasons: vec!["an experiment needs at least two arms".to_string()],
        };
    }
    let baseline = &experiment.arms[0];
    let mut reasons: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if !(DEFAULT_CONFIDENCE..=1.0).contains(&experiment.confidence)
        || experiment.min_trials < DEFAULT_MIN_TRIALS
        || !(0.0..=DEFAULT_TOKEN_REGRESSION_CAP).contains(&experiment.token_regression_cap)
    {
        reasons.push("invalid or weakened experiment policy".into());
    }
    for arm in &experiment.arms {
        if arm.strategy_id.trim().is_empty()
            || !seen.insert(&arm.strategy_id)
            || arm.successes > arm.trials
            || arm.trials == 0
        {
            return Verdict {
                winner: None,
                probability: 0.0,
                accepted: false,
                reasons: vec!["invalid or duplicate experiment arm".into()],
            };
        }
        if arm.trials < experiment.min_trials {
            reasons.push(format!(
                "arm '{}' has {} decisive runs; {} required",
                arm.strategy_id, arm.trials, experiment.min_trials
            ));
        }
    }

    let mut best: Option<&ArmResult> = None;
    for arm in &experiment.arms[1..] {
        let better = match best {
            None => true,
            Some(current) => {
                arm.win_rate() > current.win_rate() + 1e-9
                    || ((arm.win_rate() - current.win_rate()).abs() <= 1e-9
                        && arm.strategy_id < current.strategy_id)
            }
        };
        if better {
            best = Some(arm);
        }
    }
    let Some(best) = best else {
        return Verdict {
            winner: None,
            probability: 0.0,
            accepted: false,
            reasons,
        };
    };

    let probability = selection::probability_better(
        best.successes.min(best.trials),
        best.trials,
        baseline.successes.min(baseline.trials),
        baseline.trials,
    );
    let token_ok = baseline.tokens_per_trial() <= 0.0
        || best.tokens_per_trial()
            <= baseline.tokens_per_trial() * (1.0 + experiment.token_regression_cap);
    if !token_ok {
        reasons.push(format!(
            "arm '{}' spends {:.0} tokens per run vs {:.0} on the baseline (cap +{:.0}%)",
            best.strategy_id,
            best.tokens_per_trial(),
            baseline.tokens_per_trial(),
            experiment.token_regression_cap * 100.0
        ));
    }
    if probability < experiment.confidence {
        reasons.push(format!(
            "P('{}' better than '{}') = {:.3} < {:.2}",
            best.strategy_id, baseline.strategy_id, probability, experiment.confidence
        ));
    }
    let winner = (best.win_rate() > baseline.win_rate() + 1e-9).then(|| best.strategy_id.clone());
    if winner.is_none() {
        reasons.push(format!(
            "no arm beats the baseline '{}'",
            baseline.strategy_id
        ));
    }
    let accepted = winner.is_some() && reasons.is_empty() && probability >= experiment.confidence;
    Verdict {
        winner,
        probability,
        accepted,
        reasons,
    }
}

pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS haru_evo_experiments (
            id TEXT PRIMARY KEY,
            scope TEXT NOT NULL,
            name TEXT NOT NULL,
            kind TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'running',
            spec_json TEXT NOT NULL,
            verdict_json TEXT,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_haru_evo_experiments_scope
            ON haru_evo_experiments(scope, updated_at_ms DESC);",
    )
    .map_err(|e| format!("evo experiments schema: {e}"))
}

pub fn save(conn: &Connection, scope: &str, experiment: &Experiment) -> Result<(), String> {
    let now = store::now_ms();
    let spec = serde_json::to_string(experiment).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO haru_evo_experiments (id, scope, name, kind, status, spec_json, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
         ON CONFLICT(id) DO UPDATE SET
            status = excluded.status, spec_json = excluded.spec_json,
            updated_at_ms = excluded.updated_at_ms",
        params![experiment.id, scope, experiment.name, experiment.kind, experiment.status, spec, now],
    )
    .map_err(|e| format!("evo experiment save: {e}"))?;
    Ok(())
}

pub fn list(conn: &Connection, scope: &str, limit: usize) -> Result<Vec<Experiment>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT spec_json FROM haru_evo_experiments WHERE scope = ?1
             ORDER BY updated_at_ms DESC LIMIT ?2",
        )
        .map_err(|e| format!("evo experiment list: {e}"))?;
    let rows = stmt
        .query_map(params![scope, limit as i64], |row| row.get::<_, String>(0))
        .map_err(|e| format!("evo experiment list: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let raw = row.map_err(|e| format!("evo experiment row: {e}"))?;
        if let Ok(experiment) = serde_json::from_str::<Experiment>(&raw) {
            out.push(experiment);
        }
    }
    Ok(out)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<Experiment>, String> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT spec_json FROM haru_evo_experiments WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("evo experiment get: {e}"))?;
    Ok(raw.and_then(|raw| serde_json::from_str(&raw).ok()))
}

pub fn set_status(
    conn: &Connection,
    scope: &str,
    id: &str,
    status: &str,
    verdict: Option<&Verdict>,
) -> Result<(), String> {
    let Some(mut experiment) = get(conn, id)? else {
        return Err("unknown EVO experiment".to_string());
    };
    experiment.status = status.to_string();
    save(conn, scope, &experiment)?;
    if let Some(verdict) = verdict {
        let raw = serde_json::to_string(verdict).map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE haru_evo_experiments SET verdict_json = ?2 WHERE id = ?1",
            params![id, raw],
        )
        .map_err(|e| format!("evo experiment verdict: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arm(id: &str, trials: u32, successes: u32, tokens: u64) -> ArmResult {
        ArmResult {
            strategy_id: id.to_string(),
            trials,
            successes,
            tokens,
        }
    }

    fn experiment(arms: Vec<ArmResult>) -> Experiment {
        let mut experiment = Experiment::new("exp-1", "paired", "incidents", arms);
        experiment.min_trials = 4;
        experiment
    }

    #[test]
    fn a_clear_winner_is_accepted() {
        let experiment = experiment(vec![
            arm("standard", 8, 3, 8000),
            arm("careful", 8, 7, 8200),
        ]);
        let verdict = evaluate(&experiment);
        assert_eq!(verdict.winner.as_deref(), Some("careful"));
        assert!(verdict.probability > 0.9);
        assert!(verdict.accepted, "reasons: {:?}", verdict.reasons);
    }

    #[test]
    fn thin_evidence_is_not_accepted() {
        let experiment = experiment(vec![
            arm("standard", 2, 1, 2000),
            arm("careful", 2, 2, 2000),
        ]);
        let verdict = evaluate(&experiment);
        assert!(!verdict.accepted);
        assert!(verdict.reasons.iter().any(|r| r.contains("required")));
    }

    #[test]
    fn a_token_regression_vetoes_a_winner() {
        let mut experiment = experiment(vec![
            arm("standard", 8, 3, 8000),
            arm("careful", 8, 8, 16000),
        ]);
        experiment.token_regression_cap = 0.10;
        let verdict = evaluate(&experiment);
        assert_eq!(verdict.winner.as_deref(), Some("careful"));
        assert!(!verdict.accepted);
        assert!(verdict.reasons.iter().any(|r| r.contains("tokens per run")));
    }

    #[test]
    fn the_baseline_winning_is_not_a_promotion() {
        let experiment = experiment(vec![
            arm("standard", 8, 7, 8000),
            arm("careful", 8, 3, 8000),
        ]);
        let verdict = evaluate(&experiment);
        assert_eq!(verdict.winner, None);
        assert!(!verdict.accepted);
    }

    #[test]
    fn ambiguity_is_rejected_by_confidence() {
        let experiment = experiment(vec![
            arm("standard", 8, 4, 8000),
            arm("careful", 8, 5, 8000),
        ]);
        let verdict = evaluate(&experiment);
        assert!(!verdict.accepted);
        assert!(verdict.probability < DEFAULT_CONFIDENCE);
    }

    #[test]
    fn experiments_round_trip_through_sqlite() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        let experiment = experiment(vec![
            arm("standard", 4, 2, 4000),
            arm("careful", 4, 3, 4000),
        ]);
        save(&conn, "scope", &experiment).unwrap();
        let loaded = list(&conn, "scope", 10).unwrap();
        assert_eq!(loaded, vec![experiment.clone()]);
        let verdict = evaluate(&experiment);
        set_status(&conn, "scope", &experiment.id, "rejected", Some(&verdict)).unwrap();
        let reloaded = get(&conn, &experiment.id).unwrap().unwrap();
        assert_eq!(reloaded.status, "rejected");
        assert!(list(&conn, "scope", 10).unwrap()[0].status == "rejected");
    }
}
