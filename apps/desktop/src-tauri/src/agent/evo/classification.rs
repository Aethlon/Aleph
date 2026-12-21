//! Phase 45: classification evidence and calibration.
//!
//! A task profile is only useful if its mistakes are visible. At settlement
//! the loop stores what it predicted next to what the run actually cost, and
//! independent failure categories later add which predicted risks
//! materialized. Nothing here changes routing: the report is the input to
//! that decision, not the decision.

use super::store;
use crate::agent::acceptance::TaskProfile;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

pub const MAX_RECORDS_PER_SCOPE: usize = 500;

pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS haru_evo_classification (
            scope TEXT NOT NULL,
            session_id TEXT NOT NULL,
            intent TEXT NOT NULL,
            domain TEXT NOT NULL,
            predicted_complexity TEXT NOT NULL,
            observed_complexity TEXT NOT NULL,
            predicted_risks_json TEXT NOT NULL DEFAULT '[]',
            materialized_risks_json TEXT NOT NULL DEFAULT '[]',
            confidence REAL NOT NULL DEFAULT 0,
            outcome TEXT NOT NULL,
            turns INTEGER NOT NULL DEFAULT 0,
            tool_calls INTEGER NOT NULL DEFAULT 0,
            files_changed INTEGER NOT NULL DEFAULT 0,
            duration_ms INTEGER NOT NULL DEFAULT 0,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY(scope, session_id)
        );
        CREATE INDEX IF NOT EXISTS idx_haru_evo_classification_scope
            ON haru_evo_classification(scope, created_at_ms DESC);",
    )
    .map_err(|e| format!("evo classification schema: {e}"))
}

/// Realized effort band. Complexity is judged by what the run spent, never by
/// what the model said about it.
pub fn observed_complexity(turns: u32, tool_calls: u32, files_changed: u32) -> &'static str {
    if turns >= 20 || tool_calls >= 30 || files_changed >= 8 {
        "high"
    } else if turns >= 8 || tool_calls >= 8 || files_changed >= 3 {
        "medium"
    } else {
        "low"
    }
}

fn rank(level: &str) -> u8 {
    match level {
        "critical" => 3,
        "high" => 2,
        "medium" => 1,
        _ => 0,
    }
}

/// Risk vocabulary shared with the independent failure categories. Only
/// categories that name a predicted risk can materialize one.
pub fn risks_for_categories(categories: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for category in categories {
        let risk = match category.as_str() {
            "concurrency" => "race_condition",
            "boundary_condition" => "boundary_condition",
            "state_management" => "state_corruption",
            "requirement_omission" => "missed_requirement",
            _ => continue,
        };
        if !out.iter().any(|item| item == risk) {
            out.push(risk.to_string());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClassificationRecord {
    pub session_id: String,
    pub intent: String,
    pub domain: String,
    pub predicted_complexity: String,
    pub observed_complexity: String,
    pub predicted_risks: Vec<String>,
    pub materialized_risks: Vec<String>,
    pub confidence: f64,
    pub outcome: String,
    pub turns: u32,
    pub tool_calls: u32,
    pub files_changed: u32,
    pub duration_ms: u64,
}

impl ClassificationRecord {
    pub fn from_run(
        session_id: &str,
        profile: &TaskProfile,
        outcome: &str,
        turns: u32,
        tool_calls: u32,
        files_changed: u32,
        duration_ms: u64,
    ) -> Self {
        Self {
            session_id: session_id.to_string(),
            intent: profile.intent.clone(),
            domain: profile.domain.clone(),
            predicted_complexity: profile.complexity.clone(),
            observed_complexity: observed_complexity(turns, tool_calls, files_changed).to_string(),
            predicted_risks: profile.risks.clone(),
            materialized_risks: Vec::new(),
            confidence: profile.confidence,
            outcome: outcome.to_string(),
            turns,
            tool_calls,
            files_changed,
            duration_ms,
        }
    }
}

pub fn record(conn: &Connection, scope: &str, record: &ClassificationRecord) -> Result<(), String> {
    ensure_schema(conn)?;
    conn.execute(
        "INSERT INTO haru_evo_classification
            (scope, session_id, intent, domain, predicted_complexity, observed_complexity,
             predicted_risks_json, materialized_risks_json, confidence, outcome, turns,
             tool_calls, files_changed, duration_ms, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT(scope, session_id) DO UPDATE SET
            intent = excluded.intent,
            domain = excluded.domain,
            predicted_complexity = excluded.predicted_complexity,
            observed_complexity = excluded.observed_complexity,
            predicted_risks_json = excluded.predicted_risks_json,
            confidence = excluded.confidence,
            outcome = excluded.outcome,
            turns = excluded.turns,
            tool_calls = excluded.tool_calls,
            files_changed = excluded.files_changed,
            duration_ms = excluded.duration_ms",
        params![
            scope,
            record.session_id,
            record.intent,
            record.domain,
            record.predicted_complexity,
            record.observed_complexity,
            serde_json::to_string(&record.predicted_risks).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&record.materialized_risks).unwrap_or_else(|_| "[]".into()),
            record.confidence,
            record.outcome,
            record.turns,
            record.tool_calls,
            record.files_changed,
            record.duration_ms,
            store::now_ms(),
        ],
    )
    .map_err(|e| format!("evo classification insert: {e}"))?;
    conn.execute(
        "DELETE FROM haru_evo_classification WHERE rowid IN
            (SELECT rowid FROM haru_evo_classification WHERE scope = ?1
             ORDER BY created_at_ms DESC, rowid DESC LIMIT -1 OFFSET ?2)",
        params![scope, MAX_RECORDS_PER_SCOPE as i64],
    )
    .map_err(|e| format!("evo classification prune: {e}"))?;
    Ok(())
}

/// Fire-and-forget settlement hook. It never delays or changes the run.
pub fn record_background(dir: &str, entry: ClassificationRecord) {
    let scope = store::normalize_scope(dir);
    tauri::async_runtime::spawn_blocking(move || {
        let result = super::open_connection().and_then(|conn| self::record(&conn, &scope, &entry));
        if let Err(error) = result {
            tracing::warn!(target: "haru::evo", %error, "classification record skipped");
        }
    });
}

/// Independent evidence adds the failure category the loop could not know.
pub fn attach_category(
    conn: &Connection,
    scope: &str,
    session: &str,
    category: &str,
) -> Result<bool, String> {
    let risks = risks_for_categories(&[category.to_string()]);
    if risks.is_empty() {
        return Ok(false);
    }
    ensure_schema(conn)?;
    let existing: Option<String> = conn
        .query_row(
            "SELECT materialized_risks_json FROM haru_evo_classification
             WHERE scope = ?1 AND session_id = ?2",
            params![scope, session],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("evo classification lookup: {e}"))?;
    let Some(existing) = existing else {
        return Ok(false);
    };
    let mut current: Vec<String> = serde_json::from_str(&existing).unwrap_or_default();
    let before = current.len();
    for risk in risks {
        if !current.iter().any(|item| *item == risk) {
            current.push(risk);
        }
    }
    if current.len() == before {
        return Ok(false);
    }
    conn.execute(
        "UPDATE haru_evo_classification SET materialized_risks_json = ?1
         WHERE scope = ?2 AND session_id = ?3",
        params![
            serde_json::to_string(&current).unwrap_or_else(|_| "[]".into()),
            scope,
            session
        ],
    )
    .map_err(|e| format!("evo classification update: {e}"))?;
    Ok(true)
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    pub samples: usize,
    pub complexity_exact: usize,
    pub complexity_over: usize,
    pub complexity_under: usize,
    pub predicted_risks: usize,
    pub materialized_risks: usize,
    pub matched_risks: usize,
    pub failed_samples: usize,
    pub failed_with_matched_risk: usize,
    pub mean_confidence: f64,
}

impl Calibration {
    pub fn complexity_accuracy(&self) -> Option<f64> {
        (self.samples > 0).then(|| self.complexity_exact as f64 / self.samples as f64)
    }

    /// Share of predicted risks that later materialized. Only independent
    /// categories can materialize a risk, so this is a conservative lower
    /// bound: a handled risk counts as a miss.
    pub fn risk_precision(&self) -> Option<f64> {
        (self.predicted_risks > 0).then(|| self.matched_risks as f64 / self.predicted_risks as f64)
    }

    /// Share of failed samples whose failure category had been predicted.
    pub fn risk_hit_rate(&self) -> Option<f64> {
        (self.failed_samples > 0)
            .then(|| self.failed_with_matched_risk as f64 / self.failed_samples as f64)
    }

    pub fn confidence(&self) -> Option<f64> {
        (self.samples > 0).then(|| self.mean_confidence / self.samples as f64)
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "samples": self.samples,
            "complexity_exact": self.complexity_exact,
            "complexity_over": self.complexity_over,
            "complexity_under": self.complexity_under,
            "predicted_risks": self.predicted_risks,
            "materialized_risks": self.materialized_risks,
            "matched_risks": self.matched_risks,
            "failed_samples": self.failed_samples,
            "failed_with_matched_risk": self.failed_with_matched_risk,
            "complexity_accuracy": self.complexity_accuracy(),
            "risk_precision": self.risk_precision(),
            "risk_hit_rate": self.risk_hit_rate(),
            "confidence": self.confidence(),
        })
    }
}

pub fn calibration(conn: &Connection, scope: &str) -> Result<Calibration, String> {
    ensure_schema(conn)?;
    let mut stmt = conn
        .prepare(
            "SELECT predicted_complexity, observed_complexity, predicted_risks_json,
                    materialized_risks_json, confidence, outcome
             FROM haru_evo_classification WHERE scope = ?1",
        )
        .map_err(|e| format!("evo calibration: {e}"))?;
    let rows = stmt
        .query_map([scope], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, f64>(4)?,
                row.get::<_, String>(5)?,
            ))
        })
        .map_err(|e| format!("evo calibration: {e}"))?;
    let mut out = Calibration::default();
    for row in rows {
        let (predicted, observed, predicted_risks, materialized, confidence, outcome) =
            row.map_err(|e| format!("evo calibration row: {e}"))?;
        out.samples += 1;
        match rank(&predicted).cmp(&rank(&observed)) {
            std::cmp::Ordering::Equal => out.complexity_exact += 1,
            std::cmp::Ordering::Greater => out.complexity_over += 1,
            std::cmp::Ordering::Less => out.complexity_under += 1,
        }
        let predicted: Vec<String> = serde_json::from_str(&predicted_risks).unwrap_or_default();
        let materialized: Vec<String> = serde_json::from_str(&materialized).unwrap_or_default();
        let matched = predicted
            .iter()
            .filter(|risk| materialized.iter().any(|item| item == *risk))
            .count();
        out.predicted_risks += predicted.len();
        out.materialized_risks += materialized.len();
        out.matched_risks += matched;
        out.mean_confidence += confidence.clamp(0.0, 1.0);
        if outcome != "completed" {
            out.failed_samples += 1;
            if matched > 0 {
                out.failed_with_matched_risk += 1;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        conn
    }

    fn profile(intent: &str, complexity: &str, risks: &[&str], confidence: f64) -> TaskProfile {
        TaskProfile {
            intent: intent.to_string(),
            domain: "concurrency".to_string(),
            complexity: complexity.to_string(),
            languages: vec!["python".to_string()],
            requires: vec!["concurrency_test".to_string()],
            risks: risks.iter().map(|r| r.to_string()).collect(),
            confidence,
        }
    }

    #[test]
    fn observed_bands_come_from_effort() {
        assert_eq!(observed_complexity(2, 3, 1), "low");
        assert_eq!(observed_complexity(8, 3, 1), "medium");
        assert_eq!(observed_complexity(2, 30, 1), "high");
        assert_eq!(observed_complexity(2, 3, 8), "high");
    }

    #[test]
    fn records_are_idempotent_per_session_and_pruned() {
        let conn = conn();
        let run = ClassificationRecord::from_run(
            "s1",
            &profile("repair", "high", &["race_condition"], 0.85),
            "completed",
            10,
            12,
            4,
            1000,
        );
        record(&conn, "scope", &run).unwrap();
        record(&conn, "scope", &run).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM haru_evo_classification", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
        for i in 0..MAX_RECORDS_PER_SCOPE + 5 {
            let mut next = run.clone();
            next.session_id = format!("extra-{i}");
            record(&conn, "scope", &next).unwrap();
        }
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM haru_evo_classification", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, MAX_RECORDS_PER_SCOPE as i64);
    }

    #[test]
    fn independent_categories_materialize_predicted_risks_once() {
        let conn = conn();
        let run = ClassificationRecord::from_run(
            "s1",
            &profile("repair", "high", &["race_condition"], 0.85),
            "failed",
            10,
            12,
            4,
            1000,
        );
        record(&conn, "scope", &run).unwrap();
        assert!(attach_category(&conn, "scope", "s1", "concurrency").unwrap());
        assert!(!attach_category(&conn, "scope", "s1", "concurrency").unwrap());
        assert!(!attach_category(&conn, "scope", "missing", "concurrency").unwrap());
        assert!(!attach_category(&conn, "scope", "s1", "unknown").unwrap());
        let stored: String = conn
            .query_row(
                "SELECT materialized_risks_json FROM haru_evo_classification WHERE session_id = 's1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stored, "[\"race_condition\"]");
    }

    #[test]
    fn calibration_distinguishes_over_under_and_hits() {
        let conn = conn();
        for (session, complexity, risks, outcome, turns) in [
            ("a", "medium", &["race_condition"][..], "completed", 10),
            ("b", "low", &["boundary_condition"][..], "failed", 12),
            ("c", "medium", &["missed_requirement"][..], "failed", 4),
        ] {
            let run = ClassificationRecord::from_run(
                session,
                &profile("repair", complexity, risks, 0.5),
                outcome,
                turns,
                5,
                2,
                0,
            );
            record(&conn, "scope", &run).unwrap();
        }
        attach_category(&conn, "scope", "b", "boundary_condition").unwrap();
        let out = calibration(&conn, "scope").unwrap();
        assert_eq!(out.samples, 3);
        // a: medium vs medium (exact); b: low vs medium (under); c: medium vs low (over).
        assert_eq!(
            (
                out.complexity_exact,
                out.complexity_under,
                out.complexity_over
            ),
            (1, 1, 1)
        );
        assert_eq!(out.predicted_risks, 3);
        assert_eq!(out.matched_risks, 1);
        assert_eq!(out.failed_samples, 2);
        assert_eq!(out.failed_with_matched_risk, 1);
        assert!((out.risk_hit_rate().unwrap() - 0.5).abs() < 1e-9);
        assert!((out.complexity_accuracy().unwrap() - 1.0 / 3.0).abs() < 1e-9);
        let json = out.to_json();
        assert_eq!(json["samples"], 3);
    }

    #[test]
    fn an_empty_scope_reports_no_ratios_instead_of_zero() {
        let conn = conn();
        let out = calibration(&conn, "nothing").unwrap();
        assert_eq!(out.samples, 0);
        assert_eq!(out.complexity_accuracy(), None);
        assert_eq!(out.risk_precision(), None);
        assert_eq!(out.risk_hit_rate(), None);
        assert_eq!(out.confidence(), None);
    }
}
