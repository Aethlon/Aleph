use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Tag entities (constraints, knowledge facts, episodes, ...) with domains so
/// activation can spread across related memories. Backed by the
/// memory_domains + memory_domain_membership tables.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct MemoryDomain {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
}

pub struct MemoryDomainEngine;

impl MemoryDomainEngine {
    /// Insert the domain if missing; return its id either way. A provided
    /// parent_id is only applied on insert - an existing domain keeps its
    /// current parent.
    pub fn ensure_domain(
        conn: &Connection,
        name: &str,
        parent_id: Option<i64>,
    ) -> Result<i64, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("domain name must not be empty".to_string());
        }
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT INTO memory_domains (name, parent_id, created_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET parent_id = COALESCE(?2, memory_domains.parent_id)",
            params![trimmed, parent_id, now],
        )
        .map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT id FROM memory_domains WHERE name = ?1",
            params![trimmed],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())
    }

    /// Tag an entity (entity_kind = 'constraint' | 'knowledge' | 'episode' | ...)
    /// with a domain. Idempotent: repeated links are ignored.
    pub fn link(
        conn: &Connection,
        entity_kind: &str,
        entity_id: &str,
        domain_id: i64,
    ) -> Result<(), String> {
        conn.execute(
            "INSERT OR IGNORE INTO memory_domain_membership (entity_kind, entity_id, domain_id)
             VALUES (?1, ?2, ?3)",
            params![entity_kind, entity_id, domain_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Domains directly linked to the entity plus every ancestor up the
    /// parent chain, deduplicated and leaf-first.
    pub fn related_domains(
        conn: &Connection,
        entity_kind: &str,
        entity_id: &str,
    ) -> Result<Vec<MemoryDomain>, String> {
        let mut stmt = conn
            .prepare(
                "SELECT d.id, d.name, d.parent_id
             FROM memory_domain_membership m
             JOIN memory_domains d ON d.id = m.domain_id
             WHERE m.entity_kind = ?1 AND m.entity_id = ?2
             ORDER BY d.name",
            )
            .map_err(|e| e.to_string())?;

        let mut out = Vec::new();
        let mut seen: HashSet<i64> = HashSet::new();
        let mut ancestors: Vec<i64> = Vec::new();
        let rows = stmt
            .query_map(params![entity_kind, entity_id], |row| {
                Ok(MemoryDomain {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    parent_id: row.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            let d = r.map_err(|e| e.to_string())?;
            if seen.insert(d.id) {
                if let Some(parent) = d.parent_id {
                    ancestors.push(parent);
                }
                out.push(d);
            }
        }
        while let Some(parent_id) = ancestors.pop() {
            if !seen.insert(parent_id) {
                continue;
            }
            let Some(parent) = Self::load_domain(conn, parent_id)? else {
                continue;
            };
            if let Some(grandparent) = parent.parent_id {
                ancestors.push(grandparent);
            }
            out.push(parent);
        }
        Ok(out)
    }

    fn load_domain(conn: &Connection, id: i64) -> Result<Option<MemoryDomain>, String> {
        conn.query_row(
            "SELECT id, name, parent_id FROM memory_domains WHERE id = ?1",
            params![id],
            |row| {
                Ok(MemoryDomain {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    parent_id: row.get(2)?,
                })
            },
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other.to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE memory_domains (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                parent_id INTEGER REFERENCES memory_domains(id),
                created_at INTEGER NOT NULL
            );
            CREATE TABLE memory_domain_membership (
                entity_kind TEXT NOT NULL,
                entity_id TEXT NOT NULL,
                domain_id INTEGER NOT NULL REFERENCES memory_domains(id),
                UNIQUE(entity_kind, entity_id, domain_id)
            )",
        )
        .unwrap();
        conn
    }

    #[test]
    fn ensure_domain_is_idempotent() {
        let conn = test_conn();
        let a = MemoryDomainEngine::ensure_domain(&conn, "rust", None).unwrap();
        let b = MemoryDomainEngine::ensure_domain(&conn, "rust", None).unwrap();
        assert_eq!(a, b);
        assert_eq!(a, 1);
    }

    #[test]
    fn ensure_domain_rejects_empty_name() {
        let conn = test_conn();
        assert!(MemoryDomainEngine::ensure_domain(&conn, "  ", None).is_err());
    }

    #[test]
    fn link_is_idempotent() {
        let conn = test_conn();
        let d = MemoryDomainEngine::ensure_domain(&conn, "rust", None).unwrap();
        MemoryDomainEngine::link(&conn, "constraint", "c-1", d).unwrap();
        MemoryDomainEngine::link(&conn, "constraint", "c-1", d).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM memory_domain_membership", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn related_domains_includes_ancestors() {
        let conn = test_conn();
        let root = MemoryDomainEngine::ensure_domain(&conn, "backend", None).unwrap();
        let child = MemoryDomainEngine::ensure_domain(&conn, "rust", Some(root)).unwrap();
        MemoryDomainEngine::link(&conn, "constraint", "c-1", child).unwrap();
        let rel = MemoryDomainEngine::related_domains(&conn, "constraint", "c-1").unwrap();
        let names: Vec<String> = rel.iter().map(|d| d.name.clone()).collect();
        assert_eq!(names, vec!["rust".to_string(), "backend".to_string()]);
    }

    #[test]
    fn related_domains_empty_for_untagged() {
        let conn = test_conn();
        let rel = MemoryDomainEngine::related_domains(&conn, "constraint", "missing").unwrap();
        assert!(rel.is_empty());
    }
}
