/// Durable Sessions — persist PTY session metadata to SQLite so the
/// frontend can restore the tab layout across app restarts.
///
/// The actual PTY processes cannot survive a restart (they die with the
/// app), but we save: which directories had open terminals, what shell was
/// used, tab titles, and dimensions. On startup the frontend reads these
/// records and recreates the same tab structure.
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub cwd: String,
    pub shell: Option<String>,
    pub title: String,
    pub tab_type: String,
    pub cols: u16,
    pub rows: u16,
    pub created_at: i64,
    pub last_active: i64,
}

/// Save (upsert) a session's metadata so it can be restored later.
pub fn save_session(conn: &Connection, meta: &SessionMeta) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO session_metadata (id, cwd, shell, title, tab_type, cols, rows, created_at, last_active)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            meta.id,
            meta.cwd,
            meta.shell,
            meta.title,
            meta.tab_type,
            meta.cols as i64,
            meta.rows as i64,
            meta.created_at,
            meta.last_active,
        ],
    )
    .map_err(|e| format!("save_session failed: {}", e))?;
    Ok(())
}

/// Remove a session from the persistent store (called when a tab is closed).
pub fn delete_session(conn: &Connection, session_id: &str) -> Result<(), String> {
    conn.execute(
        "DELETE FROM session_metadata WHERE id = ?1",
        params![session_id],
    )
    .map_err(|e| format!("delete_session failed: {}", e))?;
    Ok(())
}

/// Load all persisted sessions for a given project directory, ordered by
/// creation time (oldest first — the frontend restores them in that order).
pub fn load_sessions(conn: &Connection, dir: &str) -> Result<Vec<SessionMeta>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, cwd, shell, title, tab_type, cols, rows, created_at, last_active
             FROM session_metadata WHERE cwd = ?1 ORDER BY created_at ASC",
        )
        .map_err(|e| format!("load_sessions prepare failed: {}", e))?;

    let rows = stmt
        .query_map(params![dir], |row| {
            Ok(SessionMeta {
                id: row.get(0)?,
                cwd: row.get(1)?,
                shell: row.get(2)?,
                title: row.get(3)?,
                tab_type: row.get(4)?,
                cols: row.get::<_, i64>(5)? as u16,
                rows: row.get::<_, i64>(6)? as u16,
                created_at: row.get(7)?,
                last_active: row.get(8)?,
            })
        })
        .map_err(|e| format!("load_sessions query failed: {}", e))?;

    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("load_sessions collect failed: {}", e))
}

/// Update the `last_active` timestamp for a session (called periodically or
/// on tab switch).
pub fn touch_session(conn: &Connection, session_id: &str) -> Result<(), String> {
    let now = now_unix();
    conn.execute(
        "UPDATE session_metadata SET last_active = ?1 WHERE id = ?2",
        params![now, session_id],
    )
    .map_err(|e| format!("touch_session failed: {}", e))?;
    Ok(())
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().expect("failed to open in-memory db");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS session_metadata (
                id          TEXT PRIMARY KEY,
                cwd         TEXT NOT NULL,
                shell       TEXT,
                title       TEXT NOT NULL,
                tab_type    TEXT NOT NULL DEFAULT 'terminal',
                cols        INTEGER NOT NULL DEFAULT 80,
                rows        INTEGER NOT NULL DEFAULT 24,
                created_at  INTEGER NOT NULL,
                last_active INTEGER NOT NULL
            )",
        )
        .expect("failed to create table");
        conn
    }

    fn make_meta(id: &str, cwd: &str) -> SessionMeta {
        SessionMeta {
            id: id.to_string(),
            cwd: cwd.to_string(),
            shell: Some("powershell.exe".to_string()),
            title: "Terminal".to_string(),
            tab_type: "terminal".to_string(),
            cols: 80,
            rows: 24,
            created_at: 1000,
            last_active: 2000,
        }
    }

    #[test]
    fn save_session_creates_row() {
        let conn = setup_db();
        let meta = make_meta("s1", "/home/project");
        save_session(&conn, &meta).unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM session_metadata", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn upsert_overwrites_existing() {
        let conn = setup_db();
        let meta1 = make_meta("s1", "/home/project");
        save_session(&conn, &meta1).unwrap();

        let meta2 = SessionMeta {
            id: "s1".to_string(),
            cwd: "/home/other".to_string(),
            shell: Some("cmd.exe".to_string()),
            title: "Updated".to_string(),
            tab_type: "terminal".to_string(),
            cols: 120,
            rows: 40,
            created_at: 500,
            last_active: 3000,
        };
        save_session(&conn, &meta2).unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM session_metadata", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1, "should still be 1 row after upsert");

        let (title, shell): (String, Option<String>) = conn
            .query_row(
                "SELECT title, shell FROM session_metadata WHERE id = 's1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(title, "Updated");
        assert_eq!(shell, Some("cmd.exe".to_string()));
    }

    #[test]
    fn load_sessions_returns_empty_for_no_data() {
        let conn = setup_db();
        let sessions = load_sessions(&conn, "/some/dir").unwrap();
        assert!(sessions.is_empty());
    }

    #[test]
    fn load_sessions_returns_correct_records() {
        let conn = setup_db();
        save_session(&conn, &make_meta("a", "/home/project")).unwrap();
        save_session(&conn, &make_meta("b", "/home/project")).unwrap();
        save_session(&conn, &make_meta("c", "/home/other")).unwrap();

        let sessions = load_sessions(&conn, "/home/project").unwrap();
        assert_eq!(sessions.len(), 2);
        let ids: Vec<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
        assert!(ids.contains(&"a"));
        assert!(ids.contains(&"b"));
    }

    #[test]
    fn load_sessions_ordered_by_created_at() {
        let conn = setup_db();
        let mut meta1 = make_meta("first", "/home/project");
        meta1.created_at = 100;
        let mut meta2 = make_meta("second", "/home/project");
        meta2.created_at = 200;
        let mut meta3 = make_meta("third", "/home/project");
        meta3.created_at = 150;

        save_session(&conn, &meta2).unwrap();
        save_session(&conn, &meta1).unwrap();
        save_session(&conn, &meta3).unwrap();

        let sessions = load_sessions(&conn, "/home/project").unwrap();
        assert_eq!(sessions.len(), 3);
        // Should be ordered by created_at ASC: 100, 150, 200
        assert_eq!(sessions[0].id, "first");
        assert_eq!(sessions[1].id, "third");
        assert_eq!(sessions[2].id, "second");
    }

    #[test]
    fn delete_session_removes_record() {
        let conn = setup_db();
        save_session(&conn, &make_meta("to_delete", "/dir")).unwrap();
        save_session(&conn, &make_meta("to_keep", "/dir")).unwrap();

        delete_session(&conn, "to_delete").unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM session_metadata", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);

        let remaining: String = conn
            .query_row("SELECT id FROM session_metadata", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, "to_keep");
    }

    #[test]
    fn delete_session_nonexistent_is_ok() {
        let conn = setup_db();
        let result = delete_session(&conn, "nonexistent");
        assert!(result.is_ok());
    }

    #[test]
    fn touch_session_updates_last_active() {
        let conn = setup_db();
        save_session(&conn, &make_meta("touch_me", "/dir")).unwrap();

        let before: i64 = conn
            .query_row(
                "SELECT last_active FROM session_metadata WHERE id = 'touch_me'",
                [],
                |r| r.get(0),
            )
            .unwrap();

        std::thread::sleep(std::time::Duration::from_millis(10));
        touch_session(&conn, "touch_me").unwrap();

        let after: i64 = conn
            .query_row(
                "SELECT last_active FROM session_metadata WHERE id = 'touch_me'",
                [],
                |r| r.get(0),
            )
            .unwrap();

        assert!(after > before, "last_active should be updated");
    }

    #[test]
    fn touch_session_nonexistent_no_error() {
        let conn = setup_db();
        let result = touch_session(&conn, "nonexistent");
        assert!(result.is_ok());
    }

    #[test]
    fn multiple_session_persistence_and_retrieval() {
        let conn = setup_db();
        for i in 0..20 {
            let meta = SessionMeta {
                id: format!("session-{}", i),
                cwd: "/shared/dir".to_string(),
                shell: Some("bash".to_string()),
                title: format!("Tab {}", i),
                tab_type: "terminal".to_string(),
                cols: 80 + (i % 10) as u16,
                rows: 24,
                created_at: 1000 + i,
                last_active: 2000 + i,
            };
            save_session(&conn, &meta).unwrap();
        }

        let sessions = load_sessions(&conn, "/shared/dir").unwrap();
        assert_eq!(sessions.len(), 20);

        // Delete every other session
        for i in (0..20).step_by(2) {
            delete_session(&conn, &format!("session-{}", i)).unwrap();
        }

        let remaining = load_sessions(&conn, "/shared/dir").unwrap();
        assert_eq!(remaining.len(), 10);
    }

    #[test]
    fn session_meta_default_fields() {
        let meta = SessionMeta {
            id: "default-test".to_string(),
            cwd: "/test".to_string(),
            shell: None,
            title: "Untitled".to_string(),
            tab_type: "terminal".to_string(),
            cols: 0,
            rows: 0,
            created_at: 0,
            last_active: 0,
        };
        let conn = setup_db();
        save_session(&conn, &meta).unwrap();
        let sessions = load_sessions(&conn, "/test").unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, "default-test");
    }

    #[test]
    fn session_meta_serialization_roundtrip() {
        let meta = make_meta("ser-test", "/ser-dir");
        let json = serde_json::to_string(&meta).unwrap();
        let round: SessionMeta = serde_json::from_str(&json).unwrap();
        assert_eq!(round.id, "ser-test");
        assert_eq!(round.cwd, "/ser-dir");
        assert_eq!(round.cols, 80);
        assert_eq!(round.rows, 24);
    }
}
