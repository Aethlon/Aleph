use serde::{Deserialize, Serialize};
use rusqlite::Connection;
use crate::memory::constraint_memory::ConstraintMemoryEngine;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ConstraintViolation {
    pub constraint_id: String,
    pub rule: String,
    pub reason: String,
    pub severity: String,
    pub line_number: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct LintCheckResult {
    pub allowed: bool,
    pub violations: Vec<ConstraintViolation>,
}

pub struct PreWriteConstraintLinter;

impl PreWriteConstraintLinter {
    pub fn lint_diff(
        conn: &Connection,
        _file_path: &str,
        proposed_content: &str,
    ) -> Result<LintCheckResult, String> {
        let constraints = ConstraintMemoryEngine::get_active_constraints_for_query(conn, Some(proposed_content))?;
        let mut violations = Vec::new();
        let mut allowed = true;

        for c in constraints {
            if c.rule.contains("NO_UNWRAP") && proposed_content.contains(".unwrap()") {
                violations.push(ConstraintViolation {
                    constraint_id: c.id.clone(),
                    rule: c.rule.clone(),
                    reason: c.reason.clone(),
                    severity: c.severity.clone(),
                    line_number: None,
                });
                if c.severity == "hard" {
                    allowed = false;
                }
            }
        }

        Ok(LintCheckResult { allowed, violations })
    }
}
