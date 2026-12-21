use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct CodePattern {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub example_snippet: Option<String>,
    pub confidence: f64,
    pub occurrence_count: i64,
    pub scope: String,
    pub created_at: i64,
    pub updated_at: i64,
}

pub struct PatternMemoryEngine;

impl PatternMemoryEngine {
    pub fn record_pattern(
        conn: &Connection,
        name: &str,
        category: &str,
        description: &str,
        example_snippet: Option<&str>,
        scope: &str,
    ) -> Result<String, String> {
        let id = format!("pat-{}", Uuid::new_v4());
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT INTO patterns (id, name, category, description, example_snippet, confidence, occurrence_count, scope, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0.85, 1, ?6, ?7, ?7)",
            params![id, name, category, description, example_snippet, scope, now],
        ).map_err(|e| e.to_string())?;
        Ok(id)
    }

    pub fn list_patterns(conn: &Connection, limit: usize) -> Result<Vec<CodePattern>, String> {
        let mut stmt = conn.prepare(
            "SELECT id, name, category, description, example_snippet, confidence, occurrence_count, scope, created_at, updated_at
             FROM patterns ORDER BY confidence DESC, updated_at DESC LIMIT ?1"
        ).map_err(|e| e.to_string())?;

        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(CodePattern {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    category: row.get(2)?,
                    description: row.get(3)?,
                    example_snippet: row.get(4)?,
                    confidence: row.get(5)?,
                    occurrence_count: row.get(6)?,
                    scope: row.get(7)?,
                    created_at: row.get(8)?,
                    updated_at: row.get(9)?,
                })
            })
            .map_err(|e| e.to_string())?;

        let mut list = Vec::new();
        for r in rows {
            list.push(r.map_err(|e| e.to_string())?);
        }
        Ok(list)
    }
}
