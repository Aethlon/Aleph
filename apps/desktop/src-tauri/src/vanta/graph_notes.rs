//! Shared notes attached to graph nodes.
//!
//! A graph note is the collaboration surface on top of the Vanta symbol graph:
//! a person leaves a question, risk or plan on one node in the Graph panel and
//! the agent reads the same row through `vanta op=graph_notes`. Both authors
//! write to one table, which is the point - there is no second, agent-only copy
//! that can drift from what the person sees.
//!
//! The row deliberately denormalises `label`, `file` and `line`. A note is
//! written against a node that may not be in the next bounded slice of the
//! graph (the symbols view is capped), and a note that cannot name its subject
//! without a live index is a note that disappears exactly when it matters.
//!
//! Notes are not a task system, a decision log or a review comment:
//!
//! * review comments are about a diff hunk and die with the diff;
//! * `vanta_notes` are commit-able prose about a file, with markdown export;
//! * a graph note is a pin on one node, open until someone resolves it.
//!
//! Bodies are plaintext and are rendered in the panel, so no secrets.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::schema::ensure_vanta_tables;

/// Long enough for a real explanation, short enough to stay a comment.
pub const MAX_BODY_CHARS: usize = 4_000;
pub const MAX_LABEL_CHARS: usize = 300;
pub const MAX_FILE_CHARS: usize = 1_024;

pub const KINDS: [&str; 4] = ["note", "risk", "question", "plan"];
pub const STATUSES: [&str; 2] = ["open", "resolved"];
pub const AUTHORS: [&str; 2] = ["user", "agent"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphNote {
    pub id: u64,
    pub node_id: String,
    pub label: String,
    pub file: Option<String>,
    pub line: Option<u64>,
    pub kind: String,
    pub body: String,
    pub author: String,
    pub status: String,
    pub created_ms: u64,
    pub updated_ms: u64,
}

/// What a caller supplies to pin a note. Identity and timestamps are the
/// store's; status always starts `open`.
#[derive(Debug, Clone)]
pub struct NewGraphNote {
    pub node_id: String,
    pub label: String,
    pub file: Option<String>,
    pub line: Option<u64>,
    pub kind: String,
    pub body: String,
    pub author: String,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn clean(raw: &str) -> String {
    raw.trim().to_string()
}

fn optional_text(raw: Option<&str>, max: usize, field: &str) -> Result<Option<String>, String> {
    match raw.map(clean).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(value) if value.chars().count() > max => Err(format!(
            "graph_note {field} is longer than {max} characters"
        )),
        Some(value) => Ok(Some(value)),
    }
}

fn validate_status(status: &str) -> Result<String, String> {
    let status = status.trim().to_ascii_lowercase();
    if STATUSES.contains(&status.as_str()) {
        Ok(status)
    } else {
        Err(format!(
            "graph_note status '{status}' is not one of {:?}",
            STATUSES
        ))
    }
}

impl NewGraphNote {
    /// Validate and normalise. Kept on the input type so the Tauri command and
    /// the agent tool cannot disagree about what a valid note is.
    fn validated(self) -> Result<Self, String> {
        let node_id = clean(&self.node_id);
        if node_id.is_empty() {
            return Err("graph_note needs a non-empty node id".to_string());
        }
        if node_id.chars().count() > MAX_FILE_CHARS {
            return Err("graph_note node id is unreasonably long".to_string());
        }
        let label = clean(&self.label);
        let label = if label.is_empty() {
            node_id.clone()
        } else if label.chars().count() > MAX_LABEL_CHARS {
            label.chars().take(MAX_LABEL_CHARS).collect()
        } else {
            label
        };
        let body = clean(&self.body);
        if body.is_empty() {
            return Err("graph_note needs a non-empty body".to_string());
        }
        if body.chars().count() > MAX_BODY_CHARS {
            return Err(format!(
                "graph_note body is longer than {MAX_BODY_CHARS} characters"
            ));
        }
        let kind = self.kind.trim().to_ascii_lowercase();
        let kind = if kind.is_empty() {
            "note".to_string()
        } else if KINDS.contains(&kind.as_str()) {
            kind
        } else {
            return Err(format!(
                "graph_note kind '{kind}' is not one of {:?}",
                KINDS
            ));
        };
        let author = self.author.trim().to_ascii_lowercase();
        let author = if author.is_empty() {
            "user".to_string()
        } else if AUTHORS.contains(&author.as_str()) {
            author
        } else {
            return Err(format!(
                "graph_note author '{author}' is not one of {:?}",
                AUTHORS
            ));
        };
        let file = optional_text(self.file.as_deref(), MAX_FILE_CHARS, "file")?;
        Ok(NewGraphNote {
            node_id,
            label,
            file,
            line: self.line.filter(|line| *line > 0),
            kind,
            body,
            author,
        })
    }
}

fn row_to_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<GraphNote> {
    Ok(GraphNote {
        id: row.get("id")?,
        node_id: row.get("node_id")?,
        label: row.get("label")?,
        file: row.get("file")?,
        line: row.get("line")?,
        kind: row.get("kind")?,
        body: row.get("body")?,
        author: row.get("author")?,
        status: row.get("status")?,
        created_ms: row.get("created_ms")?,
        updated_ms: row.get("updated_ms")?,
    })
}

/// Pin a note to a node. The only write that creates a row; every later change
/// is a status flip, so the prose is never silently replaced.
pub fn add_note(conn: &Connection, new: NewGraphNote) -> Result<GraphNote, String> {
    ensure_vanta_tables(conn).map_err(|e| format!("graph_note schema: {e}"))?;
    let new = new.validated()?;
    let now = now_ms();
    conn.execute(
        "INSERT INTO vanta_graph_notes
            (node_id, label, file, line, kind, body, author, status, created_ms, updated_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'open', ?8, ?8)",
        params![
            new.node_id,
            new.label,
            new.file,
            new.line.map(|line| line as i64),
            new.kind,
            new.body,
            new.author,
            now as i64,
        ],
    )
    .map_err(|e| format!("graph_note insert: {e}"))?;
    let id = conn.last_insert_rowid() as u64;
    load_note(conn, id)?.ok_or_else(|| "graph_note vanished after insert".to_string())
}

pub fn load_note(conn: &Connection, id: u64) -> Result<Option<GraphNote>, String> {
    ensure_vanta_tables(conn).map_err(|e| format!("graph_note schema: {e}"))?;
    conn.query_row(
        "SELECT id, node_id, label, file, line, kind, body, author, status,
                created_ms, updated_ms
           FROM vanta_graph_notes WHERE id = ?1",
        params![id as i64],
        row_to_note,
    )
    .optional()
    .map_err(|e| format!("graph_note read: {e}"))
}

/// List notes, newest first. `node_id` narrows to one pin; `status` accepts
/// `open`, `resolved` or `all`. `file` narrows to a path prefix so the agent can
/// ask "what is open in this file".
pub fn list_notes(
    conn: &Connection,
    node_id: Option<&str>,
    status: Option<&str>,
    file: Option<&str>,
    limit: usize,
) -> Result<Vec<GraphNote>, String> {
    ensure_vanta_tables(conn).map_err(|e| format!("graph_note schema: {e}"))?;
    let node_id = node_id.map(clean).filter(|v| !v.is_empty());
    let status = status.map(clean).filter(|v| !v.is_empty());
    let status = match status.as_deref() {
        None | Some("all") => None,
        Some(raw) => Some(validate_status(raw)?),
    };
    let file = file.map(clean).filter(|v| !v.is_empty());
    let limit = limit.clamp(1, 500) as i64;

    let mut stmt = conn
        .prepare(
            "SELECT id, node_id, label, file, line, kind, body, author, status,
                    created_ms, updated_ms
               FROM vanta_graph_notes
              WHERE (?1 IS NULL OR node_id = ?1)
                AND (?2 IS NULL OR status = ?2)
                AND (?3 IS NULL OR file = ?3 OR file LIKE ?3 || '%')
              ORDER BY updated_ms DESC, id DESC
              LIMIT ?4",
        )
        .map_err(|e| format!("graph_note list: {e}"))?;
    let rows = stmt
        .query_map(params![node_id, status, file, limit], row_to_note)
        .map_err(|e| format!("graph_note list: {e}"))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("graph_note list: {e}"))
}

pub fn set_status(conn: &Connection, id: u64, status: &str) -> Result<Option<GraphNote>, String> {
    ensure_vanta_tables(conn).map_err(|e| format!("graph_note schema: {e}"))?;
    let status = validate_status(status)?;
    let changed = conn
        .execute(
            "UPDATE vanta_graph_notes SET status = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id as i64, status, now_ms() as i64],
        )
        .map_err(|e| format!("graph_note status: {e}"))?;
    if changed == 0 {
        return Ok(None);
    }
    load_note(conn, id)
}

pub fn delete_note(conn: &Connection, id: u64) -> Result<bool, String> {
    ensure_vanta_tables(conn).map_err(|e| format!("graph_note schema: {e}"))?;
    let changed = conn
        .execute(
            "DELETE FROM vanta_graph_notes WHERE id = ?1",
            params![id as i64],
        )
        .map_err(|e| format!("graph_note delete: {e}"))?;
    Ok(changed > 0)
}

/// Open notes per node, for the canvas marker. Bounded because a marker is a
/// badge, not a report: a project with hundreds of open notes still needs the
/// panel to open.
pub fn open_counts(conn: &Connection, limit: usize) -> Result<Vec<(String, usize)>, String> {
    ensure_vanta_tables(conn).map_err(|e| format!("graph_note schema: {e}"))?;
    let mut stmt = conn
        .prepare(
            "SELECT node_id, COUNT(*) FROM vanta_graph_notes
              WHERE status = 'open'
              GROUP BY node_id
              ORDER BY COUNT(*) DESC, node_id
              LIMIT ?1",
        )
        .map_err(|e| format!("graph_note counts: {e}"))?;
    let rows = stmt
        .query_map(params![limit.clamp(1, 2_000) as i64], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
        })
        .map_err(|e| format!("graph_note counts: {e}"))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| format!("graph_note counts: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> Connection {
        let conn = Connection::open_in_memory().expect("memory db");
        ensure_vanta_tables(&conn).expect("schema");
        conn
    }

    fn draft(node: &str, body: &str, author: &str) -> NewGraphNote {
        NewGraphNote {
            node_id: node.to_string(),
            label: format!("label {node}"),
            file: Some("src/lib.rs".to_string()),
            line: Some(12),
            kind: "risk".to_string(),
            body: body.to_string(),
            author: author.to_string(),
        }
    }

    #[test]
    fn a_note_round_trips_with_its_subject() {
        let conn = memory();
        let note = add_note(
            &conn,
            draft("sym:session_resume", "re-enters the loop", "user"),
        )
        .expect("add");
        assert_eq!(note.node_id, "sym:session_resume");
        assert_eq!(note.author, "user");
        assert_eq!(note.status, "open");
        assert_eq!(note.file.as_deref(), Some("src/lib.rs"));
        assert_eq!(note.line, Some(12));

        let loaded = load_note(&conn, note.id).expect("load").expect("present");
        assert_eq!(loaded.body, "re-enters the loop");
    }

    #[test]
    fn listing_filters_by_node_status_and_file() {
        let conn = memory();
        let first = add_note(&conn, draft("a", "one", "user")).expect("a");
        let second = add_note(&conn, draft("b", "two", "agent")).expect("b");
        set_status(&conn, second.id, "resolved").expect("resolve");

        let all = list_notes(&conn, None, None, None, 50).expect("all");
        assert_eq!(all.len(), 2);
        let open = list_notes(&conn, None, Some("open"), None, 50).expect("open");
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, first.id);
        let node = list_notes(&conn, Some("b"), None, None, 50).expect("node");
        assert_eq!(node.len(), 1);
        assert_eq!(node[0].id, second.id);
        let file = list_notes(&conn, None, None, Some("src"), 50).expect("file");
        assert_eq!(file.len(), 2);
    }

    #[test]
    fn resolving_keeps_the_row_and_its_prose() {
        let conn = memory();
        let note = add_note(&conn, draft("a", "keep me", "agent")).expect("add");
        let resolved = set_status(&conn, note.id, "resolved")
            .expect("resolve")
            .expect("present");
        assert_eq!(resolved.status, "resolved");
        assert_eq!(resolved.body, "keep me");
        let reopened = set_status(&conn, note.id, "open")
            .expect("reopen")
            .expect("present");
        assert_eq!(reopened.status, "open");
        assert!(set_status(&conn, note.id, "maybe").is_err());
    }

    #[test]
    fn open_counts_group_by_node() {
        let conn = memory();
        add_note(&conn, draft("a", "one", "user")).expect("a1");
        add_note(&conn, draft("a", "two", "agent")).expect("a2");
        let done = add_note(&conn, draft("b", "three", "user")).expect("b");
        set_status(&conn, done.id, "resolved").expect("resolve");
        let counts = open_counts(&conn, 50).expect("counts");
        assert_eq!(counts, vec![("a".to_string(), 2)]);
    }

    #[test]
    fn invalid_notes_are_refused_before_they_are_stored() {
        let conn = memory();
        assert!(add_note(&conn, draft("", "body", "user")).is_err());
        assert!(add_note(&conn, draft("a", "   ", "user")).is_err());
        let mut bad_kind = draft("a", "body", "user");
        bad_kind.kind = "epic".to_string();
        assert!(add_note(&conn, bad_kind).is_err());
        let listed = list_notes(&conn, None, None, None, 10).expect("list");
        assert!(listed.is_empty());
    }

    #[test]
    fn deleting_removes_only_that_note() {
        let conn = memory();
        let note = add_note(&conn, draft("a", "remove", "user")).expect("add");
        assert!(delete_note(&conn, note.id).expect("delete"));
        assert!(load_note(&conn, note.id).expect("load").is_none());
        assert!(!delete_note(&conn, note.id).expect("again"));
    }
}
