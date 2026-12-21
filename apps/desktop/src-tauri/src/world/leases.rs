//! File ownership leases for Aleph crew goals.
//!
//! A lease is an exclusive, time-bounded claim by one crew goal over a project
//! path. Leases are branch-independent: the resource key is the normalized
//! `<project dir>/<relative path>` (see
//! [`super::crews::lease_resource_for_path`]), so two goals working on separate
//! worktrees of the same project still contend for the same file.
//!
//! The lease store is enforced by
//! [`super::crews::check_write_isolation`], which `swarm::tools` runs before
//! every file-mutating tool call for a session bound to a goal. Expired leases
//! are ignored on read and deleted on the next acquire, so a crashed agent
//! cannot pin a file forever.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use super::crews::{ensure_schema, AlephGoal};
use crate::router::{normalize_resource, resources_overlap};

pub const DEFAULT_LEASE_TTL_MS: i64 = 30 * 60 * 1000;
pub const MAX_LEASE_TTL_MS: i64 = 24 * 60 * 60 * 1000;
pub const MAX_LEASES_PER_ACQUIRE: usize = 64;
pub const MAX_LEASE_LIST: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileLease {
    /// Normalized `<dir>/<path>` resource key.
    pub resource: String,
    pub goal_id: String,
    pub dir: String,
    /// Project-relative path (forward slashes, original casing).
    pub path: String,
    pub acquired_at_ms: i64,
    pub expires_at_ms: i64,
}

const LEASE_COLUMNS: &str = "resource, goal_id, dir, path, acquired_at_ms, expires_at_ms";

fn row_to_lease(row: &Row<'_>) -> rusqlite::Result<FileLease> {
    Ok(FileLease {
        resource: row.get(0)?,
        goal_id: row.get(1)?,
        dir: row.get(2)?,
        path: row.get(3)?,
        acquired_at_ms: row.get(4)?,
        expires_at_ms: row.get(5)?,
    })
}

fn normalize_dir(dir: &str) -> String {
    dir.trim().trim_end_matches(['/', '\\']).to_string()
}

/// Normalize one caller-supplied path to `(resource, project-relative path)`.
///
/// Paths must stay inside the goal's project directory; `..` segments are
/// resolved first and a path that escapes the directory is refused.
pub fn normalize_lease_path(goal_dir: &str, raw_path: &str) -> Result<(String, String), String> {
    let dir = normalize_dir(goal_dir);
    if dir.is_empty() {
        return Err("Goal has no project directory".to_string());
    }
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("Lease path must not be empty".to_string());
    }
    let normalized_dir = normalize_resource(&dir);
    let is_absolute = trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.as_bytes().get(1) == Some(&b':');
    let relative = if is_absolute {
        let normalized_path = normalize_resource(trimmed);
        if normalized_path == normalized_dir {
            return Err("Lease path must name a file, not the project root".to_string());
        }
        normalized_path
            .strip_prefix(&format!("{normalized_dir}/"))
            .ok_or_else(|| {
                format!(
                    "Lease path '{}' is outside the goal's project directory '{}'",
                    raw_path, dir
                )
            })?
            .to_string()
    } else {
        // Resolve `..` against the project dir; reject if it escapes.
        // The replaced string is bound first: the split iterator borrows it,
        // and a temporary in the `for` head is dropped too early (E0716).
        let normalized = trimmed.replace('\\', "/");
        let mut acc: Vec<&str> = Vec::new();
        for part in normalized.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    if acc.pop().is_none() {
                        return Err(format!(
                            "Lease path '{}' escapes the goal's project directory",
                            raw_path
                        ));
                    }
                }
                other => acc.push(other),
            }
        }
        if acc.is_empty() {
            return Err("Lease path must name a file, not the project root".to_string());
        }
        acc.join("/")
    };
    if relative.is_empty() {
        return Err("Lease path must name a file".to_string());
    }
    let resource = normalize_resource(&format!("{dir}/{relative}"));
    Ok((resource, relative))
}

fn purge_expired_conn(conn: &Connection, now: i64) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM haru_aleph_file_leases WHERE expires_at_ms <= ?1",
        params![now],
    )
    .map_err(|e| e.to_string())
}

/// Acquire (or renew) exclusive leases for `paths` on behalf of `goal`.
///
/// Atomic: if any path conflicts with another goal's active lease, nothing is
/// granted and the error names every conflicting holder.
pub fn acquire_leases_conn(
    conn: &Connection,
    goal: &AlephGoal,
    paths: &[String],
    ttl_ms: Option<u64>,
    now: i64,
) -> Result<Vec<FileLease>, String> {
    ensure_schema(conn)?;
    if paths.is_empty() {
        return Err("At least one lease path is required".to_string());
    }
    if paths.len() > MAX_LEASES_PER_ACQUIRE {
        return Err(format!(
            "At most {} paths may be leased per call",
            MAX_LEASES_PER_ACQUIRE
        ));
    }
    if !matches!(goal.status.as_str(), "ready" | "in_progress") {
        return Err(format!(
            "Goal '{}' is '{}' and cannot acquire leases; only ready or in_progress goals may lease files.",
            goal.id, goal.status
        ));
    }
    if !goal.unmet_dependencies.is_empty() {
        return Err(format!(
            "Goal '{}' is blocked by unfinished dependencies: {}. Complete them first.",
            goal.id,
            goal.unmet_dependencies.join(", ")
        ));
    }
    let ttl = ttl_ms
        .map(|v| v.min(MAX_LEASE_TTL_MS as u64).max(1_000) as i64)
        .unwrap_or(DEFAULT_LEASE_TTL_MS);
    // Immediate transaction: the conflict check and the inserts are one unit,
    // so two sessions cannot both pass the check and then both insert, and a
    // mid-way DB error grants nothing.
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    purge_expired_conn(&tx, now)?;

    let dir = normalize_dir(&goal.dir);
    let mut normalized: Vec<(String, String)> = Vec::new();
    for raw in paths {
        let (resource, relative) = normalize_lease_path(&dir, raw)?;
        if !normalized.iter().any(|(r, _)| r == &resource) {
            normalized.push((resource, relative));
        }
    }

    let existing = active_leases_conn(&tx, now)?;
    let mut conflicts: Vec<String> = Vec::new();
    for (resource, relative) in &normalized {
        for lease in &existing {
            if lease.goal_id != goal.id && resources_overlap(&lease.resource, resource) {
                conflicts.push(format!(
                    "'{}' is held by goal '{}' (expires {})",
                    relative, lease.goal_id, lease.expires_at_ms
                ));
            }
        }
    }
    if !conflicts.is_empty() {
        return Err(format!(
            "File ownership conflict: {}. Release or wait for the lease to expire, or coordinate through a handoff.",
            conflicts.join("; ")
        ));
    }

    let expires = now.saturating_add(ttl);
    let mut granted = Vec::new();
    for (resource, relative) in &normalized {
        // Renewing our own lease keeps acquired_at_ms and refreshes expiry.
        tx.execute(
            "INSERT INTO haru_aleph_file_leases
               (resource, goal_id, dir, path, acquired_at_ms, expires_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(resource, goal_id) DO UPDATE SET
               dir = excluded.dir,
               path = excluded.path,
               expires_at_ms = excluded.expires_at_ms",
            params![resource, &goal.id, &dir, relative, now, expires],
        )
        .map_err(|e| e.to_string())?;
        let lease = tx
            .query_row(
                &format!(
                    "SELECT {LEASE_COLUMNS} FROM haru_aleph_file_leases WHERE resource = ?1 AND goal_id = ?2"
                ),
                params![resource, &goal.id],
                row_to_lease,
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(lease) = lease {
            granted.push(lease);
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(granted)
}

/// Release leases for `goal`. `paths = None` releases every lease the goal
/// holds. Returns the number of released rows.
pub fn release_leases_conn(
    conn: &Connection,
    goal: &AlephGoal,
    paths: Option<&[String]>,
    now: i64,
) -> Result<usize, String> {
    ensure_schema(conn)?;
    purge_expired_conn(conn, now)?;
    match paths {
        None => release_all_for_goal_conn(conn, &goal.id),
        Some(paths) if paths.is_empty() => release_all_for_goal_conn(conn, &goal.id),
        Some(paths) => {
            let dir = normalize_dir(&goal.dir);
            let mut released = 0usize;
            for raw in paths {
                let (resource, _) = normalize_lease_path(&dir, raw)?;
                released += conn
                    .execute(
                        "DELETE FROM haru_aleph_file_leases WHERE goal_id = ?1 AND resource = ?2",
                        params![&goal.id, &resource],
                    )
                    .map_err(|e| e.to_string())?;
            }
            Ok(released)
        }
    }
}

/// Release every lease held by a goal (used on completion/failure/cancel).
pub fn release_all_for_goal_conn(conn: &Connection, goal_id: &str) -> Result<usize, String> {
    ensure_schema(conn)?;
    conn.execute(
        "DELETE FROM haru_aleph_file_leases WHERE goal_id = ?1",
        params![goal_id],
    )
    .map_err(|e| e.to_string())
}

/// Every active lease, for internal conflict checks.
///
/// Uncapped and unscoped on purpose: the resource key already carries the
/// normalized project dir, so overlap is decided by [`resources_overlap`]
/// alone, and truncating (or filtering by an exact dir spelling) could hide a
/// conflicting holder.
pub(crate) fn active_leases_conn(conn: &Connection, now: i64) -> Result<Vec<FileLease>, String> {
    ensure_schema(conn)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {LEASE_COLUMNS} FROM haru_aleph_file_leases WHERE expires_at_ms > ?1"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![now], row_to_lease)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

pub fn list_leases_conn(
    conn: &Connection,
    dir: Option<&str>,
    goal_id: Option<&str>,
    include_expired: bool,
    now: i64,
) -> Result<Vec<FileLease>, String> {
    ensure_schema(conn)?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {LEASE_COLUMNS} FROM haru_aleph_file_leases ORDER BY dir ASC, path ASC, goal_id ASC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], row_to_lease)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let dir_norm = dir.map(normalize_resource);
    let mut out: Vec<FileLease> = rows
        .into_iter()
        .filter(|lease| {
            if let Some(dir) = &dir_norm {
                if normalize_resource(&lease.dir) != *dir {
                    return false;
                }
            }
            if let Some(goal_id) = goal_id {
                if lease.goal_id != goal_id {
                    return false;
                }
            }
            if !include_expired && lease.expires_at_ms <= now {
                return false;
            }
            true
        })
        .collect();
    if out.len() > MAX_LEASE_LIST {
        out.truncate(MAX_LEASE_LIST);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::crews::{create_goal_conn, ensure_schema, GoalCreate};

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_schema(&conn).expect("schema");
        conn
    }

    fn goal(conn: &Connection, id_goal: &str) -> AlephGoal {
        create_goal_conn(
            conn,
            &GoalCreate {
                goal: id_goal.to_string(),
                dir: "c:/proj".to_string(),
                ..Default::default()
            },
            100,
        )
        .unwrap()
    }

    #[test]
    fn lease_paths_normalize_and_reject_escapes() {
        assert_eq!(
            normalize_lease_path("C:/Proj", "src\\auth.rs").unwrap(),
            ("c:/proj/src/auth.rs".to_string(), "src/auth.rs".to_string())
        );
        assert_eq!(
            normalize_lease_path("c:/proj", "./src/../src/a.rs").unwrap(),
            ("c:/proj/src/a.rs".to_string(), "src/a.rs".to_string())
        );
        assert_eq!(
            normalize_lease_path("c:/proj", "c:/proj/src/a.rs")
                .unwrap()
                .0,
            "c:/proj/src/a.rs"
        );
        assert!(normalize_lease_path("c:/proj", "../other/a.rs").is_err());
        assert!(normalize_lease_path("c:/proj", "c:/elsewhere/a.rs").is_err());
        assert!(normalize_lease_path("c:/proj", "").is_err());
        assert!(normalize_lease_path("c:/proj", ".").is_err());
    }

    #[test]
    fn a_directory_lease_overlaps_files_beneath_it() {
        let conn = test_conn();
        let a = goal(&conn, "a");
        let b = goal(&conn, "b");
        acquire_leases_conn(&conn, &a, &["src/auth".to_string()], None, 200).unwrap();
        let err = acquire_leases_conn(&conn, &b, &["src/auth/token.rs".to_string()], None, 201)
            .unwrap_err();
        assert!(err.contains(&a.id), "{err}");
        // Sibling prefix is not an overlap.
        acquire_leases_conn(&conn, &b, &["src/authz.rs".to_string()], None, 202).unwrap();
    }

    #[test]
    fn an_atomic_acquire_grants_nothing_when_any_path_conflicts() {
        let conn = test_conn();
        let a = goal(&conn, "a");
        let b = goal(&conn, "b");
        acquire_leases_conn(&conn, &a, &["src/a.rs".to_string()], None, 200).unwrap();
        let err = acquire_leases_conn(
            &conn,
            &b,
            &["src/b.rs".to_string(), "src/a.rs".to_string()],
            None,
            201,
        )
        .unwrap_err();
        assert!(err.contains("src/a.rs"), "{err}");
        let b_leases = list_leases_conn(&conn, Some("c:/proj"), Some(&b.id), false, 201).unwrap();
        assert!(b_leases.is_empty(), "conflicting acquire must be atomic");
    }

    #[test]
    fn lease_ttl_is_clamped_and_defaulted() {
        let conn = test_conn();
        let a = goal(&conn, "a");
        let leases =
            acquire_leases_conn(&conn, &a, &["src/a.rs".to_string()], Some(10), 200).unwrap();
        assert_eq!(leases[0].expires_at_ms, 200 + 1_000);
        let leases =
            acquire_leases_conn(&conn, &a, &["src/a.rs".to_string()], Some(u64::MAX), 200).unwrap();
        assert_eq!(leases[0].expires_at_ms, 200 + MAX_LEASE_TTL_MS);
        let leases = acquire_leases_conn(&conn, &a, &["src/a.rs".to_string()], None, 200).unwrap();
        assert_eq!(leases[0].expires_at_ms, 200 + DEFAULT_LEASE_TTL_MS);
    }
}
