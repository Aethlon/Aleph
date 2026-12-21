use rusqlite::Connection;

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct DecisionNode {
    pub id: String,
    pub decision: String,
    pub reason: String,
    pub alternatives: Option<String>,
    pub outcome: Option<String>,
    pub confidence: f64,
    pub related_facts: Option<String>,
    pub session_id: Option<String>,
    pub commit_hash: Option<String>,
    pub created_at: i64,
}

pub struct DecisionGraphManager;

impl DecisionGraphManager {
    pub fn get_decision_graph(conn: &Connection) -> Result<Vec<DecisionNode>, String> {
        let mut stmt = conn.prepare(
            "SELECT id, decision, reason, alternatives, outcome, confidence, related_facts, session_id, created_at
             FROM decisions ORDER BY created_at DESC LIMIT 100"
        ).map_err(|e| e.to_string())?;

        let rows = stmt
            .query_map([], |row| {
                Ok(DecisionNode {
                    id: row.get(0)?,
                    decision: row.get(1)?,
                    reason: row.get(2)?,
                    alternatives: row.get(3)?,
                    outcome: row.get(4)?,
                    confidence: row.get(5)?,
                    related_facts: row.get(6)?,
                    session_id: row.get(7)?,
                    commit_hash: None,
                    created_at: row.get(8)?,
                })
            })
            .map_err(|e| e.to_string())?;

        let mut nodes = Vec::new();
        for r in rows {
            nodes.push(r.map_err(|e| e.to_string())?);
        }
        Ok(nodes)
    }
}
