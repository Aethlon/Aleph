//! Crew-to-Crew collaboration: rooms, messages, group goals and artifacts.
//!
//! State lives in the user-global HARU database and every schema statement is
//! additive (`CREATE TABLE IF NOT EXISTS` / `CREATE INDEX IF NOT EXISTS`). No
//! destructive migrations are performed here.
//!
//! Waking policy: a Crew message only starts another Crew member's run when
//! the caller names an explicit recipient (`to_bot_id` on the command,
//! `wake_recipient_bot_id` on `crew_room_post`) and `wake` is not `false`.
//! Messages without a recipient are stored for the room and never fan out to
//! all members, which avoids wake storms. `@all` is deliberately not a fan-out
//! trigger either; callers must address recipients explicitly.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
pub const MAX_ARTIFACT_BYTES: usize = 512 * 1024;
pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_GOAL_BYTES: usize = 8 * 1024;
pub const MAX_DOD_ITEMS: usize = 50;
pub const MAX_DOD_ITEM_BYTES: usize = 2 * 1024;
pub const MAX_PROVENANCE_BYTES: usize = 4 * 1024;
pub const MAX_LIST_LIMIT: usize = 200;
pub const DEFAULT_MESSAGE_LIMIT: usize = 50;
pub const DEFAULT_ARTIFACT_LIMIT: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CrewRoom {
    pub id: String,
    pub name: String,
    pub topic: Option<String>,
    pub dir: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CrewMessage {
    pub id: String,
    pub room_id: String,
    pub from_bot_id: Option<String>,
    pub from_name: Option<String>,
    pub to_bot_id: Option<String>,
    pub kind: String,
    pub content: String,
    pub artifact_id: Option<String>,
    pub created_at_ms: i64,
    pub read_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CrewMessageResult {
    pub message: CrewMessage,
    pub room_id: String,
    pub wake_requested: bool,
    /// `not_requested`, `started` or `failed`.
    pub status: String,
    pub bot_id: Option<String>,
    pub session_id: Option<String>,
    pub thread_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CrewGroupGoal {
    pub id: String,
    pub room_id: String,
    pub goal: String,
    pub definition_of_done: Vec<String>,
    pub status: String,
    pub created_by: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CrewArtifact {
    pub id: String,
    pub bot_id: Option<String>,
    pub room_id: Option<String>,
    pub thread_id: Option<String>,
    pub title: String,
    pub kind: String,
    pub content: String,
    pub path: Option<String>,
    pub provenance: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

const ROOM_COLUMNS: &str = "id, name, topic, dir, created_at_ms, updated_at_ms";
const MESSAGE_COLUMNS: &str = "id, room_id, from_bot_id, from_name, to_bot_id, kind, \
                               content, artifact_id, created_at_ms, read_at_ms";
const GOAL_COLUMNS: &str = "id, room_id, goal, definition_of_done, status, created_by, \
                            created_at_ms, updated_at_ms";
const ARTIFACT_COLUMNS: &str = "id, bot_id, room_id, thread_id, title, kind, content, \
                                path, provenance, created_at_ms, updated_at_ms";

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_schema(&conn)?;
    Ok(conn)
}

/// Create the Crew collaboration tables and indexes when absent. Purely
/// additive and safe to call on every connection checkout.
pub(crate) fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS crew_rooms (
           id TEXT PRIMARY KEY,
           name TEXT,
           topic TEXT,
           dir TEXT,
           created_at_ms INTEGER,
           updated_at_ms INTEGER
         );
         CREATE TABLE IF NOT EXISTS crew_room_members (
           room_id TEXT,
           bot_id TEXT,
           role TEXT DEFAULT 'member',
           joined_at_ms INTEGER,
           PRIMARY KEY (room_id, bot_id)
         );
         CREATE TABLE IF NOT EXISTS crew_messages (
           id TEXT PRIMARY KEY,
           room_id TEXT,
           from_bot_id TEXT,
           from_name TEXT,
           to_bot_id TEXT,
           kind TEXT,
           content TEXT,
           artifact_id TEXT,
           created_at_ms INTEGER,
           read_at_ms INTEGER
         );
         CREATE TABLE IF NOT EXISTS crew_group_goals (
           id TEXT PRIMARY KEY,
           room_id TEXT,
           goal TEXT,
           definition_of_done TEXT,
           status TEXT,
           created_by TEXT,
           created_at_ms INTEGER,
           updated_at_ms INTEGER
         );
         CREATE TABLE IF NOT EXISTS crew_artifacts (
           id TEXT PRIMARY KEY,
           bot_id TEXT,
           room_id TEXT,
           thread_id TEXT,
           title TEXT,
           kind TEXT,
           content TEXT,
           path TEXT,
           provenance TEXT,
           created_at_ms INTEGER,
           updated_at_ms INTEGER
         );
         CREATE INDEX IF NOT EXISTS idx_crew_rooms_dir
           ON crew_rooms(dir, updated_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_crew_room_members_bot
           ON crew_room_members(bot_id);
         CREATE INDEX IF NOT EXISTS idx_crew_messages_room
           ON crew_messages(room_id, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_crew_group_goals_room
           ON crew_group_goals(room_id, updated_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_crew_artifacts_bot
           ON crew_artifacts(bot_id, created_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_crew_artifacts_room
           ON crew_artifacts(room_id, created_at_ms DESC);",
    )
    .map_err(|e| e.to_string())
}

fn row_to_room(row: &Row<'_>) -> rusqlite::Result<CrewRoom> {
    Ok(CrewRoom {
        id: row.get(0)?,
        name: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
        topic: row.get(2)?,
        dir: row.get(3)?,
        created_at_ms: row.get::<_, Option<i64>>(4)?.unwrap_or(0),
        updated_at_ms: row.get::<_, Option<i64>>(5)?.unwrap_or(0),
    })
}

fn row_to_message(row: &Row<'_>) -> rusqlite::Result<CrewMessage> {
    Ok(CrewMessage {
        id: row.get(0)?,
        room_id: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
        from_bot_id: row.get(2)?,
        from_name: row.get(3)?,
        to_bot_id: row.get(4)?,
        kind: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
        content: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
        artifact_id: row.get(7)?,
        created_at_ms: row.get::<_, Option<i64>>(8)?.unwrap_or(0),
        read_at_ms: row.get(9)?,
    })
}

fn row_to_goal(row: &Row<'_>) -> rusqlite::Result<CrewGroupGoal> {
    let dod_raw: Option<String> = row.get(3)?;
    let definition_of_done = dod_raw
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
        .unwrap_or_default();
    Ok(CrewGroupGoal {
        id: row.get(0)?,
        room_id: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
        goal: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
        definition_of_done,
        status: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        created_by: row.get(5)?,
        created_at_ms: row.get::<_, Option<i64>>(6)?.unwrap_or(0),
        updated_at_ms: row.get::<_, Option<i64>>(7)?.unwrap_or(0),
    })
}

fn row_to_artifact(row: &Row<'_>) -> rusqlite::Result<CrewArtifact> {
    Ok(CrewArtifact {
        id: row.get(0)?,
        bot_id: row.get(1)?,
        room_id: row.get(2)?,
        thread_id: row.get(3)?,
        title: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        kind: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
        content: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
        path: row.get(7)?,
        provenance: row.get(8)?,
        created_at_ms: row.get::<_, Option<i64>>(9)?.unwrap_or(0),
        updated_at_ms: row.get::<_, Option<i64>>(10)?.unwrap_or(0),
    })
}

fn clean_optional(raw: Option<String>) -> Option<String> {
    raw.map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn clean_required_text(value: &str, label: &str, max_bytes: usize) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} is required."));
    }
    if trimmed.len() > max_bytes {
        return Err(format!(
            "{label} is too long ({} bytes; max {} bytes).",
            trimmed.len(),
            max_bytes
        ));
    }
    Ok(trimmed.to_string())
}

fn validate_content(value: &str, label: &str, max_bytes: usize) -> Result<String, String> {
    if value.trim().is_empty() {
        return Err(format!("{label} is required."));
    }
    if value.len() > max_bytes {
        return Err(format!(
            "{label} is too long ({} bytes; max {} bytes).",
            value.len(),
            max_bytes
        ));
    }
    Ok(value.to_string())
}

fn clamp_limit(limit: Option<usize>, default: usize) -> usize {
    limit.unwrap_or(default).clamp(1, MAX_LIST_LIMIT)
}

fn sanitize_token(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
        if out.len() >= 96 {
            break;
        }
    }
    if out.is_empty() {
        "unknown".to_string()
    } else {
        out
    }
}

fn normalize_member_ids(member_bot_ids: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for raw in member_bot_ids {
        let id = raw.trim();
        if id.is_empty() {
            continue;
        }
        if id.chars().count() > 200 {
            return Err("A member bot id can be at most 200 characters.".to_string());
        }
        if !out.iter().any(|existing: &String| existing == id) {
            out.push(id.to_string());
        }
    }
    if out.len() > 64 {
        return Err("A room can have at most 64 initial members.".to_string());
    }
    Ok(out)
}

// -- Rooms -------------------------------------------------------------------

pub(crate) fn get_room_conn(conn: &Connection, id: &str) -> Result<Option<CrewRoom>, String> {
    let room = conn
        .query_row(
            &format!("SELECT {ROOM_COLUMNS} FROM crew_rooms WHERE id = ?1"),
            params![id],
            row_to_room,
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(room.map(|mut room| {
        if let Some(name) =
            crate::agent::crew_rooms::display_direct_room_name_conn(conn, &room.name)
        {
            room.name = name;
        }
        room
    }))
}

fn get_room_by_name_conn(conn: &Connection, name: &str) -> Result<Option<CrewRoom>, String> {
    conn.query_row(
        &format!(
            "SELECT {ROOM_COLUMNS} FROM crew_rooms \
             WHERE name = ?1 ORDER BY created_at_ms ASC, rowid ASC LIMIT 1"
        ),
        params![name],
        row_to_room,
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub(crate) fn create_room_conn(
    conn: &Connection,
    name: &str,
    topic: Option<&str>,
    dir: Option<&str>,
    members: &[String],
    now: i64,
) -> Result<CrewRoom, String> {
    let name = clean_required_text(name, "Room name", 160)?;
    let topic = clean_optional(topic.map(str::to_string));
    let dir = clean_optional(dir.map(str::to_string));
    let members = normalize_member_ids(members)?;
    let room = CrewRoom {
        id: format!("room-{}", uuid::Uuid::new_v4()),
        name,
        topic,
        dir,
        created_at_ms: now,
        updated_at_ms: now,
    };
    conn.execute(
        "INSERT INTO crew_rooms (id, name, topic, dir, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            &room.id,
            &room.name,
            &room.topic,
            &room.dir,
            room.created_at_ms,
            room.updated_at_ms,
        ],
    )
    .map_err(|e| e.to_string())?;
    for bot_id in members {
        conn.execute(
            "INSERT OR IGNORE INTO crew_room_members (room_id, bot_id, role, joined_at_ms)
             VALUES (?1, ?2, 'member', ?3)",
            params![&room.id, &bot_id, now],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(room)
}

pub(crate) fn list_rooms_conn(
    conn: &Connection,
    dir: Option<&str>,
    limit: usize,
) -> Result<Vec<CrewRoom>, String> {
    let dir = dir.map(str::trim).filter(|value| !value.is_empty());
    let limit = limit.clamp(1, MAX_LIST_LIMIT) as i64;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {ROOM_COLUMNS} FROM crew_rooms \
             WHERE (?1 IS NULL OR dir = ?1) \
             ORDER BY updated_at_ms DESC, created_at_ms DESC, rowid DESC LIMIT ?2"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![dir, limit], row_to_room)
        .map_err(|e| e.to_string())?;
    let rooms = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    Ok(rooms
        .into_iter()
        .map(|mut room| {
            if let Some(name) =
                crate::agent::crew_rooms::display_direct_room_name_conn(conn, &room.name)
            {
                room.name = name;
            }
            room
        })
        .collect())
}

pub(crate) fn list_room_members_conn(
    conn: &Connection,
    room_id: &str,
) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT bot_id FROM crew_room_members \
             WHERE room_id = ?1 ORDER BY joined_at_ms ASC, bot_id ASC LIMIT 100",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![room_id], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

pub(crate) fn add_room_member_conn(
    conn: &Connection,
    room_id: &str,
    bot_id: &str,
    now: i64,
) -> Result<bool, String> {
    if get_room_conn(conn, room_id)?.is_none() {
        return Err(format!("Room '{room_id}' not found."));
    }
    let bot_id = clean_required_text(bot_id, "bot_id", 200)?;
    let changed = conn
        .execute(
            "INSERT OR IGNORE INTO crew_room_members (room_id, bot_id, role, joined_at_ms)
             VALUES (?1, ?2, 'member', ?3)",
            params![room_id, &bot_id, now],
        )
        .map_err(|e| e.to_string())?;
    if changed > 0 {
        conn.execute(
            "UPDATE crew_rooms SET updated_at_ms = ?1 WHERE id = ?2",
            params![now, room_id],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(changed > 0)
}

/// Create or reuse the canonical direct-message room for a pair of members.
pub(crate) fn ensure_direct_room_conn(
    conn: &Connection,
    from_bot_id: Option<&str>,
    to_bot_id: &str,
    now: i64,
) -> Result<CrewRoom, String> {
    let to = clean_required_text(to_bot_id, "to_bot_id", 200)?;
    let from = clean_optional(from_bot_id.map(str::to_string));
    let left = sanitize_token(from.as_deref().unwrap_or("user"));
    let right = sanitize_token(&to);
    let (a, b) = if left <= right {
        (left, right)
    } else {
        (right, left)
    };
    let name = format!("direct:{a}:{b}");
    if let Some(room) = get_room_by_name_conn(conn, &name)? {
        if let Some(from_id) = from.as_deref() {
            let _ = add_room_member_conn(conn, &room.id, from_id, now);
        }
        let _ = add_room_member_conn(conn, &room.id, &to, now);
        return get_room_conn(conn, &room.id)?.ok_or_else(|| "Direct room vanished.".to_string());
    }
    let mut members = Vec::new();
    if let Some(from_id) = from.as_deref() {
        members.push(from_id.to_string());
    }
    if !members.iter().any(|id| id == &to) {
        members.push(to);
    }
    let room = CrewRoom {
        id: format!("room-{}", uuid::Uuid::new_v4()),
        name,
        topic: Some("Direct messages".to_string()),
        dir: None,
        created_at_ms: now,
        updated_at_ms: now,
    };
    conn.execute(
        "INSERT INTO crew_rooms (id, name, topic, dir, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            &room.id,
            &room.name,
            &room.topic,
            &room.dir,
            room.created_at_ms,
            room.updated_at_ms,
        ],
    )
    .map_err(|e| e.to_string())?;
    for bot_id in &members {
        conn.execute(
            "INSERT OR IGNORE INTO crew_room_members (room_id, bot_id, role, joined_at_ms)
             VALUES (?1, ?2, 'member', ?3)",
            params![&room.id, bot_id, now],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(room)
}

// -- Messages ----------------------------------------------------------------

fn resolve_bot_name_conn(conn: &Connection, bot_id: &str) -> Option<String> {
    conn.query_row(
        "SELECT name FROM haru_bots WHERE id = ?1 LIMIT 1",
        params![bot_id],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .map(|name| name.trim().to_string())
    .filter(|name| !name.is_empty())
}

pub(crate) fn insert_message_conn(
    conn: &Connection,
    room_id: &str,
    from_bot_id: Option<&str>,
    from_name: Option<&str>,
    to_bot_id: Option<&str>,
    kind: &str,
    content: &str,
    now: i64,
) -> Result<CrewMessage, String> {
    let content = validate_content(content, "Message content", MAX_MESSAGE_BYTES)?;
    let from_bot_id = clean_optional(from_bot_id.map(str::to_string));
    let to_bot_id = clean_optional(to_bot_id.map(str::to_string));
    let from_name = clean_optional(from_name.map(str::to_string)).or_else(|| {
        from_bot_id
            .as_deref()
            .map(|id| resolve_bot_name_conn(conn, id).unwrap_or_else(|| id.to_string()))
    });
    let message = CrewMessage {
        id: format!("msg-{}", uuid::Uuid::new_v4()),
        room_id: room_id.to_string(),
        from_bot_id,
        from_name: from_name.or_else(|| Some("user".to_string())),
        to_bot_id,
        kind: if kind.trim().is_empty() {
            "message".to_string()
        } else {
            kind.trim().to_string()
        },
        content,
        artifact_id: None,
        created_at_ms: now,
        read_at_ms: None,
    };
    conn.execute(
        "INSERT INTO crew_messages
           (id, room_id, from_bot_id, from_name, to_bot_id, kind, content,
            artifact_id, created_at_ms, read_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            &message.id,
            &message.room_id,
            &message.from_bot_id,
            &message.from_name,
            &message.to_bot_id,
            &message.kind,
            &message.content,
            &message.artifact_id,
            message.created_at_ms,
            message.read_at_ms,
        ],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "UPDATE crew_rooms SET updated_at_ms = ?1 WHERE id = ?2",
        params![now, room_id],
    )
    .map_err(|e| e.to_string())?;
    // Mirror into the Rooms transcript (`crew_room_events`) under the same id
    // so replies posted with `crew_room_post` are visible in the Rooms
    // workspace. Best-effort: a mirror failure never fails the message.
    let _ = crate::agent::crew_rooms::mirror_room_message_conn(
        conn,
        &message.id,
        &message.room_id,
        message.from_bot_id.as_deref(),
        &message.content,
        Some(serde_json::json!({
            "from": message.from_name.as_deref().unwrap_or("user"),
            "to_bot_id": message.to_bot_id,
            "legacy_kind": message.kind,
        })),
        message.created_at_ms,
    );
    Ok(message)
}

pub(crate) fn list_room_messages_conn(
    conn: &Connection,
    room_id: &str,
    limit: usize,
) -> Result<Vec<CrewMessage>, String> {
    let limit = limit.clamp(1, MAX_LIST_LIMIT) as i64;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM crew_messages \
             WHERE room_id = ?1 \
             ORDER BY created_at_ms DESC, rowid DESC LIMIT ?2"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![room_id, limit], row_to_message)
        .map_err(|e| e.to_string())?;
    let mut messages = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    // Return the newest `limit` messages in chronological order.
    messages.reverse();
    Ok(messages)
}

fn count_room_messages_conn(conn: &Connection, room_id: &str) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM crew_messages WHERE room_id = ?1",
        params![room_id],
        |row| row.get::<_, i64>(0),
    )
    .map_err(|e| e.to_string())
}

// -- Artifacts ---------------------------------------------------------------

pub(crate) fn artifact_extension(kind: &str) -> &'static str {
    match kind.trim().to_ascii_lowercase().as_str() {
        "md" | "markdown" => "md",
        "html" | "htm" => "html",
        "json" => "json",
        "txt" | "text" => "txt",
        _ => "txt",
    }
}

pub(crate) fn sanitize_artifact_filename(id: &str, kind: &str) -> String {
    let mut stem = String::new();
    for ch in id.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            stem.push(ch);
        } else {
            stem.push('_');
        }
        if stem.len() >= 96 {
            break;
        }
    }
    let stem = stem.trim_matches('_');
    let stem = if stem.is_empty() { "artifact" } else { stem };
    format!("{stem}.{}", artifact_extension(kind))
}

/// Best-effort artifact file write under `<bot.dir>/.haru/crew-artifacts/`.
/// Uses `create_new` so an existing file is never overwritten.
pub(crate) fn write_artifact_file(
    dir: &str,
    id: &str,
    kind: &str,
    content: &str,
) -> Result<PathBuf, String> {
    let folder = Path::new(dir).join(".haru").join("crew-artifacts");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let filename = sanitize_artifact_filename(id, kind);
    let path = folder.join(filename);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    use std::io::Write;
    file.write_all(content.as_bytes())
        .map_err(|e| e.to_string())?;
    Ok(path)
}

pub(crate) fn insert_artifact_conn(
    conn: &Connection,
    artifact: &CrewArtifact,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO crew_artifacts
           (id, bot_id, room_id, thread_id, title, kind, content, path,
            provenance, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            &artifact.id,
            &artifact.bot_id,
            &artifact.room_id,
            &artifact.thread_id,
            &artifact.title,
            &artifact.kind,
            &artifact.content,
            &artifact.path,
            &artifact.provenance,
            artifact.created_at_ms,
            artifact.updated_at_ms,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn list_artifacts_conn(
    conn: &Connection,
    bot_id: Option<&str>,
    room_id: Option<&str>,
    limit: usize,
) -> Result<Vec<CrewArtifact>, String> {
    let bot_id = bot_id.map(str::trim).filter(|value| !value.is_empty());
    let room_id = room_id.map(str::trim).filter(|value| !value.is_empty());
    let limit = limit.clamp(1, MAX_LIST_LIMIT) as i64;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {ARTIFACT_COLUMNS} FROM crew_artifacts \
             WHERE (?1 IS NULL OR bot_id = ?1) AND (?2 IS NULL OR room_id = ?2) \
             ORDER BY created_at_ms DESC, rowid DESC LIMIT ?3"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![bot_id, room_id, limit], row_to_artifact)
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

// -- Group goals -------------------------------------------------------------

pub(crate) fn create_goal_conn(
    conn: &Connection,
    room_id: &str,
    goal: &str,
    definition_of_done: &[String],
    created_by: Option<&str>,
    now: i64,
) -> Result<CrewGroupGoal, String> {
    let room_id = clean_required_text(room_id, "room_id", 200)?;
    if get_room_conn(conn, &room_id)?.is_none() {
        return Err(format!("Room '{room_id}' not found."));
    }
    let goal = clean_required_text(goal, "Goal", MAX_GOAL_BYTES)?;
    let mut dod = Vec::new();
    for item in definition_of_done {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        if item.len() > MAX_DOD_ITEM_BYTES {
            return Err(format!(
                "Each definition_of_done item must be at most {MAX_DOD_ITEM_BYTES} bytes."
            ));
        }
        dod.push(item.to_string());
        if dod.len() > MAX_DOD_ITEMS {
            return Err(format!(
                "definition_of_done can contain at most {MAX_DOD_ITEMS} items."
            ));
        }
    }
    let created_by = clean_optional(created_by.map(str::to_string));
    let goal_row = CrewGroupGoal {
        id: format!("goal-{}", uuid::Uuid::new_v4()),
        room_id,
        goal,
        definition_of_done: dod,
        status: "open".to_string(),
        created_by,
        created_at_ms: now,
        updated_at_ms: now,
    };
    let dod_json = serde_json::to_string(&goal_row.definition_of_done)
        .map_err(|e| format!("Could not encode definition_of_done: {e}"))?;
    conn.execute(
        "INSERT INTO crew_group_goals
           (id, room_id, goal, definition_of_done, status, created_by,
            created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            &goal_row.id,
            &goal_row.room_id,
            &goal_row.goal,
            &dod_json,
            &goal_row.status,
            &goal_row.created_by,
            goal_row.created_at_ms,
            goal_row.updated_at_ms,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(goal_row)
}

pub(crate) fn list_goals_conn(
    conn: &Connection,
    room_id: Option<&str>,
) -> Result<Vec<CrewGroupGoal>, String> {
    let room_id = room_id.map(str::trim).filter(|value| !value.is_empty());
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {GOAL_COLUMNS} FROM crew_group_goals \
             WHERE (?1 IS NULL OR room_id = ?1) \
             ORDER BY updated_at_ms DESC, created_at_ms DESC, rowid DESC LIMIT ?2"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![room_id, MAX_LIST_LIMIT as i64], row_to_goal)
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
}

pub(crate) fn get_goal_conn(conn: &Connection, id: &str) -> Result<Option<CrewGroupGoal>, String> {
    conn.query_row(
        &format!("SELECT {GOAL_COLUMNS} FROM crew_group_goals WHERE id = ?1"),
        params![id],
        row_to_goal,
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub(crate) fn update_goal_status_conn(
    conn: &Connection,
    id: &str,
    status: &str,
    now: i64,
) -> Result<CrewGroupGoal, String> {
    let status = clean_required_text(status, "status", 32)?.to_ascii_lowercase();
    let status = status.replace(' ', "_");
    let changed = conn
        .execute(
            "UPDATE crew_group_goals SET status = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![&status, now, id],
        )
        .map_err(|e| e.to_string())?;
    if changed == 0 {
        return Err(format!("Crew group goal '{id}' not found."));
    }
    get_goal_conn(conn, id)?.ok_or_else(|| format!("Crew group goal '{id}' not found."))
}

// -- Tauri commands ----------------------------------------------------------

#[tauri::command]
pub fn crew_room_create(
    app_handle: AppHandle,
    name: String,
    topic: Option<String>,
    dir: Option<String>,
    member_bot_ids: Vec<String>,
) -> Result<CrewRoom, String> {
    let conn = db_conn(&app_handle)?;
    create_room_conn(
        &conn,
        &name,
        topic.as_deref(),
        dir.as_deref(),
        &member_bot_ids,
        now_ms(),
    )
}

#[tauri::command]
pub fn crew_room_list(app_handle: AppHandle, dir: Option<String>) -> Result<Vec<CrewRoom>, String> {
    let conn = db_conn(&app_handle)?;
    list_rooms_conn(&conn, dir.as_deref(), MAX_LIST_LIMIT)
}

#[tauri::command]
pub fn crew_room_add_member(
    app_handle: AppHandle,
    room_id: String,
    bot_id: String,
) -> Result<bool, String> {
    let conn = db_conn(&app_handle)?;
    add_room_member_conn(&conn, &room_id, &bot_id, now_ms())
}

#[tauri::command]
pub fn crew_room_messages(
    app_handle: AppHandle,
    room_id: String,
    limit: Option<usize>,
) -> Result<Vec<CrewMessage>, String> {
    let conn = db_conn(&app_handle)?;
    if get_room_conn(&conn, &room_id)?.is_none() {
        return Err(format!("Room '{room_id}' not found."));
    }
    list_room_messages_conn(&conn, &room_id, clamp_limit(limit, DEFAULT_MESSAGE_LIMIT))
}

const BOT_WAKE_BURST: usize = 16;
const BOT_WAKE_WINDOW_MS: i64 = 60_000;

/// Rolling-window guard for bot-initiated room wakes. Two members that keep
/// mentioning each other cannot spin into an unbounded run loop; the messages
/// are still stored, only the automatic wake is skipped.
fn allow_room_wake(room_id: &str) -> bool {
    use std::sync::{Mutex, OnceLock};
    static WAKES: OnceLock<Mutex<std::collections::HashMap<String, Vec<i64>>>> = OnceLock::new();
    let map = WAKES.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    let Ok(mut guard) = map.lock() else {
        return true;
    };
    let now = now_ms();
    let stamps = guard.entry(room_id.to_string()).or_default();
    stamps.retain(|stamp| now - *stamp < BOT_WAKE_WINDOW_MS);
    if stamps.len() >= BOT_WAKE_BURST {
        return false;
    }
    stamps.push(now);
    true
}

#[tauri::command]
pub async fn crew_message_send(
    app_handle: AppHandle,
    room_id: Option<String>,
    from_bot_id: Option<String>,
    to_bot_id: Option<String>,
    content: String,
    wake: Option<bool>,
) -> Result<CrewMessageResult, String> {
    let content = validate_content(&content, "Message content", MAX_MESSAGE_BYTES)?;
    let room_id_input = clean_optional(room_id);
    let from_input = clean_optional(from_bot_id);
    let to_input = clean_optional(to_bot_id);
    let explicit_wake = wake != Some(false);

    let mut from_id = from_input.clone();
    let mut from_name = from_input.as_deref().map(|id| id.to_string());
    if let Some(from_ref) = from_input.as_deref() {
        if let Ok(bot) = crate::agent::bots::find_bot(&app_handle, from_ref) {
            from_id = Some(bot.id.clone());
            from_name = Some(bot.name.clone());
        }
    }

    let mut recipient_id = to_input.clone();
    if let Some(to_ref) = to_input.as_deref() {
        match crate::agent::bots::find_bot(&app_handle, to_ref) {
            Ok(bot) => {
                recipient_id = Some(bot.id.clone());
            }
            Err(error) => {
                // Waking a recipient that does not exist is a hard error before
                // the message is stored. Without wake, a room message may still
                // address a raw id (for example a test fixture or future member).
                if explicit_wake {
                    return Err(error);
                }
            }
        }
    }

    if room_id_input.is_none() && recipient_id.is_none() {
        return Err("Either room_id or to_bot_id is required.".to_string());
    }

    let (message, room, mut wake_targets) = {
        let conn = db_conn(&app_handle)?;
        let now = now_ms();
        let room = match room_id_input.as_deref() {
            Some(id) => {
                get_room_conn(&conn, id)?.ok_or_else(|| format!("Room '{id}' not found."))?
            }
            None => {
                let to = recipient_id
                    .as_deref()
                    .ok_or_else(|| "Either room_id or to_bot_id is required.".to_string())?;
                ensure_direct_room_conn(&conn, from_id.as_deref(), to, now)?
            }
        };
        if let Some(to) = recipient_id.as_deref() {
            let _ = add_room_member_conn(&conn, &room.id, to, now);
        }
        let kind = if room_id_input.is_none() {
            "direct"
        } else {
            "message"
        };
        let message = insert_message_conn(
            &conn,
            &room.id,
            from_id.as_deref(),
            from_name.as_deref(),
            recipient_id.as_deref(),
            kind,
            &content,
            now,
        )?;
        // Wake targets: an explicit recipient, or — for a message posted by a
        // Crew member with no explicit recipient — every teammate it @mentions.
        // The latter is how members talk to each other inside a shared room.
        let mut targets: Vec<String> = Vec::new();
        if explicit_wake {
            if let Some(target) = recipient_id.clone() {
                targets.push(target);
            } else if from_id.is_some() {
                targets = crate::agent::crew_rooms::room_mention_targets_conn(
                    &conn,
                    &room.id,
                    &content,
                    from_id.as_deref(),
                )
                .unwrap_or_default();
            }
        }
        // Tell open Rooms views (and the rail) that the transcript changed.
        if let Ok(Some(hydrated)) = crate::agent::crew_rooms::get_room_conn(&conn, &room.id) {
            crate::agent::crew_rooms::publish_room_updated(&hydrated);
        }
        (message, room, targets)
    };

    let mut wake_requested = !wake_targets.is_empty();
    let mut throttle_note: Option<String> = None;
    if from_id.is_some() && wake_requested && !allow_room_wake(&room.id) {
        wake_targets.clear();
        wake_requested = false;
        throttle_note = Some("Wake skipped: too many room wakes in the last minute.".to_string());
    }

    let mut result = CrewMessageResult {
        message: message.clone(),
        room_id: room.id.clone(),
        wake_requested,
        status: if wake_requested {
            "pending".to_string()
        } else {
            "not_requested".to_string()
        },
        bot_id: recipient_id.clone(),
        session_id: None,
        thread_id: None,
        error: throttle_note,
    };

    if wake_requested {
        let sender_label = from_name
            .clone()
            .or_else(|| from_id.clone())
            .unwrap_or_else(|| "user".to_string());
        let mut started_any = false;
        let mut last_error: Option<String> = None;
        for target in wake_targets {
            match crate::agent::crew_rooms::wake_room_member(
                &app_handle,
                &room.id,
                &target,
                &sender_label,
                &message.content,
                &message.id,
                message.created_at_ms,
            )
            .await
            {
                Ok(run) => {
                    if !started_any {
                        result.bot_id = Some(run.bot_id);
                        result.session_id = Some(run.session_id);
                        result.thread_id = Some(run.thread_id);
                    }
                    started_any = true;
                }
                Err(error) => {
                    last_error = Some(error);
                }
            }
        }
        if started_any {
            result.status = "started".to_string();
        } else {
            result.status = "failed".to_string();
            result.error = last_error;
            if result.bot_id.is_none() {
                result.bot_id = recipient_id;
            }
        }
    }

    Ok(result)
}

#[tauri::command]
pub fn crew_artifact_create(
    app_handle: AppHandle,
    bot_id: Option<String>,
    room_id: Option<String>,
    title: String,
    kind: String,
    content: String,
    provenance: Option<String>,
) -> Result<CrewArtifact, String> {
    let title = clean_required_text(&title, "Artifact title", MAX_TITLE_CHARS)?;
    let kind_raw = kind.trim().to_ascii_lowercase();
    let kind = if kind_raw.is_empty() {
        "md".to_string()
    } else {
        clean_required_text(&kind_raw, "Artifact kind", 32)?
    };
    let content = validate_content(&content, "Artifact content", MAX_ARTIFACT_BYTES)?;
    let provenance = match clean_optional(provenance) {
        Some(value) if value.len() > MAX_PROVENANCE_BYTES => {
            return Err(format!(
                "Artifact provenance is too long ({} bytes; max {} bytes).",
                value.len(),
                MAX_PROVENANCE_BYTES
            ))
        }
        other => other,
    };
    let room_id = clean_optional(room_id);
    let bot_input = clean_optional(bot_id);

    let conn = db_conn(&app_handle)?;
    if let Some(room_id) = room_id.as_deref() {
        if get_room_conn(&conn, room_id)?.is_none() {
            return Err(format!("Room '{room_id}' not found."));
        }
    }

    let mut resolved_bot_id = bot_input.clone();
    let mut bot_dir: Option<String> = None;
    let mut bot_thread_id: Option<String> = None;
    if let Some(bot_ref) = bot_input.as_deref() {
        if let Ok(bot) = crate::agent::bots::find_bot(&app_handle, bot_ref) {
            resolved_bot_id = Some(bot.id.clone());
            bot_dir = Some(bot.dir.clone());
            bot_thread_id = bot.thread_id.clone();
        }
    }

    let now = now_ms();
    let mut artifact = CrewArtifact {
        id: format!("art-{}", uuid::Uuid::new_v4()),
        bot_id: resolved_bot_id,
        room_id,
        thread_id: bot_thread_id,
        title,
        kind,
        content,
        path: None,
        provenance,
        created_at_ms: now,
        updated_at_ms: now,
    };
    insert_artifact_conn(&conn, &artifact)?;

    if let Some(dir) = bot_dir.as_deref() {
        if let Ok(path) = write_artifact_file(dir, &artifact.id, &artifact.kind, &artifact.content)
        {
            let path_string = path.to_string_lossy().to_string();
            let updated = conn
                .execute(
                    "UPDATE crew_artifacts SET path = ?1, updated_at_ms = ?2 WHERE id = ?3",
                    params![&path_string, now, &artifact.id],
                )
                .map_err(|e| e.to_string())?;
            if updated > 0 {
                artifact.path = Some(path_string);
            }
        }
        // A failed write leaves the durable DB artifact with path = None.
    }

    Ok(artifact)
}

#[tauri::command]
pub fn crew_artifact_list(
    app_handle: AppHandle,
    bot_id: Option<String>,
    room_id: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<CrewArtifact>, String> {
    let conn = db_conn(&app_handle)?;
    list_artifacts_conn(
        &conn,
        bot_id.as_deref(),
        room_id.as_deref(),
        clamp_limit(limit, DEFAULT_ARTIFACT_LIMIT),
    )
}

#[tauri::command]
pub fn crew_group_goal_create(
    app_handle: AppHandle,
    room_id: String,
    goal: String,
    definition_of_done: Vec<String>,
    created_by: Option<String>,
) -> Result<CrewGroupGoal, String> {
    let conn = db_conn(&app_handle)?;
    create_goal_conn(
        &conn,
        &room_id,
        &goal,
        &definition_of_done,
        created_by.as_deref(),
        now_ms(),
    )
}

#[tauri::command]
pub fn crew_group_goal_list(
    app_handle: AppHandle,
    room_id: Option<String>,
) -> Result<Vec<CrewGroupGoal>, String> {
    let conn = db_conn(&app_handle)?;
    list_goals_conn(&conn, room_id.as_deref())
}

#[tauri::command]
pub fn crew_group_goal_update_status(
    app_handle: AppHandle,
    id: String,
    status: String,
) -> Result<CrewGroupGoal, String> {
    let conn = db_conn(&app_handle)?;
    update_goal_status_conn(&conn, &id, &status, now_ms())
}

// -- Model tools -------------------------------------------------------------

pub(crate) fn is_collab_tool(name: &str) -> bool {
    matches!(
        name,
        "crew_room_create"
            | "crew_room_read"
            | "crew_room_close"
            | "crew_room_list"
            | "crew_room_post"
            | "crew_message_send"
            | "crew_artifact_create"
            | "crew_artifact_list"
            | "crew_group_goal_create"
            | "crew_group_goal_list"
    )
}

fn arg_string(
    args: &Value,
    keys: &[&str],
    required: bool,
    label: &str,
) -> Result<Option<String>, String> {
    for key in keys {
        match args.get(*key) {
            None | Some(Value::Null) => continue,
            Some(Value::String(value)) => {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    if required {
                        return Err(format!("'{key}' must not be empty."));
                    }
                    return Ok(None);
                }
                return Ok(Some(trimmed.to_string()));
            }
            Some(_) => return Err(format!("'{key}' must be a string.")),
        }
    }
    if required {
        Err(format!("'{label}' is required."))
    } else {
        Ok(None)
    }
}

fn arg_bool(args: &Value, keys: &[&str]) -> Result<Option<bool>, String> {
    for key in keys {
        match args.get(*key) {
            None | Some(Value::Null) => continue,
            Some(Value::Bool(value)) => return Ok(Some(*value)),
            Some(_) => return Err(format!("'{key}' must be a boolean.")),
        }
    }
    Ok(None)
}

fn arg_usize(args: &Value, key: &str) -> Result<Option<usize>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => {
            let value = number
                .as_u64()
                .ok_or_else(|| format!("'{key}' must be a positive integer."))?;
            if value == 0 {
                return Err(format!("'{key}' must be a positive integer."));
            }
            Ok(Some(value.min(MAX_LIST_LIMIT as u64) as usize))
        }
        Some(_) => Err(format!("'{key}' must be a positive integer.")),
    }
}

fn arg_string_list(args: &Value, key: &str) -> Result<Vec<String>, String> {
    match args.get(key) {
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for item in items {
                match item {
                    Value::String(value) => out.push(value.clone()),
                    _ => return Err(format!("'{key}' must be an array of strings.")),
                }
            }
            Ok(out)
        }
        Some(Value::String(value)) => Ok(value
            .split('\n')
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect()),
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(_) => Err(format!("'{key}' must be an array of strings.")),
    }
}

fn infer_bot_for_session(app: &AppHandle, session_id: Option<&str>) -> Option<String> {
    let session_id = session_id?.trim();
    if session_id.is_empty() {
        return None;
    }
    let from_db = crate::db::get_global_db_connection(app)
        .ok()
        .and_then(|conn| {
            conn.query_row(
                "SELECT bot_id FROM haru_crew_tasks \
                 WHERE session_id = ?1 ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
                params![session_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
        });
    // The registered Crew identity is the in-memory record of the same run:
    // a tool call that cannot see the task row (or runs in code mode without
    // one) still posts as its bot instead of as the user.
    from_db.or_else(|| {
        crate::agent::bots::crew_session_context(session_id).map(|context| context.bot_id)
    })
}

fn truncate_for_summary(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_string();
    }
    let mut out: String = value.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// Working directory of the current tool-calling session, used as the default
/// workspace when the model creates a Crew room without naming one.
fn infer_dir_for_session(session_id: Option<&str>) -> Option<String> {
    let session_id = session_id?.trim();
    if session_id.is_empty() {
        return None;
    }
    if let Some(context) = crate::agent::bots::crew_session_context(session_id) {
        let dir = context.dir.trim().to_string();
        if !dir.is_empty() {
            return Some(dir);
        }
    }
    crate::agent::harness::session_dir_snapshot(session_id)
}

fn room_summaries(app: &AppHandle, dir: Option<&str>, limit: usize) -> Result<Vec<Value>, String> {
    let conn = db_conn(app)?;
    let rooms = list_rooms_conn(&conn, dir, limit)?;
    let mut summaries = Vec::with_capacity(rooms.len());
    for room in rooms {
        let members = list_room_members_conn(&conn, &room.id)?;
        let message_count = count_room_messages_conn(&conn, &room.id)?;
        let recent = list_room_messages_conn(&conn, &room.id, 5)?;
        let recent_json: Vec<Value> = recent
            .into_iter()
            .map(|message| {
                serde_json::json!({
                    "id": message.id,
                    "from_bot_id": message.from_bot_id,
                    "from_name": message.from_name,
                    "to_bot_id": message.to_bot_id,
                    "kind": message.kind,
                    "content": truncate_for_summary(&message.content, 240),
                    "created_at_ms": message.created_at_ms,
                })
            })
            .collect();
        let recent_events: Vec<Value> =
            crate::agent::crew_rooms::room_events_conn(&conn, &room.id, Some(12))
                .unwrap_or_default()
                .into_iter()
                .filter(|event| event.kind == "message")
                .map(|event| {
                    serde_json::json!({
                        "id": event.id,
                        "bot_id": event.bot_id,
                        "message": truncate_for_summary(&event.message, 400),
                        "created_at_ms": event.created_at_ms,
                    })
                })
                .collect();
        summaries.push(serde_json::json!({
            "room": room,
            "members": members,
            "message_count": message_count,
            "recent_messages": recent_json,
            "recent_events": recent_events,
        }));
    }
    Ok(summaries)
}

/// Execute one Crew collaboration tool call for the model. Returns JSON only.
pub(crate) async fn execute_collab_tool(
    app: &AppHandle,
    name: &str,
    args: &Value,
    session_id: Option<&str>,
) -> Result<String, String> {
    let inferred_from = || infer_bot_for_session(app, session_id);
    match name {
        "crew_room_create" => {
            let name = arg_string(args, &["name", "title"], true, "name")?
                .ok_or_else(|| "'name' is required.".to_string())?;
            let objective = arg_string(
                args,
                &["objective", "goal", "task", "brief"],
                true,
                "objective",
            )?
            .ok_or_else(|| "'objective' is required.".to_string())?;
            let kind = arg_string(args, &["kind"], false, "kind")?;
            let workspace_dir = arg_string(
                args,
                &["workspace_dir", "workspaceDir", "dir", "workspace"],
                false,
                "workspace_dir",
            )?
            .or_else(|| infer_dir_for_session(session_id))
            .ok_or_else(|| {
                "Workspace directory is required: pass workspace_dir or call from a project session."
                    .to_string()
            })?;
            let mut member_refs = arg_string_list(args, "member_bot_ids")?;
            if member_refs.is_empty() {
                member_refs = arg_string_list(args, "members")?;
            }
            let mut resolved_members: Vec<String> = Vec::new();
            for raw in member_refs {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let id = crate::agent::bots::find_bot(app, trimmed)
                    .map(|bot| bot.id)
                    .unwrap_or_else(|_| trimmed.to_string());
                if !resolved_members.iter().any(|existing| existing == &id) {
                    resolved_members.push(id);
                }
            }
            let lead_bot_id = arg_string(
                args,
                &["lead_bot_id", "leadBotId", "lead"],
                false,
                "lead_bot_id",
            )?
            .map(|raw| {
                crate::agent::bots::find_bot(app, &raw)
                    .map(|bot| bot.id)
                    .unwrap_or(raw)
            })
            .or_else(|| resolved_members.first().cloned());
            let start = arg_bool(args, &["start", "wake", "auto_start"])?.unwrap_or(true);
            // Rooms the orchestrator creates for a one-off task use temporary
            // members: completing the room deletes those profiles while the
            // transcript, tasks and artifacts stay stored. A Crew member
            // creating a room, or keep_members=true, keeps the profiles.
            let keep_members = arg_bool(args, &["keep_members", "keepMembers"])?.unwrap_or(false);
            let ephemeral_members = inferred_from().is_none() && !keep_members;
            let detail = crate::agent::crew_rooms::room_create(
                app.clone(),
                crate::agent::crew_rooms::RoomCreateInput {
                    name,
                    objective: objective.clone(),
                    kind,
                    workspace_dir,
                    lead_bot_id,
                    member_bot_ids: if resolved_members.is_empty() {
                        None
                    } else {
                        Some(resolved_members)
                    },
                    create_worktree: Some(false),
                    base_branch: None,
                    auto_plan: Some(false),
                    auto_start: Some(false),
                    ephemeral_members: Some(ephemeral_members),
                },
            )
            .await?;
            let room_id = detail.room.id.clone();
            let brief = arg_string(args, &["message", "prompt", "opening"], false, "message")?
                .unwrap_or_else(|| objective.clone());
            let kickoff = if start {
                Some(crate::agent::crew_rooms::room_kickoff(app.clone(), room_id, brief).await?)
            } else {
                None
            };
            let payload = serde_json::json!({
                "room": detail.room,
                "members": detail.members,
                "kickoff": kickoff,
                "started": start,
                "ephemeral_members": ephemeral_members,
            });
            serde_json::to_string(&payload)
                .map_err(|error| format!("Could not encode Crew room: {error}"))
        }
        "crew_room_read" => {
            let room_id = arg_string(args, &["room_id", "roomId"], true, "room_id")?
                .ok_or_else(|| "'room_id' is required.".to_string())?;
            let limit = arg_usize(args, "limit")?.unwrap_or(30);
            let conn = db_conn(app)?;
            let room = crate::agent::crew_rooms::get_room_conn(&conn, &room_id)?
                .ok_or_else(|| format!("Room '{room_id}' not found."))?;
            let members = crate::agent::crew_rooms::room_members_conn(&conn, &room_id)?;
            let events = crate::agent::crew_rooms::room_events_conn(&conn, &room_id, Some(limit))?;
            let payload = serde_json::json!({
                "room": room,
                "members": members,
                "events": events,
            });
            serde_json::to_string(&payload)
                .map_err(|error| format!("Could not encode Crew room transcript: {error}"))
        }
        "crew_room_close" => {
            let room_id = arg_string(args, &["room_id", "roomId"], true, "room_id")?
                .ok_or_else(|| "'room_id' is required.".to_string())?;
            let cleanup = arg_bool(args, &["cleanup_members", "cleanupMembers"])?.unwrap_or(true);
            let conn = db_conn(app)?;
            if !cleanup {
                // Keep this room's member profiles even if it was created as an
                // ephemeral orchestrator room.
                conn.execute(
                    "UPDATE crew_rooms SET ephemeral_members = 0 WHERE id = ?1",
                    params![&room_id],
                )
                .map_err(|e| e.to_string())?;
            }
            let now = now_ms();
            let room = crate::agent::crew_rooms::complete_room_conn(&conn, &room_id, true, now)?;
            if let Ok(Some(updated)) = crate::agent::crew_rooms::get_room_conn(&conn, &room_id) {
                crate::agent::crew_rooms::publish_room_updated(&updated);
            }
            let detail = crate::agent::crew_rooms::load_room_detail_conn(&conn, &room_id, 50)?;
            let payload = serde_json::json!({
                "room": room,
                "members": detail.members,
                "tasks": detail.tasks,
                "artifacts": detail.artifacts,
                "cleanup_members": cleanup,
            });
            serde_json::to_string(&payload)
                .map_err(|error| format!("Could not encode Crew room: {error}"))
        }
        "crew_room_list" => {
            let dir = arg_string(args, &["dir"], false, "dir")?;
            let limit = arg_usize(args, "limit")?.unwrap_or(MAX_LIST_LIMIT);
            let summaries = room_summaries(app, dir.as_deref(), limit)?;
            serde_json::to_string(&summaries)
                .map_err(|error| format!("Could not encode Crew rooms: {error}"))
        }
        "crew_room_post" => {
            let room_id = arg_string(args, &["room_id", "roomId"], true, "room_id")?
                .ok_or_else(|| "'room_id' is required.".to_string())?;
            let content = arg_string(args, &["content", "message", "text"], true, "content")?
                .ok_or_else(|| "'content' is required.".to_string())?;
            let from_bot_id = arg_string(
                args,
                &["from_bot_id", "fromBotId", "from", "bot_id", "botId"],
                false,
                "from_bot_id",
            )?
            .or_else(inferred_from);
            let wake_recipient = arg_string(
                args,
                &[
                    "wake_recipient_bot_id",
                    "wakeRecipientBotId",
                    "to_bot_id",
                    "toBotId",
                ],
                false,
                "wake_recipient_bot_id",
            )?;
            let wake = arg_bool(args, &["wake"])?;
            // No explicit recipient: crew_message_send still wakes teammates
            // @mentioned in the content when the message comes from a Crew
            // member, so agents can hand work to each other in the shared room.
            let result = crew_message_send(
                app.clone(),
                Some(room_id),
                from_bot_id,
                wake_recipient,
                content,
                wake,
            )
            .await?;
            serde_json::to_string(&result)
                .map_err(|error| format!("Could not encode Crew message result: {error}"))
        }
        "crew_message_send" => {
            let to_bot_id = arg_string(
                args,
                &["to_bot_id", "toBotId", "to", "recipient", "bot"],
                true,
                "to_bot_id",
            )?
            .ok_or_else(|| "'to_bot_id' is required.".to_string())?;
            let content = arg_string(args, &["content", "message", "text"], true, "content")?
                .ok_or_else(|| "'content' is required.".to_string())?;
            let room_id = arg_string(args, &["room_id", "roomId"], false, "room_id")?;
            let from_bot_id = arg_string(
                args,
                &["from_bot_id", "fromBotId", "from", "bot_id", "botId"],
                false,
                "from_bot_id",
            )?
            .or_else(inferred_from);
            let wake = arg_bool(args, &["wake"])?;
            let result = crew_message_send(
                app.clone(),
                room_id,
                from_bot_id,
                Some(to_bot_id),
                content,
                wake,
            )
            .await?;
            serde_json::to_string(&result)
                .map_err(|error| format!("Could not encode Crew message result: {error}"))
        }
        "crew_artifact_create" => {
            let title = arg_string(args, &["title", "name"], true, "title")?
                .ok_or_else(|| "'title' is required.".to_string())?;
            let kind = arg_string(args, &["kind", "format"], false, "kind")?
                .unwrap_or_else(|| "md".to_string());
            let content = arg_string(args, &["content", "body", "text"], true, "content")?
                .ok_or_else(|| "'content' is required.".to_string())?;
            let room_id = arg_string(args, &["room_id", "roomId"], false, "room_id")?;
            let bot_id = arg_string(
                args,
                &["bot_id", "botId", "from_bot_id", "fromBotId"],
                false,
                "bot_id",
            )?
            .or_else(inferred_from);
            let provenance = arg_string(args, &["provenance", "source"], false, "provenance")?;
            let artifact = crew_artifact_create(
                app.clone(),
                bot_id,
                room_id,
                title,
                kind,
                content,
                provenance,
            )?;
            serde_json::to_string(&artifact)
                .map_err(|error| format!("Could not encode Crew artifact: {error}"))
        }
        "crew_artifact_list" => {
            let bot_id = arg_string(args, &["bot_id", "botId", "bot"], false, "bot_id")?
                .or_else(inferred_from);
            let room_id = arg_string(args, &["room_id", "roomId"], false, "room_id")?;
            let limit = arg_usize(args, "limit")?.unwrap_or(DEFAULT_ARTIFACT_LIMIT);
            let artifacts = crew_artifact_list(app.clone(), bot_id, room_id, Some(limit))?;
            serde_json::to_string(&artifacts)
                .map_err(|error| format!("Could not encode Crew artifacts: {error}"))
        }
        "crew_group_goal_create" => {
            let room_id = arg_string(args, &["room_id", "roomId"], true, "room_id")?
                .ok_or_else(|| "'room_id' is required.".to_string())?;
            let goal = arg_string(args, &["goal", "title"], true, "goal")?
                .ok_or_else(|| "'goal' is required.".to_string())?;
            let definition_of_done = arg_string_list(args, "definition_of_done")?;
            let created_by = arg_string(args, &["created_by", "createdBy"], false, "created_by")?
                .or_else(inferred_from);
            let goal_row =
                crew_group_goal_create(app.clone(), room_id, goal, definition_of_done, created_by)?;
            serde_json::to_string(&goal_row)
                .map_err(|error| format!("Could not encode Crew group goal: {error}"))
        }
        "crew_group_goal_list" => {
            let room_id = arg_string(args, &["room_id", "roomId"], false, "room_id")?;
            let goals = crew_group_goal_list(app.clone(), room_id)?;
            serde_json::to_string(&goals)
                .map_err(|error| format!("Could not encode Crew group goals: {error}"))
        }
        other => Err(format!("Unknown Crew collaboration tool '{other}'.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_schema(&conn).expect("schema");
        conn
    }

    fn room(conn: &Connection, name: &str) -> CrewRoom {
        create_room_conn(
            conn,
            name,
            Some("topic"),
            Some("/tmp/project"),
            &["bot-a".to_string(), "bot-b".to_string()],
            100,
        )
        .expect("create room")
    }

    #[test]
    fn schema_is_additive_and_idempotent() {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_schema(&conn).expect("first schema");
        ensure_schema(&conn).expect("second schema");
        for table in [
            "crew_rooms",
            "crew_room_members",
            "crew_messages",
            "crew_group_goals",
            "crew_artifacts",
        ] {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    params![table],
                    |row| row.get(0),
                )
                .expect("table lookup");
            assert_eq!(count, 1, "{table} should exist");
        }
    }

    #[test]
    fn rooms_members_and_messages_roundtrip() {
        let conn = conn();
        let room = room(&conn, "Planning");
        assert_eq!(room.name, "Planning");
        assert_eq!(room.topic.as_deref(), Some("topic"));
        assert_eq!(room.dir.as_deref(), Some("/tmp/project"));

        assert_eq!(
            list_room_members_conn(&conn, &room.id).unwrap(),
            vec!["bot-a".to_string(), "bot-b".to_string()]
        );
        assert!(add_room_member_conn(&conn, &room.id, "bot-c", 101).unwrap());
        assert!(!add_room_member_conn(&conn, &room.id, "bot-c", 102).unwrap());
        assert_eq!(list_room_members_conn(&conn, &room.id).unwrap().len(), 3);

        let first = insert_message_conn(
            &conn,
            &room.id,
            Some("bot-a"),
            None,
            None,
            "message",
            "hello room",
            110,
        )
        .unwrap();
        assert_eq!(first.from_name.as_deref(), Some("bot-a"));
        let second = insert_message_conn(
            &conn,
            &room.id,
            Some("bot-b"),
            None,
            None,
            "message",
            "hi back",
            120,
        )
        .unwrap();
        assert_eq!(second.room_id, room.id);

        let all = list_room_messages_conn(&conn, &room.id, 50).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, first.id);
        assert_eq!(all[1].id, second.id);

        let latest = list_room_messages_conn(&conn, &room.id, 1).unwrap();
        assert_eq!(latest.len(), 1);
        assert_eq!(latest[0].id, second.id);

        let rooms = list_rooms_conn(&conn, Some("/tmp/project"), 50).unwrap();
        assert_eq!(rooms.len(), 1);
        assert!(list_rooms_conn(&conn, Some("/other"), 50)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn direct_rooms_are_reused_in_both_directions() {
        let conn = conn();
        let first = ensure_direct_room_conn(&conn, Some("bot-a"), "bot-b", 10).unwrap();
        let second = ensure_direct_room_conn(&conn, Some("bot-b"), "bot-a", 20).unwrap();
        assert_eq!(first.id, second.id);
        assert_eq!(first.name, "direct:bot-a:bot-b");
        let members = list_room_members_conn(&conn, &first.id).unwrap();
        assert_eq!(members, vec!["bot-a".to_string(), "bot-b".to_string()]);
        assert_eq!(list_rooms_conn(&conn, None, 50).unwrap().len(), 1);
    }

    #[test]
    fn direct_rooms_resolve_to_human_names_in_collab_list_and_get() {
        let conn = conn();
        conn.execute(
            "CREATE TABLE IF NOT EXISTS haru_bots (id TEXT PRIMARY KEY, name TEXT)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO haru_bots (id, name) VALUES (?1, ?2)",
            params!["bot-8fd1fb36-cc82-467d-80cf-470cbf3e7285", "Kitsu"],
        )
        .unwrap();
        let direct =
            ensure_direct_room_conn(&conn, None, "bot-8fd1fb36-cc82-467d-80cf-470cbf3e7285", 100)
                .unwrap();
        let listed = list_rooms_conn(&conn, None, MAX_LIST_LIMIT).unwrap();
        let row = listed.iter().find(|room| room.id == direct.id).unwrap();
        assert_eq!(row.name, "Kitsu");
        let fetched = get_room_conn(&conn, &direct.id).unwrap().unwrap();
        assert_eq!(fetched.name, "Kitsu");
        // The canonical name still resolves the same direct room on reuse.
        let again =
            ensure_direct_room_conn(&conn, None, "bot-8fd1fb36-cc82-467d-80cf-470cbf3e7285", 200)
                .unwrap();
        assert_eq!(again.id, direct.id);
        assert_eq!(again.name, "Kitsu");
    }

    #[test]
    fn artifact_file_write_sanitizes_and_never_overwrites() {
        let dir =
            std::env::temp_dir().join(format!("haru-crew-artifacts-{}", uuid::Uuid::new_v4()));
        let dir_str = dir.to_string_lossy().to_string();
        let path = write_artifact_file(&dir_str, "../art-123", "markdown", "hello").unwrap();
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("art-123.md")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");
        assert!(write_artifact_file(&dir_str, "../art-123", "markdown", "again").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");
        assert_eq!(artifact_extension("JSON"), "json");
        assert_eq!(artifact_extension("html"), "html");
        assert_eq!(artifact_extension("unknown"), "txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn artifacts_store_in_db_and_can_be_filtered() {
        let conn = conn();
        let room = room(&conn, "Artifacts");
        let artifact = CrewArtifact {
            id: "art-1".to_string(),
            bot_id: Some("bot-a".to_string()),
            room_id: Some(room.id.clone()),
            thread_id: Some("thread-1".to_string()),
            title: "Plan".to_string(),
            kind: "md".to_string(),
            content: "# Plan".to_string(),
            path: None,
            provenance: Some("crew".to_string()),
            created_at_ms: 10,
            updated_at_ms: 10,
        };
        insert_artifact_conn(&conn, &artifact).unwrap();
        let mut other = artifact.clone();
        other.id = "art-2".to_string();
        other.bot_id = Some("bot-b".to_string());
        other.room_id = None;
        insert_artifact_conn(&conn, &other).unwrap();

        assert_eq!(
            list_artifacts_conn(&conn, Some("bot-a"), None, 50)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            list_artifacts_conn(&conn, None, Some(&room.id), 50)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(list_artifacts_conn(&conn, None, None, 1).unwrap().len(), 1);
        assert_eq!(list_artifacts_conn(&conn, None, None, 50).unwrap().len(), 2);
    }

    #[test]
    fn group_goals_roundtrip_and_update_status() {
        let conn = conn();
        let room = room(&conn, "Goals");
        let goal = create_goal_conn(
            &conn,
            &room.id,
            "Ship the feature",
            &["tests pass".to_string(), "docs updated".to_string()],
            Some("bot-a"),
            50,
        )
        .unwrap();
        assert_eq!(goal.status, "open");
        assert_eq!(goal.definition_of_done.len(), 2);
        assert_eq!(list_goals_conn(&conn, Some(&room.id)).unwrap().len(), 1);
        assert!(list_goals_conn(&conn, Some("missing")).unwrap().is_empty());

        let updated = update_goal_status_conn(&conn, &goal.id, "In Progress", 60).unwrap();
        assert_eq!(updated.status, "in_progress");
        assert_eq!(updated.updated_at_ms, 60);
        assert!(update_goal_status_conn(&conn, "missing", "done", 70).is_err());
    }

    #[test]
    fn content_caps_and_validation_are_enforced() {
        let conn = conn();
        let room = room(&conn, "Caps");
        let too_big = "x".repeat(MAX_MESSAGE_BYTES + 1);
        assert!(
            insert_message_conn(&conn, &room.id, None, None, None, "message", &too_big, 1).is_err()
        );
        assert!(
            insert_message_conn(&conn, &room.id, None, None, None, "message", "   ", 1).is_err()
        );
        assert!(validate_content("ok", "content", MAX_ARTIFACT_BYTES).is_ok());
        assert!(clean_required_text("", "title", 10).is_err());
        let too_many: Vec<String> = (0..65).map(|index| format!("bot-{index}")).collect();
        assert!(normalize_member_ids(&too_many).is_err());
    }

    #[test]
    fn tool_argument_parsing_validates_types() {
        assert_eq!(
            arg_string(
                &serde_json::json!({"room_id": " r1 "}),
                &["room_id"],
                true,
                "room_id"
            )
            .unwrap(),
            Some("r1".to_string())
        );
        assert!(arg_string(
            &serde_json::json!({"room_id": 5}),
            &["room_id"],
            true,
            "room_id"
        )
        .is_err());
        assert_eq!(
            arg_bool(&serde_json::json!({"wake": false}), &["wake"]).unwrap(),
            Some(false)
        );
        assert!(arg_bool(&serde_json::json!({"wake": "no"}), &["wake"]).is_err());
        assert_eq!(
            arg_usize(&serde_json::json!({"limit": 9999}), "limit").unwrap(),
            Some(MAX_LIST_LIMIT)
        );
        assert!(arg_usize(&serde_json::json!({"limit": 0}), "limit").is_err());
        assert_eq!(
            arg_string_list(
                &serde_json::json!({"definition_of_done": ["a", "b"]}),
                "definition_of_done"
            )
            .unwrap(),
            vec!["a".to_string(), "b".to_string()]
        );
    }
}
