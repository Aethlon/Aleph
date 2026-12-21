use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MemoryConstraint {
    pub id: String,
    pub rule: String,
    pub reason: String,
    pub scope: String,
    pub severity: String,
    pub active: bool,
    pub created_at: i64,
}

pub struct ConstraintMemoryEngine;

const MAX_ACTIVATED: usize = 12;

impl ConstraintMemoryEngine {
    pub fn add_constraint(
        conn: &Connection,
        rule: &str,
        reason: &str,
        scope: &str,
        severity: &str,
    ) -> Result<String, String> {
        let id = format!("const-{}", Uuid::new_v4());
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT INTO constraints (id, rule, reason, scope, severity, active, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6)",
            params![id, rule, reason, scope, severity, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(id)
    }

    /// All active constraints, newest first. Kept as the zero-query entry point
    /// so existing callers (run loop, Tauri command) compile unchanged.
    pub fn get_active_constraints(conn: &Connection) -> Result<Vec<MemoryConstraint>, String> {
        Self::get_active_constraints_for_query(conn, None)
    }

    /// Deeper activation: exact token matches are scored highest, then
    /// semantic cosine similarity (embed_weighted) when an embeddings table
    /// exists, otherwise token-overlap; constraints sharing a domain with
    /// another active constraint get a +1 priority boost per shared domain.
    /// Hard constraints always sort before advisory ones. Capped at 12.
    pub fn get_active_constraints_for_query(
        conn: &Connection,
        query: Option<&str>,
    ) -> Result<Vec<MemoryConstraint>, String> {
        let constraints = Self::load_active(conn)?;
        let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) else {
            return Ok(constraints);
        };

        let domain_map = Self::domain_map(conn);
        let embeddings_available = Self::embeddings_available(conn);
        let query_tokens: HashSet<String> =
            query.split_whitespace().map(|t| t.to_lowercase()).collect();

        let mut scored: Vec<(MemoryConstraint, f64, i64)> = Vec::with_capacity(constraints.len());
        for c in constraints {
            let text = format!("{} {}", c.rule, c.reason).to_lowercase();
            let mut score = 0.0f64;

            let exact = query_tokens
                .iter()
                .filter(|t| text.contains(t.as_str()))
                .count();
            if exact > 0 {
                score += 1.0 + exact as f64;
            }

            if embeddings_available {
                let q_emb = crate::memory::semantic::embed_weighted(query, 128);
                let c_emb = crate::memory::semantic::embed_weighted(&text, 128);
                let sim = Self::cosine_similarity(&q_emb, &c_emb);
                if sim > 0.15 {
                    score += sim;
                }
            } else {
                score += Self::token_overlap(query, &text);
            }

            let boost = Self::domain_boost(&domain_map, &c.id);
            scored.push((c, score, boost));
        }

        scored.sort_by(|a, b| {
            let a_hard = a.0.severity.eq_ignore_ascii_case("hard");
            let b_hard = b.0.severity.eq_ignore_ascii_case("hard");
            b_hard
                .cmp(&a_hard)
                .then(
                    (b.1 + b.2 as f64)
                        .partial_cmp(&(a.1 + a.2 as f64))
                        .unwrap_or(std::cmp::Ordering::Equal),
                )
                .then(b.0.created_at.cmp(&a.0.created_at))
        });

        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for (c, _, _) in scored {
            if seen.insert(c.id.clone()) {
                out.push(c);
            }
            if out.len() >= MAX_ACTIVATED {
                break;
            }
        }
        Ok(out)
    }

    fn load_active(conn: &Connection) -> Result<Vec<MemoryConstraint>, String> {
        let mut stmt = conn
            .prepare(
                "SELECT id, rule, reason, scope, severity, active, created_at
             FROM constraints WHERE active = 1 ORDER BY created_at DESC",
            )
            .map_err(|e| e.to_string())?;

        let rows = stmt
            .query_map([], |row| {
                let active_int: i32 = row.get(5)?;
                Ok(MemoryConstraint {
                    id: row.get(0)?,
                    rule: row.get(1)?,
                    reason: row.get(2)?,
                    scope: row.get(3)?,
                    severity: row.get(4)?,
                    active: active_int == 1,
                    created_at: row.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    fn cosine_similarity(a: &[f32], b: &[f32]) -> f64 {
        if a.is_empty() || a.len() != b.len() {
            return 0.0;
        }
        let mut dot = 0.0f32;
        for (x, y) in a.iter().zip(b.iter()) {
            dot += x * y;
        }
        dot as f64
    }

    fn token_overlap(query: &str, text: &str) -> f64 {
        let q_tokens: HashSet<&str> = query.split_whitespace().collect();
        if q_tokens.is_empty() {
            return 0.0;
        }
        let t_tokens: HashSet<&str> = text.split_whitespace().collect();
        let shared = q_tokens.intersection(&t_tokens).count() as f64;
        shared / q_tokens.len() as f64
    }

    fn embeddings_available(conn: &Connection) -> bool {
        ["semantic_v2", "semantic_embeddings", "memory_embeddings"]
            .iter()
            .any(|t| Self::table_exists(conn, t))
    }

    fn table_exists(conn: &Connection, name: &str) -> bool {
        conn.query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![name],
            |_| Ok(()),
        )
        .is_ok()
    }

    fn domain_map(conn: &Connection) -> HashMap<String, HashSet<i64>> {
        let mut map: HashMap<String, HashSet<i64>> = HashMap::new();
        let Ok(mut stmt) = conn.prepare(
            "SELECT entity_id, domain_id FROM memory_domain_membership
             WHERE entity_kind = 'constraint'",
        ) else {
            return map;
        };
        let Ok(rows) = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        }) else {
            return map;
        };
        for r in rows.flatten() {
            map.entry(r.0).or_default().insert(r.1);
        }
        map
    }

    fn domain_boost(domain_map: &HashMap<String, HashSet<i64>>, id: &str) -> i64 {
        let Some(own) = domain_map.get(id) else {
            return 0;
        };
        let mut boost = 0i64;
        for (other_id, other_domains) in domain_map {
            if other_id != id {
                boost += other_domains.intersection(own).count() as i64;
            }
        }
        boost
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE constraints (
                id TEXT PRIMARY KEY,
                rule TEXT NOT NULL,
                reason TEXT NOT NULL,
                scope TEXT NOT NULL,
                severity TEXT NOT NULL DEFAULT 'hard',
                active INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL
            )",
        )
        .unwrap();
        conn
    }

    #[test]
    fn no_query_returns_all_active() {
        let conn = test_conn();
        let now = 1_000i64;
        for (i, sev) in ["hard", "advisory"].iter().enumerate() {
            conn.execute(
                "INSERT INTO constraints (id, rule, reason, scope, severity, active, created_at)
                 VALUES (?1, ?2, '', 'project', ?3, 1, ?4)",
                params![
                    format!("c-{i}"),
                    format!("RULE_{}", sev.to_uppercase()),
                    sev,
                    now + i as i64
                ],
            )
            .unwrap();
        }
        let list = ConstraintMemoryEngine::get_active_constraints(&conn).unwrap();
        assert_eq!(list.len(), 2);
    }

    #[test]
    fn hard_sorts_before_advisory() {
        let conn = test_conn();
        conn.execute(
            "INSERT INTO constraints (id, rule, reason, scope, severity, active, created_at)
             VALUES ('a', 'ADVISORY_RULE', '', 'p', 'advisory', 1, 2),
                    ('h', 'HARD_RULE', '', 'p', 'hard', 1, 1)",
            [],
        )
        .unwrap();
        let list =
            ConstraintMemoryEngine::get_active_constraints_for_query(&conn, Some("anything"))
                .unwrap();
        assert_eq!(list[0].id, "h");
        assert_eq!(list[1].id, "a");
    }

    #[test]
    fn exact_match_scores_above_unrelated() {
        let conn = test_conn();
        conn.execute(
            "INSERT INTO constraints (id, rule, reason, scope, severity, active, created_at)
             VALUES ('a', 'NEVER unwrap results', '', 'p', 'advisory', 1, 1),
                    ('b', 'unrelated rule about whales', '', 'p', 'advisory', 1, 2)",
            [],
        )
        .unwrap();
        let list = ConstraintMemoryEngine::get_active_constraints_for_query(&conn, Some("unwrap"))
            .unwrap();
        assert_eq!(list[0].id, "a");
    }

    #[test]
    fn domain_boost_lifts_related_constraints() {
        let conn = test_conn();
        conn.execute_batch(
            "CREATE TABLE memory_domains (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                parent_id INTEGER,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE memory_domain_membership (
                entity_kind TEXT NOT NULL,
                entity_id TEXT NOT NULL,
                domain_id INTEGER NOT NULL,
                UNIQUE(entity_kind, entity_id, domain_id)
            )",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO constraints (id, rule, reason, scope, severity, active, created_at)
             VALUES ('x', 'no unwrap', '', 'p', 'hard', 1, 1),
                    ('y', 'use this library', '', 'p', 'advisory', 1, 2),
                    ('z', 'unrelated rule', '', 'p', 'advisory', 1, 3)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO memory_domains (name, created_at) VALUES ('rust', 1), ('db', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO memory_domain_membership (entity_kind, entity_id, domain_id)
             VALUES ('constraint', 'x', 1), ('constraint', 'y', 1), ('constraint', 'z', 2)",
            [],
        )
        .unwrap();
        let list =
            ConstraintMemoryEngine::get_active_constraints_for_query(&conn, Some("no unwrap"))
                .unwrap();
        assert_eq!(list[0].id, "x");
        assert_eq!(list[1].id, "y");
        assert_eq!(list[2].id, "z");
    }

    #[test]
    fn cap_at_twelve() {
        let conn = test_conn();
        for i in 0..20 {
            conn.execute(
                "INSERT INTO constraints (id, rule, reason, scope, severity, active, created_at)
                 VALUES (?1, 'rule text', '', 'p', 'hard', 1, ?2)",
                params![format!("c-{i}"), i],
            )
            .unwrap();
        }
        let list =
            ConstraintMemoryEngine::get_active_constraints_for_query(&conn, Some("rule")).unwrap();
        assert_eq!(list.len(), 12);
    }

    #[test]
    fn token_overlap_basic() {
        assert_eq!(ConstraintMemoryEngine::token_overlap("a b", "a b c"), 1.0);
        assert_eq!(ConstraintMemoryEngine::token_overlap("a b", "b c"), 0.5);
        assert_eq!(ConstraintMemoryEngine::token_overlap("a b", "c d"), 0.0);
        assert_eq!(ConstraintMemoryEngine::token_overlap("", "a"), 0.0);
    }

    #[test]
    fn cosine_similarity_normalized() {
        let a = crate::memory::semantic::embed_weighted("never unwrap results", 128);
        let b = crate::memory::semantic::embed_weighted("never unwrap results", 128);
        let sim = ConstraintMemoryEngine::cosine_similarity(&a, &b);
        assert!((sim - 1.0).abs() < 1e-6, "identical text: {sim}");
        let c = crate::memory::semantic::embed_weighted("blue whale ocean", 128);
        assert!(ConstraintMemoryEngine::cosine_similarity(&a, &c) < 0.2);
    }
}
