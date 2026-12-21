//! Commit-able notes attached to code.
//!
//! This is the note half of the Vanta code-aware knowledge layer. A note is a
//! short piece of prose about a file (optionally a symbol), written by an agent
//! or a person, with provenance and the revision it was written against.
//!
//! The project database is the authority; `.vanta/notes/*.md` is the review
//! surface. That ordering is deliberate:
//!
//! * an id is allocated once and never reused, so a markdown file can be linked
//!   from a PR without ambiguity;
//! * a note is never silently overwritten. If an export file with the same name
//!   already exists with different bytes, the writer keeps it and writes a
//!   conflict copy under `.vanta/notes/conflicts/`;
//! * staleness is computed from the source file's current hash, not from a
//!   global revision: editing that file makes its notes stale, editing another
//!   file does not.
//!
//! Note bodies are plaintext in the markdown export, so they are not a place for
//! secrets. The tool description says so; the review surface needs to stay
//! readable.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::schema::ensure_vanta_tables;

pub const MAX_BODY_CHARS: usize = 20_000;
pub const NOTES_DIR: &str = ".vanta/notes";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub id: u64,
    pub kind: String,
    pub file: String,
    pub symbol: Option<String>,
    pub revision: u64,
    pub evidence: String,
    pub author: String,
    pub confidence: f64,
    pub body: String,
    pub content_hash: String,
    pub file_hash: String,
    pub status: String,
    pub path: String,
    pub updated_ms: u64,
    /// True when the source file's current hash differs from the one recorded.
    pub stale: bool,
    pub stale_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewNote {
    pub kind: String,
    pub file: String,
    pub symbol: Option<String>,
    pub evidence: String,
    pub author: String,
    pub confidence: f64,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncReport {
    pub imported: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub conflicts: usize,
    pub retracted: usize,
    pub skipped: usize,
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone)]
struct ParsedNote {
    id: u64,
    kind: String,
    file: String,
    symbol: Option<String>,
    revision: u64,
    evidence: String,
    author: String,
    confidence: f64,
    body: String,
    content_hash: String,
    status: String,
}

fn header_value<'a>(
    headers: &'a std::collections::HashMap<&'a str, &'a str>,
    key: &str,
) -> Option<&'a str> {
    headers
        .get(key)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
}

fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

fn hash_text(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.trim().as_bytes());
    format!("{:x}", hasher.finalize())
}

fn hash_file(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Some(format!("{:x}", hasher.finalize()))
}

fn slug(text: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in text.chars().take(40) {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_dash = false;
        } else if !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "note".to_string()
    } else {
        out
    }
}

/// Validate a project-relative path. The note tool is an agent surface, so an
/// absolute path or a `..` segment is refused rather than normalized: a note
/// names a file the project already owns.
pub fn validate_relative_file(file: &str) -> Result<String, String> {
    let trimmed = file.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return Err("vanta_note needs a project-relative file path".to_string());
    }
    if trimmed.starts_with('/') || trimmed.contains(':') {
        return Err("note paths must be project-relative, not absolute".to_string());
    }
    if trimmed
        .split('/')
        .any(|part| part == ".." || part.is_empty())
    {
        return Err("note paths must not contain empty or '..' segments".to_string());
    }
    if trimmed.chars().count() > 500 {
        return Err("note path is longer than 500 characters".to_string());
    }
    Ok(trimmed)
}

/// Render the markdown export. The frontmatter is intentionally small and
/// human-readable; the database remains the source of truth for ids and hashes.
pub fn render_markdown(note: &Note) -> String {
    let symbol = note.symbol.as_deref().unwrap_or("");
    format!(
        "---\nid: {}\nkind: {}\nfile: {}\nsymbol: {}\nrevision: {}\nevidence: {}\nauthor: {}\nconfidence: {}\ncontent_hash: {}\nfile_hash: {}\nstatus: {}\n---\n\n{}\n",
        note.id,
        note.kind,
        note.file,
        symbol,
        note.revision,
        note.evidence,
        note.author,
        note.confidence,
        note.content_hash,
        note.file_hash,
        note.status,
        note.body.trim()
    )
}

fn note_path(root: &Path, id: u64, kind: &str) -> PathBuf {
    root.join(NOTES_DIR)
        .join(format!("{id:04}-{}.md", slug(kind)))
}

fn write_export(root: &Path, note: &Note) -> Result<PathBuf, String> {
    let path = note_path(root, note.id, &note.kind);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    let rendered = render_markdown(note);
    if path.exists() {
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        if existing != rendered {
            // Never overwrite someone else's edit. Keep both, and tell the caller
            // where the incoming version landed.
            let conflicts = root.join(NOTES_DIR).join("conflicts");
            std::fs::create_dir_all(&conflicts)
                .map_err(|e| format!("could not create {}: {e}", conflicts.display()))?;
            let conflict = conflicts.join(format!(
                "{:04}-{}-{}.md",
                note.id,
                slug(&note.kind),
                now_ms()
            ));
            std::fs::write(&conflict, &rendered)
                .map_err(|e| format!("could not write {}: {e}", conflict.display()))?;
            return Ok(conflict);
        }
        return Ok(path);
    }
    std::fs::write(&path, rendered)
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    Ok(path)
}

/// Write one note and export its markdown. The id is allocated by the database.
pub fn write_note(
    conn: &Connection,
    root: &Path,
    input: NewNote,
    revision: u64,
) -> Result<Note, String> {
    ensure_vanta_tables(conn).map_err(|e| e.to_string())?;
    let file = validate_relative_file(&input.file)?;
    let source = root.join(&file);
    if source.exists() && !source.is_file() {
        return Err(format!("{file} is not a file; notes attach to files"));
    }
    let body = input.body.trim().to_string();
    if body.is_empty() {
        return Err("vanta_note write needs a non-empty body".to_string());
    }
    if body.chars().count() > MAX_BODY_CHARS {
        return Err(format!(
            "note body is longer than {MAX_BODY_CHARS} characters"
        ));
    }
    let kind = if input.kind.trim().is_empty() {
        "note".to_string()
    } else {
        input.kind.trim().chars().take(40).collect()
    };
    let content_hash = hash_text(&body);
    let file_hash = hash_file(&root.join(&file)).unwrap_or_else(|| "missing".to_string());
    let now = now_ms();
    let kind_for_path = kind.clone();
    // The id comes from SQLite, not `MAX(id)+1`: two agent tool calls can write
    // concurrently, and the query-then-insert form would race them onto one id.
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("vanta_note transaction: {e}"))?;
    tx.execute(
        "INSERT INTO vanta_notes
            (kind, file, symbol, revision, evidence, author, confidence, body,
             content_hash, file_hash, status, path, updated_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'active', '', ?11)",
        params![
            kind,
            file,
            input.symbol,
            revision as i64,
            input.evidence,
            input.author,
            input.confidence.clamp(0.0, 1.0),
            body,
            content_hash,
            file_hash,
            now as i64,
        ],
    )
    .map_err(|e| format!("vanta_note write: {e}"))?;
    let id = tx.last_insert_rowid() as u64;
    let path = note_path(root, id, &kind_for_path);
    let path_str = path.to_string_lossy().to_string();
    tx.execute(
        "UPDATE vanta_notes SET path = ?2 WHERE id = ?1",
        params![id as i64, path_str],
    )
    .map_err(|e| format!("vanta_note path: {e}"))?;
    tx.commit().map_err(|e| format!("vanta_note commit: {e}"))?;

    let note = load_note(conn, root, id)?
        .ok_or_else(|| "note was written but could not be read back".to_string())?;
    let written = write_export(root, &note)?;
    if written.as_path() != Path::new(&note.path) {
        // The DB still names the canonical path; the conflict copy is the
        // caller-visible result. Keep both facts explicit.
        return Ok(Note {
            path: written.to_string_lossy().to_string(),
            ..note
        });
    }
    Ok(note)
}

fn row_to_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    Ok(Note {
        id: row.get::<_, i64>(0)? as u64,
        kind: row.get(1)?,
        file: row.get(2)?,
        symbol: row.get(3)?,
        revision: row.get::<_, i64>(4)? as u64,
        evidence: row.get(5)?,
        author: row.get(6)?,
        confidence: row.get(7)?,
        body: row.get(8)?,
        content_hash: row.get(9)?,
        file_hash: row.get(10)?,
        status: row.get(11)?,
        path: row.get(12)?,
        updated_ms: row.get::<_, i64>(13)? as u64,
        stale: false,
        stale_reason: None,
    })
}

fn refresh_staleness(root: &Path, note: &mut Note) {
    if note.status != "active" {
        note.stale = false;
        note.stale_reason = Some(format!("note is {}", note.status));
        return;
    }
    let current = hash_file(&root.join(&note.file));
    match current {
        None => {
            note.stale = true;
            note.stale_reason = Some(format!("source file {} is missing", note.file));
        }
        Some(hash) if hash != note.file_hash => {
            note.stale = true;
            note.stale_reason = Some(format!(
                "source file {} changed since the note was written",
                note.file
            ));
        }
        _ => {
            note.stale = false;
            note.stale_reason = None;
        }
    }
}

/// Parse the small frontmatter block HARU exports. A file written by hand is
/// accepted as long as it has `id` and `file`; `content_hash` is recomputed when
/// absent so a new note does not need to know the hash convention.
fn parse_note_markdown(text: &str) -> Result<ParsedNote, String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return Err("note has no frontmatter".to_string());
    }
    let mut headers: HashMap<&str, &str> = HashMap::new();
    let mut closed = false;
    for line in lines.by_ref() {
        let trimmed = line.trim();
        if trimmed == "---" {
            closed = true;
            break;
        }
        if let Some((key, value)) = trimmed.split_once(':') {
            headers.insert(key.trim(), value.trim());
        }
    }
    if !closed {
        return Err("note frontmatter is not closed".to_string());
    }
    let body = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    if body.is_empty() {
        return Err("note body is empty".to_string());
    }
    let id = header_value(&headers, "id")
        .ok_or_else(|| "note frontmatter has no id".to_string())?
        .parse::<u64>()
        .map_err(|_| "note id is not a number".to_string())?;
    if id == 0 {
        return Err("note id must be positive".to_string());
    }
    let file = validate_relative_file(
        header_value(&headers, "file").ok_or_else(|| "note frontmatter has no file".to_string())?,
    )?;
    let status = header_value(&headers, "status").unwrap_or("active");
    if !matches!(status, "active" | "retracted") {
        return Err("note status must be active or retracted".to_string());
    }
    Ok(ParsedNote {
        id,
        kind: header_value(&headers, "kind").unwrap_or("note").to_string(),
        file,
        symbol: header_value(&headers, "symbol").map(str::to_string),
        revision: header_value(&headers, "revision")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0),
        evidence: header_value(&headers, "evidence").unwrap_or("").to_string(),
        author: header_value(&headers, "author").unwrap_or("").to_string(),
        confidence: header_value(&headers, "confidence")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0.0),
        content_hash: header_value(&headers, "content_hash")
            .map(str::to_string)
            .unwrap_or_else(|| hash_text(&body)),
        status: status.to_string(),
        body,
    })
}

/// Import notes edited in `.vanta/notes/*.md` back into the database.
///
/// The frontmatter carries the content hash the file was based on. If that hash
/// no longer matches the database, the file is stale: it is copied to
/// `conflicts/` and the database is not overwritten. A matching hash with a
/// changed body is a person's edit and is imported, then the export is rewritten
/// with the new canonical hash so the next sync is idempotent.
pub fn sync_notes(conn: &Connection, root: &Path) -> Result<SyncReport, String> {
    ensure_vanta_tables(conn).map_err(|e| e.to_string())?;
    let dir = root.join(NOTES_DIR);
    let mut report = SyncReport {
        imported: 0,
        updated: 0,
        unchanged: 0,
        conflicts: 0,
        retracted: 0,
        skipped: 0,
        notes: Vec::new(),
    };
    if dir.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map_err(|e| format!("could not read {}: {e}", dir.display()))?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .map(|ext| ext.eq_ignore_ascii_case("md"))
                        .unwrap_or(false)
            })
            .collect();
        files.sort();
        for path in files {
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(_) => {
                    report.skipped += 1;
                    continue;
                }
            };
            let parsed = match parse_note_markdown(&text) {
                Ok(parsed) => parsed,
                Err(_) => {
                    report.skipped += 1;
                    continue;
                }
            };
            let existing = load_note(conn, root, parsed.id)?;
            let Some(existing) = existing else {
                let file_hash =
                    hash_file(&root.join(&parsed.file)).unwrap_or_else(|| "missing".to_string());
                let path_str = path.to_string_lossy().to_string();
                conn.execute(
                    "INSERT INTO vanta_notes
                        (id, kind, file, symbol, revision, evidence, author, confidence, body,
                         content_hash, file_hash, status, path, updated_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                    params![
                        parsed.id as i64,
                        parsed.kind,
                        parsed.file,
                        parsed.symbol,
                        parsed.revision as i64,
                        parsed.evidence,
                        parsed.author,
                        parsed.confidence.clamp(0.0, 1.0),
                        parsed.body,
                        hash_text(&parsed.body),
                        file_hash,
                        parsed.status,
                        path_str,
                        now_ms() as i64,
                    ],
                )
                .map_err(|e| format!("vanta note sync insert: {e}"))?;
                if let Some(note) = load_note(conn, root, parsed.id)? {
                    let _ = std::fs::write(&path, render_markdown(&note));
                }
                report.imported += 1;
                continue;
            };

            if parsed.content_hash != existing.content_hash {
                write_sync_conflict(&dir, parsed.id, &text)?;
                report.conflicts += 1;
                continue;
            }

            let body_hash = hash_text(&parsed.body);
            let body_changed = body_hash != existing.content_hash;
            let status_changed = parsed.status != existing.status;
            // Frontmatter is part of the review surface too. Comparing only the
            // body silently dropped person edits to kind/confidence/author,
            // because the file looked unchanged and was skipped.
            let metadata_changed = parsed.kind != existing.kind
                || parsed.file != existing.file
                || parsed.symbol != existing.symbol
                || parsed.revision != existing.revision
                || parsed.evidence != existing.evidence
                || parsed.author != existing.author
                || (parsed.confidence.clamp(0.0, 1.0) - existing.confidence).abs() > 1e-9;

            if !body_changed && !status_changed && !metadata_changed {
                report.unchanged += 1;
                continue;
            }

            let file_hash =
                hash_file(&root.join(&parsed.file)).unwrap_or_else(|| "missing".to_string());
            conn.execute(
                "UPDATE vanta_notes SET
                    kind = ?2, file = ?3, symbol = ?4, revision = ?5, evidence = ?6,
                    author = ?7, confidence = ?8, body = ?9, content_hash = ?10,
                    file_hash = ?11, status = ?12, path = ?13, updated_ms = ?14
                 WHERE id = ?1",
                params![
                    parsed.id as i64,
                    parsed.kind,
                    parsed.file,
                    parsed.symbol,
                    parsed.revision as i64,
                    parsed.evidence,
                    parsed.author,
                    parsed.confidence.clamp(0.0, 1.0),
                    parsed.body,
                    body_hash,
                    file_hash,
                    parsed.status,
                    path.to_string_lossy().to_string(),
                    now_ms() as i64,
                ],
            )
            .map_err(|e| format!("vanta note sync update: {e}"))?;
            if let Some(note) = load_note(conn, root, parsed.id)? {
                let _ = std::fs::write(&path, render_markdown(&note));
            }
            if parsed.status == "retracted" && existing.status != "retracted" {
                report.retracted += 1;
            } else {
                report.updated += 1;
            }
        }
    }
    report.notes = list_notes(conn, root, None, None, 100)?;
    Ok(report)
}

fn write_sync_conflict(dir: &Path, id: u64, text: &str) -> Result<(), String> {
    let conflicts = dir.join("conflicts");
    std::fs::create_dir_all(&conflicts)
        .map_err(|e| format!("could not create {}: {e}", conflicts.display()))?;
    let path = conflicts.join(format!("{id:04}-sync-{}.md", now_ms()));
    std::fs::write(&path, text)
        .map_err(|e| format!("could not write sync conflict {}: {e}", path.display()))
}

/// Read one note from the database and refresh its staleness against the source.
pub fn load_note(conn: &Connection, root: &Path, id: u64) -> Result<Option<Note>, String> {
    let mut note = conn
        .query_row(
            "SELECT id, kind, file, symbol, revision, evidence, author, confidence, body,
                    content_hash, file_hash, status, path, updated_ms
             FROM vanta_notes WHERE id = ?1",
            params![id as i64],
            row_to_note,
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(note) = note.as_mut() {
        refresh_staleness(root, note);
    }
    Ok(note)
}

/// List notes, newest first. `file` and `query` are filters, not ranking hints.
pub fn list_notes(
    conn: &Connection,
    root: &Path,
    file: Option<&str>,
    query: Option<&str>,
    limit: usize,
) -> Result<Vec<Note>, String> {
    ensure_vanta_tables(conn).map_err(|e| e.to_string())?;
    let limit = limit.clamp(1, 100) as i64;
    let mut statement = conn
        .prepare(
            "SELECT id, kind, file, symbol, revision, evidence, author, confidence, body,
                    content_hash, file_hash, status, path, updated_ms
             FROM vanta_notes
             WHERE status = 'active' AND (?1 IS NULL OR file = ?1)
             ORDER BY id DESC LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map(params![file, limit], row_to_note)
        .map_err(|e| e.to_string())?;
    let mut notes: Vec<Note> = rows
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    for note in &mut notes {
        refresh_staleness(root, note);
    }
    if let Some(query) = query.map(str::trim).filter(|q| !q.is_empty()) {
        let query = query.to_lowercase();
        notes.retain(|note| {
            note.body.to_lowercase().contains(&query)
                || note.file.to_lowercase().contains(&query)
                || note.kind.to_lowercase().contains(&query)
                || note
                    .symbol
                    .as_deref()
                    .is_some_and(|symbol| symbol.to_lowercase().contains(&query))
        });
    }
    notes.truncate(limit as usize);
    Ok(notes)
}

/// Soft-retract a note. The markdown export is left in place for review; the
/// database stops returning it as active.
pub fn retract_note(conn: &Connection, id: u64) -> Result<bool, String> {
    let changed = conn
        .execute(
            "UPDATE vanta_notes SET status = 'retracted', updated_ms = ?2 WHERE id = ?1",
            params![id as i64, now_ms() as i64],
        )
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "haru-vanta-note-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("project root");
        root
    }

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().expect("in-memory db");
        ensure_vanta_tables(&conn).expect("schema");
        conn
    }

    fn input(file: &str, body: &str) -> NewNote {
        NewNote {
            kind: "note".to_string(),
            file: file.to_string(),
            symbol: None,
            evidence: "read src/auth.rs".to_string(),
            author: "agent".to_string(),
            confidence: 0.8,
            body: body.to_string(),
        }
    }

    #[test]
    fn a_written_note_exports_markdown_and_round_trips() {
        let root = sandbox("write");
        std::fs::write(root.join("src/auth.rs"), "pub fn login() {}\n").expect("source");
        let conn = conn();
        let note = write_note(
            &conn,
            &root,
            input("src/auth.rs", "Login validates the callback."),
            7,
        )
        .expect("write");
        assert_eq!(note.file, "src/auth.rs");
        assert!(!note.stale);
        let export = std::fs::read_to_string(&note.path).expect("markdown");
        assert!(export.contains("Login validates the callback."));
        assert!(export.contains("id: 1"));
        assert!(export.contains("revision: 7"));

        let loaded = load_note(&conn, &root, note.id)
            .expect("load")
            .expect("note");
        assert_eq!(loaded.body, note.body);
    }

    #[test]
    fn editing_the_source_file_marks_the_note_stale() {
        let root = sandbox("stale");
        std::fs::write(root.join("src/auth.rs"), "v1\n").expect("source");
        let conn = conn();
        let note = write_note(&conn, &root, input("src/auth.rs", "v1 behavior"), 1).expect("write");
        let fresh = list_notes(&conn, &root, Some("src/auth.rs"), None, 10).expect("list");
        assert!(!fresh[0].stale);

        std::fs::write(root.join("src/auth.rs"), "v2\n").expect("change");
        let stale = list_notes(&conn, &root, Some("src/auth.rs"), None, 10).expect("list");
        assert!(
            stale[0].stale,
            "a changed source file must make its notes stale"
        );
        assert!(stale[0]
            .stale_reason
            .as_deref()
            .unwrap_or("")
            .contains("changed"));
        assert_eq!(stale[0].id, note.id);
    }

    #[test]
    fn a_note_never_overwrites_a_different_export() {
        let root = sandbox("conflict");
        std::fs::write(root.join("src/auth.rs"), "v1\n").expect("source");
        let conn = conn();
        let note = write_note(&conn, &root, input("src/auth.rs", "original"), 1).expect("write");
        // Simulate a person editing the review copy.
        std::fs::write(&note.path, "---\nid: 1\n---\n\nperson edit\n").expect("edit");

        // A second write would allocate id 2, so force the same id by renaming the
        // export to the path the next write will use.
        let next = note_path(&root, 2, "note");
        std::fs::write(&next, "person edit on the next note\n").expect("edit next");
        let second = write_note(&conn, &root, input("src/auth.rs", "incoming"), 2).expect("write");
        assert_eq!(second.id, 2);
        // `path` is a native path; on Windows the separator is `\`.
        let conflict_path = second.path.replace('\\', "/");
        assert!(
            conflict_path.contains("conflicts/"),
            "the incoming version must land in conflicts/, got {}",
            second.path
        );
        assert!(std::fs::read_to_string(&next)
            .expect("kept")
            .contains("person edit"));
    }

    #[test]
    fn path_traversal_is_refused() {
        assert!(validate_relative_file("../secret").is_err());
        assert!(validate_relative_file("/etc/passwd").is_err());
        assert!(validate_relative_file("C:\\secret").is_err());
        assert!(validate_relative_file("src//auth.rs").is_err());
        assert_eq!(
            validate_relative_file("src\\auth.rs").expect("normalized"),
            "src/auth.rs"
        );
    }

    #[test]
    fn retracted_notes_leave_the_active_list() {
        let root = sandbox("retract");
        std::fs::write(root.join("src/auth.rs"), "v1\n").expect("source");
        let conn = conn();
        let note = write_note(&conn, &root, input("src/auth.rs", "temporary"), 1).expect("write");
        assert!(retract_note(&conn, note.id).expect("retract"));
        assert!(list_notes(&conn, &root, None, None, 10)
            .expect("list")
            .is_empty());
    }

    #[test]
    fn search_filters_by_body_file_or_symbol() {
        let root = sandbox("search");
        std::fs::write(root.join("src/auth.rs"), "v1\n").expect("source");
        std::fs::write(root.join("src/pay.rs"), "v1\n").expect("source");
        let conn = conn();
        write_note(
            &conn,
            &root,
            input("src/auth.rs", "PKCE callback is local"),
            1,
        )
        .expect("a");
        write_note(
            &conn,
            &root,
            input("src/pay.rs", "currency is integer cents"),
            1,
        )
        .expect("b");
        let hits = list_notes(&conn, &root, None, Some("PKCE"), 10).expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].file, "src/auth.rs");
    }

    #[test]
    fn sync_imports_a_person_edit_and_rewrites_the_canonical_hash() {
        let root = sandbox("sync-edit");
        std::fs::write(root.join("src/auth.rs"), "v1\n").expect("source");
        let conn = conn();
        let note = write_note(&conn, &root, input("src/auth.rs", "original"), 3).expect("write");
        let export = std::fs::read_to_string(&note.path).expect("export");
        std::fs::write(
            &note.path,
            export.replace("original", "a person clarified this"),
        )
        .expect("edit");

        let report = sync_notes(&conn, &root).expect("sync");
        assert_eq!(report.updated, 1);
        assert_eq!(report.conflicts, 0);
        let loaded = load_note(&conn, &root, note.id)
            .expect("load")
            .expect("note");
        assert_eq!(loaded.body, "a person clarified this");
        let rewritten = std::fs::read_to_string(&note.path).expect("rewritten");
        assert!(rewritten.contains(&loaded.content_hash));
        assert!(rewritten.contains("a person clarified this"));
    }

    #[test]
    fn sync_refuses_markdown_based_on_another_version_and_keeps_both() {
        let root = sandbox("sync-stale");
        std::fs::write(root.join("src/auth.rs"), "v1\n").expect("source");
        let conn = conn();
        let note = write_note(&conn, &root, input("src/auth.rs", "original"), 1).expect("write");
        let export = std::fs::read_to_string(&note.path).expect("export");
        let stale = export
            .replace(
                &format!("content_hash: {}", note.content_hash),
                "content_hash: stale",
            )
            .replace("original", "a stale edit");
        std::fs::write(&note.path, stale).expect("stale edit");

        let report = sync_notes(&conn, &root).expect("sync");
        assert_eq!(report.conflicts, 1);
        let loaded = load_note(&conn, &root, note.id)
            .expect("load")
            .expect("note");
        assert_eq!(loaded.body, "original", "the database is not overwritten");
        let conflicts = root.join(NOTES_DIR).join("conflicts");
        let saved = std::fs::read_dir(conflicts)
            .expect("conflict dir")
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "md"))
            .count();
        assert_eq!(saved, 1);
    }

    #[test]
    fn sync_imports_a_new_hand_written_note() {
        let root = sandbox("sync-new");
        std::fs::write(root.join("src/auth.rs"), "v1\n").expect("source");
        let notes = root.join(NOTES_DIR);
        std::fs::create_dir_all(&notes).expect("notes dir");
        std::fs::write(
            notes.join("0099-review.md"),
            "---\nid: 99\nkind: decision\nfile: src/auth.rs\nrevision: 2\nauthor: person\nconfidence: 0.7\nstatus: active\n---\n\nThe callback stays local.\n",
        )
        .expect("note");
        let conn = conn();
        let report = sync_notes(&conn, &root).expect("sync");
        assert_eq!(report.imported, 1);
        let loaded = load_note(&conn, &root, 99).expect("load").expect("note");
        assert_eq!(loaded.kind, "decision");
        assert_eq!(loaded.body, "The callback stays local.");
        assert!(!loaded.content_hash.is_empty());
    }

    #[test]
    fn sync_skips_a_malformed_note_and_keeps_the_rest() {
        let root = sandbox("sync-malformed");
        std::fs::write(root.join("src/auth.rs"), "v1\n").expect("source");
        let notes = root.join(NOTES_DIR);
        std::fs::create_dir_all(&notes).expect("notes dir");
        std::fs::write(notes.join("bad.md"), "not a note\n").expect("bad");
        let conn = conn();
        let report = sync_notes(&conn, &root).expect("sync");
        assert_eq!(report.skipped, 1);
        assert_eq!(report.imported, 0);
    }

    #[test]
    fn sync_imports_a_frontmatter_only_edit() {
        let root = sandbox("sync-meta");
        std::fs::write(root.join("src/auth.rs"), "v1\n").expect("source");
        let conn = conn();
        let note = write_note(&conn, &root, input("src/auth.rs", "original"), 1).expect("write");
        let export = std::fs::read_to_string(&note.path).expect("export");
        let edited = export
            .replace("kind: note", "kind: decision")
            .replace("author: agent", "author: person")
            .replace("confidence: 0.8", "confidence: 0.55");
        std::fs::write(&note.path, edited).expect("edit");

        let report = sync_notes(&conn, &root).expect("sync");
        assert_eq!(report.updated, 1, "a frontmatter edit is a review edit");
        assert_eq!(report.unchanged, 0);
        let loaded = load_note(&conn, &root, note.id)
            .expect("load")
            .expect("note");
        assert_eq!(loaded.kind, "decision");
        assert_eq!(loaded.author, "person");
        assert!((loaded.confidence - 0.55).abs() < 1e-9);
        assert_eq!(loaded.body, "original");
    }

    #[test]
    fn sync_keeps_a_body_edit_when_the_note_is_retracted() {
        let root = sandbox("sync-retract-edit");
        std::fs::write(root.join("src/auth.rs"), "v1\n").expect("source");
        let conn = conn();
        let note = write_note(&conn, &root, input("src/auth.rs", "original"), 1).expect("write");
        let export = std::fs::read_to_string(&note.path).expect("export");
        let edited = export
            .replace("status: active", "status: retracted")
            .replace("original", "the callback moved to the server");
        std::fs::write(&note.path, edited).expect("edit");

        let report = sync_notes(&conn, &root).expect("sync");
        assert_eq!(report.retracted, 1);
        let loaded = load_note(&conn, &root, note.id)
            .expect("load")
            .expect("note");
        assert_eq!(loaded.status, "retracted");
        assert_eq!(
            loaded.body, "the callback moved to the server",
            "retracting must not discard the person's last words"
        );
    }
}
