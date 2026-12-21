//! Diagram tool: explain a database (or any card-shaped system) as an
//! Excalidraw-style scene that renders in chat and is saved as a reusable
//! artifact.
//!
//! The document is the artifact source, not a rendered PNG: the frontend lays
//! it out (so it stays readable at any width), and the same document can be
//! re-rendered, diffed and updated later. Schema introspection is read-only and
//! scoped to the project sandbox; artifact writes go through the same store as
//! every other artifact.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;
use walkdir::WalkDir;

use super::model::{ArtifactCreateInput, ArtifactUpdateInput};
use super::store;

pub const MAX_TABLES: usize = 60;
pub const MAX_TABLES_HARD: usize = 200;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiagramItem {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramNode {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<DiagramItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagramEdge {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// One diagram document. `kind = "database"` adds introspected `source`
/// metadata; a generic diagram uses the same nodes/edges shape.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiagramDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default)]
    pub nodes: Vec<DiagramNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<DiagramEdge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

pub fn node_id(table: &str) -> String {
    format!("table:{}", table.trim())
}

fn push_edge(
    edges: &mut Vec<DiagramEdge>,
    seen: &mut BTreeSet<(String, String)>,
    from: &str,
    to: &str,
    label: &str,
) {
    if !seen.insert((from.to_string(), to.to_string())) {
        return;
    }
    edges.push(DiagramEdge {
        from: from.to_string(),
        to: to.to_string(),
        label: Some(label.to_string()),
    });
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

// -- SQLite introspection ------------------------------------------------------

/// Read tables, columns and foreign keys from an open SQLite connection.
/// Read-only queries only; `sqlite_*` interna are skipped and the table count is
/// bounded so a huge database cannot flood the model context.
pub fn introspect_sqlite_conn(
    conn: &Connection,
    max_tables: usize,
) -> Result<DiagramDocument, String> {
    let mut names = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master
                  WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
                  ORDER BY name",
            )
            .map_err(|error| error.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        for row in rows {
            names.push(row.map_err(|error| error.to_string())?);
        }
    }
    let total = names.len();
    names.truncate(max_tables.max(1));

    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut seen = BTreeSet::new();
    for name in &names {
        let quoted = quote_ident(name);
        let mut items = Vec::new();
        {
            let mut stmt = conn
                .prepare(&format!("PRAGMA table_info({quoted})"))
                .map_err(|error| error.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(5)?,
                    ))
                })
                .map_err(|error| error.to_string())?;
            for row in rows {
                let (column, ty, not_null, pk) = row.map_err(|error| error.to_string())?;
                let mut badges = Vec::new();
                if pk > 0 {
                    badges.push("PK".to_string());
                }
                if not_null == 0 {
                    badges.push("null".to_string());
                }
                items.push(DiagramItem {
                    label: column,
                    meta: ty.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()),
                    badges,
                });
            }
        }
        {
            let mut stmt = conn
                .prepare(&format!("PRAGMA foreign_key_list({quoted})"))
                .map_err(|error| error.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                })
                .map_err(|error| error.to_string())?;
            for row in rows {
                let (parent, from_column, to_column) = row.map_err(|error| error.to_string())?;
                if let Some(item) = items.iter_mut().find(|item| item.label == from_column) {
                    if !item.badges.iter().any(|badge| badge == "FK") {
                        item.badges.push("FK".to_string());
                    }
                    if let Some(target) = to_column {
                        if !target.trim().is_empty() {
                            item.meta = Some(match item.meta.take() {
                                Some(meta) => format!("{meta} → {parent}.{target}"),
                                None => format!("→ {parent}.{target}"),
                            });
                        }
                    }
                }
                push_edge(
                    &mut edges,
                    &mut seen,
                    &node_id(&parent),
                    &node_id(name),
                    "1:N",
                );
            }
        }
        nodes.push(DiagramNode {
            id: node_id(name),
            label: name.clone(),
            items,
        });
    }

    let mut notes = Vec::new();
    if total > names.len() {
        notes.push(format!(
            "Showing {} of {total} tables; raise max_tables or introspect a narrower database.",
            names.len()
        ));
    }
    if nodes.is_empty() {
        notes.push("No user tables were found in this database.".to_string());
    }
    Ok(DiagramDocument {
        kind: Some("database".to_string()),
        nodes,
        edges,
        notes,
        ..DiagramDocument::default()
    })
}

/// Open a SQLite file read-only. A missing or non-SQLite file is a clear error,
/// never a silent empty diagram.
pub fn introspect_sqlite_file(path: &Path, max_tables: usize) -> Result<DiagramDocument, String> {
    if !path.is_file() {
        return Err(format!("Database '{}' was not found.", path.display()));
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| format!("Could not open '{}' read-only: {error}", path.display()))?;
    introspect_sqlite_conn(&conn, max_tables)
}

// -- SQL DDL parsing -----------------------------------------------------------

fn strip_sql_comments(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '-' && chars.peek() == Some(&'-') {
            for next in chars.by_ref() {
                if next == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut prev = '\0';
            for next in chars.by_ref() {
                if prev == '*' && next == '/' {
                    break;
                }
                prev = next;
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn split_top_level(body: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in body.chars() {
        if let Some(q) = quote {
            current.push(ch);
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                quote = Some(ch);
                current.push(ch);
            }
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            ',' if depth == 0 => {
                parts.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
}

fn clean_ident(raw: &str) -> String {
    raw.trim()
        .trim_matches(|ch| ch == '"' || ch == '`' || ch == '[' || ch == ']')
        .to_string()
}

/// Parse `CREATE TABLE` statements from DDL text. This is a pragmatic reader,
/// not a full SQL parser: it understands column definitions, inline
/// `PRIMARY KEY` / `REFERENCES`, and table-level `PRIMARY KEY` / `FOREIGN KEY`
/// constraints, and records anything it skipped as a note.
pub fn introspect_sql_text(sql: &str, max_tables: usize) -> DiagramDocument {
    let cleaned = strip_sql_comments(sql);
    let lowered = cleaned.to_lowercase();
    let mut nodes: Vec<DiagramNode> = Vec::new();
    let mut edges = Vec::new();
    let mut seen = BTreeSet::new();
    let mut notes = Vec::new();
    let mut cursor = 0;
    while let Some(position) = lowered[cursor..].find("create table") {
        let start = cursor + position + "create table".len();
        cursor = start;
        if nodes.len() >= max_tables {
            notes.push(format!("Only the first {max_tables} tables are drawn."));
            break;
        }
        let rest = &cleaned[start..];
        let after_if = rest.trim_start();
        let after_if = after_if
            .strip_prefix("if not exists")
            .map(str::trim_start)
            .unwrap_or(after_if);
        let Some(paren) = after_if.find('(') else {
            continue;
        };
        let name = clean_ident(after_if[..paren].trim().split('.').last().unwrap_or(""));
        if name.is_empty() {
            continue;
        }
        let body_start =
            start + (after_if.as_ptr() as usize - cleaned[start..].as_ptr() as usize) + paren + 1;
        let mut depth = 1i32;
        let mut end = body_start;
        for (offset, ch) in cleaned[body_start..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = body_start + offset;
                        break;
                    }
                }
                _ => {}
            }
        }
        cursor = end.max(cursor);
        let body = &cleaned[body_start..end];
        let mut items = Vec::new();
        let mut pk_columns: Vec<String> = Vec::new();
        let mut table_fk: Vec<(String, String, Option<String>)> = Vec::new();
        for part in split_top_level(body) {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lowered_part = trimmed.to_lowercase();
            if lowered_part.starts_with("primary key") {
                if let (Some(open), Some(close)) = (trimmed.find('('), trimmed.rfind(')')) {
                    for column in trimmed[open + 1..close].split(',') {
                        pk_columns.push(clean_ident(column));
                    }
                }
                continue;
            }
            if lowered_part.starts_with("foreign key") {
                if let Some(column) = trimmed
                    .find('(')
                    .and_then(|open| {
                        trimmed[open + 1..]
                            .find(')')
                            .map(|close| (open + 1, open + 1 + close))
                    })
                    .map(|(a, b)| clean_ident(&trimmed[a..b]))
                {
                    if let Some(referenced) = referenced_table(trimmed) {
                        table_fk.push((column, referenced.0, referenced.1));
                    }
                }
                continue;
            }
            if lowered_part.starts_with("constraint")
                || lowered_part.starts_with("unique")
                || lowered_part.starts_with("check")
            {
                continue;
            }
            let mut words = trimmed.split_whitespace();
            let Some(raw_name) = words.next() else {
                continue;
            };
            let column = clean_ident(raw_name);
            if column.is_empty() {
                continue;
            }
            let ty = words
                .next()
                .map(|word| {
                    // `VARCHAR(255)` is one token; the size is not part of the
                    // card label, and a trailing comma belongs to the next column.
                    let mut value = word.trim_matches(|c| c == ',' || c == ')').to_string();
                    if let Some(open) = value.find('(') {
                        value.truncate(open);
                    }
                    value
                })
                .filter(|value| !value.is_empty());
            let mut badges = Vec::new();
            if lowered_part.contains("primary key") {
                badges.push("PK".to_string());
            }
            if lowered_part.contains("not null") {
                badges.push("required".to_string());
            }
            if let Some((parent, target)) = referenced_table(trimmed) {
                badges.push("FK".to_string());
                push_edge(
                    &mut edges,
                    &mut seen,
                    &node_id(&parent),
                    &node_id(&name),
                    "1:N",
                );
                let _ = target;
            }
            items.push(DiagramItem {
                label: column,
                meta: ty,
                badges,
            });
        }
        for column in pk_columns {
            if let Some(item) = items.iter_mut().find(|item| item.label == column) {
                if !item.badges.iter().any(|badge| badge == "PK") {
                    item.badges.push("PK".to_string());
                }
            }
        }
        for (column, parent, _) in table_fk {
            if let Some(item) = items.iter_mut().find(|item| item.label == column) {
                if !item.badges.iter().any(|badge| badge == "FK") {
                    item.badges.push("FK".to_string());
                }
            }
            push_edge(
                &mut edges,
                &mut seen,
                &node_id(&parent),
                &node_id(&name),
                "1:N",
            );
        }
        if nodes.iter().any(|node| node.id == node_id(&name)) {
            continue;
        }
        nodes.push(DiagramNode {
            id: node_id(&name),
            label: name,
            items,
        });
    }
    if nodes.is_empty() {
        notes.push("No CREATE TABLE statements were found in this SQL.".to_string());
    }
    DiagramDocument {
        kind: Some("database".to_string()),
        nodes,
        edges,
        notes,
        ..DiagramDocument::default()
    }
}

/// `REFERENCES parent(column)` / `FOREIGN KEY (...) REFERENCES parent(column)`.
fn referenced_table(text: &str) -> Option<(String, Option<String>)> {
    let lowered = text.to_lowercase();
    let position = lowered.find("references")?;
    let rest = text[position + "references".len()..].trim_start();
    let mut parts = rest.splitn(2, |ch: char| ch.is_whitespace() || ch == '(');
    let parent = clean_ident(parts.next().unwrap_or(""));
    if parent.is_empty() {
        return None;
    }
    let target = rest
        .find('(')
        .and_then(|open| {
            rest[open + 1..]
                .find(')')
                .map(|close| (open + 1, open + 1 + close))
        })
        .map(|(a, b)| clean_ident(&rest[a..b]))
        .filter(|value| !value.is_empty());
    Some((parent, target))
}

// -- Document normalization ------------------------------------------------------

fn item_from(value: &Value) -> Option<DiagramItem> {
    if let Some(label) = value.as_str() {
        return Some(DiagramItem {
            label: label.to_string(),
            ..DiagramItem::default()
        });
    }
    let rec = value.as_object()?;
    let label = ["label", "name", "column", "title"]
        .iter()
        .find_map(|key| rec.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let badges = rec
        .get("badges")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .or_else(|| {
            rec.get("badge")
                .and_then(Value::as_str)
                .map(|badge| vec![badge.to_string()])
        })
        .unwrap_or_default();
    Some(DiagramItem {
        label: label.to_string(),
        meta: ["meta", "type", "detail"]
            .iter()
            .find_map(|key| rec.get(*key).and_then(Value::as_str))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        badges,
    })
}

fn node_from(value: &Value, index: usize) -> Option<DiagramNode> {
    let rec = value.as_object()?;
    let label = ["label", "name", "title", "id"]
        .iter()
        .find_map(|key| rec.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let id = ["id", "name"]
        .iter()
        .find_map(|key| rec.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("node-{}", index + 1));
    let raw_items = ["items", "columns", "fields"]
        .iter()
        .find_map(|key| rec.get(*key).and_then(Value::as_array));
    Some(DiagramNode {
        id,
        label: label.to_string(),
        items: raw_items
            .map(|rows| rows.iter().filter_map(item_from).collect())
            .unwrap_or_default(),
    })
}

/// Accept the document shapes models write (`nodes`/`edges`, `tables`/
/// `relations`) and canonicalize them to one document.
pub fn normalize_document(value: &Value) -> Result<DiagramDocument, String> {
    let rec = value
        .as_object()
        .ok_or_else(|| "A diagram document must be a JSON object.".to_string())?;
    let raw_nodes = ["nodes", "tables", "entities"]
        .iter()
        .find_map(|key| rec.get(*key).and_then(Value::as_array))
        .ok_or_else(|| "A diagram document needs a 'nodes' or 'tables' array.".to_string())?;
    let nodes: Vec<DiagramNode> = raw_nodes
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| node_from(entry, index))
        .collect();
    if nodes.is_empty() {
        return Err("The diagram document has no valid nodes.".to_string());
    }
    let raw_edges = ["edges", "relations", "links"]
        .iter()
        .find_map(|key| rec.get(*key).and_then(Value::as_array));
    let mut edges = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in raw_edges.into_iter().flatten() {
        let Some(edge_rec) = entry.as_object() else {
            continue;
        };
        let pick = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| edge_rec.get(*key).and_then(Value::as_str))
                .map(str::to_string)
        };
        let from = pick(&["from", "from_table", "source", "parent"]);
        let to = pick(&["to", "to_table", "target", "child"]);
        let (Some(from), Some(to)) = (from, to) else {
            continue;
        };
        let label = pick(&["label", "relation", "cardinality"]);
        if seen.insert((from.clone(), to.clone())) {
            edges.push(DiagramEdge { from, to, label });
        }
    }
    let pick_text = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| rec.get(*key).and_then(Value::as_str))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    Ok(DiagramDocument {
        kind: pick_text(&["kind"]),
        title: pick_text(&["title", "name"]),
        caption: pick_text(&["caption", "explanation", "summary"]),
        source: pick_text(&["source"]),
        nodes,
        edges,
        notes: rec
            .get("notes")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| row.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

// -- Database discovery ----------------------------------------------------------

fn is_database_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("db") | Some("sqlite") | Some("sqlite3")
    )
}

fn is_sql_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref(),
        Some("sql")
    )
}

/// Find candidate schema sources under the sandbox, skipping build and vendor
/// trees. Explicit paths win over discovery.
pub fn discover_sources(root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let walker = WalkDir::new(root)
        .max_depth(4)
        .into_iter()
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            entry.depth() == 0
                || !matches!(
                    name.as_str(),
                    "node_modules" | "target" | ".git" | "dist" | "build" | ".next" | "vendor"
                )
        });
    for entry in walker.flatten() {
        let path = entry.path();
        if entry.file_type().is_file() && (is_database_file(path) || is_sql_file(path)) {
            found.push(path.to_path_buf());
        }
    }
    found.sort();
    found
}

fn absolute_for(root: &Path, raw: &str) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

/// Resolve the schema source for this call. `sql` text wins, then an explicit
/// `database` path, then discovery under the sandbox. The result is always
/// inside the sandbox: a project tool never reads another project's database.
pub enum SchemaSource {
    Sqlite(PathBuf),
    Sql(String),
}

pub fn resolve_schema_source(
    root: &Path,
    database: Option<&str>,
    sql: Option<&str>,
) -> Result<SchemaSource, String> {
    if let Some(sql) = sql.map(str::trim).filter(|sql| !sql.is_empty()) {
        return Ok(SchemaSource::Sql(sql.to_string()));
    }
    let root_abs = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let explicit = database.map(str::trim).filter(|path| !path.is_empty());
    let chosen = match explicit {
        Some(raw) => absolute_for(&root_abs, raw),
        None => {
            let found = discover_sources(&root_abs);
            if found.is_empty() {
                return Err(
                    "No database found. Pass `database` (a .db/.sqlite file or a .sql file) or `sql` text."
                        .to_string(),
                );
            }
            found[0].clone()
        }
    };
    let canonical = chosen
        .canonicalize()
        .map_err(|_| format!("Database '{}' was not found.", chosen.display()))?;
    let root_text = root_abs.to_string_lossy().to_ascii_lowercase();
    let path_text = canonical.to_string_lossy().to_ascii_lowercase();
    if !path_text.starts_with(&root_text) {
        return Err("The database must live inside the project sandbox.".to_string());
    }
    if is_sql_file(&canonical) {
        let sql = std::fs::read_to_string(&canonical)
            .map_err(|error| format!("Could not read '{}': {error}", canonical.display()))?;
        return Ok(SchemaSource::Sql(sql));
    }
    if !is_database_file(&canonical) {
        return Err(format!(
            "'{}' is not a SQLite database or a .sql file.",
            canonical.display()
        ));
    }
    Ok(SchemaSource::Sqlite(canonical))
}

/// Introspect one schema source into a database document.
pub fn schema_document(
    root: &Path,
    database: Option<&str>,
    sql: Option<&str>,
    max_tables: usize,
) -> Result<DiagramDocument, String> {
    let max_tables = max_tables.clamp(1, MAX_TABLES_HARD);
    match resolve_schema_source(root, database, sql)? {
        SchemaSource::Sqlite(path) => {
            let mut doc = introspect_sqlite_file(&path, max_tables)?;
            doc.source = Some(path.display().to_string());
            Ok(doc)
        }
        SchemaSource::Sql(sql) => {
            let mut doc = introspect_sql_text(&sql, max_tables);
            doc.source = Some("inline SQL".to_string());
            Ok(doc)
        }
    }
}

// -- Chat + artifact output ------------------------------------------------------

/// The ```genui fence the agent's tool result carries into the transcript.
pub fn genui_fence(
    title: &str,
    document: Option<&DiagramDocument>,
    scene: Option<&Value>,
    artifact_id: Option<&str>,
) -> Result<String, String> {
    let mut block = serde_json::Map::new();
    block.insert("type".to_string(), json!("excalidraw"));
    block.insert("title".to_string(), json!(title));
    if let Some(document) = document {
        block.insert(
            "document".to_string(),
            serde_json::to_value(document).map_err(|error| error.to_string())?,
        );
        if let Some(caption) = document.caption.as_deref() {
            block.insert("caption".to_string(), json!(caption));
        }
    }
    if let Some(scene) = scene {
        block.insert("scene".to_string(), scene.clone());
    }
    if let Some(artifact_id) = artifact_id {
        block.insert("artifactId".to_string(), json!(artifact_id));
    }
    let payload = json!({ "blocks": [Value::Object(block)] });
    Ok(format!(
        "```genui\n{}\n```",
        serde_json::to_string_pretty(&payload).map_err(|error| error.to_string())?
    ))
}

/// Artifact source is either a card document or a raw Excalidraw scene.
fn source_text(
    document: Option<&DiagramDocument>,
    scene: Option<&Value>,
) -> Result<String, String> {
    if let Some(document) = document {
        return serde_json::to_string_pretty(document).map_err(|error| error.to_string());
    }
    if let Some(scene) = scene {
        return serde_json::to_string_pretty(scene).map_err(|error| error.to_string());
    }
    Err("Nothing to save: pass a `document`/`spec` or a `scene`.".to_string())
}

fn create_artifact(
    app: &AppHandle,
    title: &str,
    source: &str,
    project_dir: &str,
) -> Result<super::model::ArtifactDetail, String> {
    let conn = store::db_conn(app)?;
    store::create_artifact(
        &conn,
        ArtifactCreateInput {
            title: title.to_string(),
            artifact_type: "excalidraw".to_string(),
            renderer: "excalidraw".to_string(),
            source: source.to_string(),
            state: json!({}),
            project_dir: project_dir.to_string(),
            session_id: crate::swarm::tools::active_tool_session(),
            agent_id: crate::swarm::tools::active_agent_id(),
            dependencies: None,
            permissions: None,
            references: None,
        },
        store::current_time_ms(),
    )
}

fn update_artifact(
    app: &AppHandle,
    id: &str,
    title: Option<&str>,
    source: &str,
) -> Result<super::model::ArtifactDetail, String> {
    let conn = store::db_conn(app)?;
    store::update_artifact(
        &conn,
        id,
        ArtifactUpdateInput {
            title: title.map(str::to_string),
            source: Some(source.to_string()),
            ..ArtifactUpdateInput::default()
        },
        store::current_time_ms(),
    )
}

fn arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        args.get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    })
}

fn arg_u64(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

/// One diagram tool call.
///
/// ops: `introspect` (schema only), `database` (schema + artifact + chat
/// block), `create` (document or scene + artifact), `update` (new artifact
/// version), `get`, `list`.
pub fn execute_diagram_tool(
    app: &AppHandle,
    args: &Value,
    sandbox_root: &str,
) -> Result<String, String> {
    let op = arg_str(args, &["op"]).unwrap_or("create");
    let root = PathBuf::from(sandbox_root);
    let project_dir =
        crate::swarm::tools::active_project_root().unwrap_or_else(|| sandbox_root.to_string());
    let max_tables = arg_u64(args, "max_tables").unwrap_or(MAX_TABLES as u64) as usize;
    match op {
        "introspect" => {
            let document = schema_document(
                &root,
                arg_str(args, &["database", "db", "path"]),
                arg_str(args, &["sql", "ddl"]),
                max_tables,
            )?;
            serde_json::to_string_pretty(&document).map_err(|error| error.to_string())
        }
        "database" => {
            let mut document = schema_document(
                &root,
                arg_str(args, &["database", "db", "path"]),
                arg_str(args, &["sql", "ddl"]),
                max_tables,
            )?;
            let title = arg_str(args, &["title", "name"])
                .map(str::to_string)
                .unwrap_or_else(|| match document.source.as_deref() {
                    Some(source) => format!(
                        "Database · {}",
                        source.rsplit(['/', '\\']).next().unwrap_or(source)
                    ),
                    None => "Database diagram".to_string(),
                });
            if let Some(explanation) = arg_str(args, &["explanation", "caption", "summary"]) {
                document.caption = Some(explanation.to_string());
            }
            document.title = Some(title.clone());
            let source = source_text(Some(&document), None)?;
            let detail = match arg_str(args, &["artifact_id", "id"]) {
                Some(id) => update_artifact(app, id, Some(&title), &source)?,
                None => create_artifact(app, &title, &source, &project_dir)?,
            };
            let fence = genui_fence(&title, Some(&document), None, Some(&detail.id))?;
            Ok(format!(
                "{fence}\n\nSaved as artifact {} (v{}) · {} nodes, {} links.",
                detail.id,
                detail.version,
                document.nodes.len(),
                document.edges.len()
            ))
        }
        "create" => {
            let document = args
                .get("document")
                .or_else(|| args.get("spec"))
                .map(normalize_document)
                .transpose()?;
            let scene = args.get("scene").cloned();
            if document.is_none() && scene.is_none() {
                return Err("diagram create needs a `document`/`spec` or a `scene`.".to_string());
            }
            let title = arg_str(args, &["title", "name"])
                .map(str::to_string)
                .or_else(|| document.as_ref().and_then(|doc| doc.title.clone()))
                .unwrap_or_else(|| "Diagram".to_string());
            let source = source_text(document.as_ref(), scene.as_ref())?;
            let detail = create_artifact(app, &title, &source, &project_dir)?;
            let fence = genui_fence(&title, document.as_ref(), scene.as_ref(), Some(&detail.id))?;
            Ok(format!(
                "{fence}\n\nSaved as artifact {} (v{}).",
                detail.id, detail.version
            ))
        }
        "update" => {
            let id = arg_str(args, &["artifact_id", "id"])
                .ok_or_else(|| "diagram update needs an artifact_id.".to_string())?;
            let document = args
                .get("document")
                .or_else(|| args.get("spec"))
                .map(normalize_document)
                .transpose()?;
            let scene = args.get("scene").cloned();
            let title = arg_str(args, &["title"]).map(str::to_string);
            let source = source_text(document.as_ref(), scene.as_ref())?;
            let detail = update_artifact(app, id, title.as_deref(), &source)?;
            let fence = genui_fence(
                title.as_deref().unwrap_or(&detail.title),
                document.as_ref(),
                scene.as_ref(),
                Some(&detail.id),
            )?;
            Ok(format!(
                "{fence}\n\nUpdated artifact {} to v{}.",
                detail.id, detail.version
            ))
        }
        "get" => {
            let id = arg_str(args, &["artifact_id", "id"])
                .ok_or_else(|| "diagram get needs an artifact_id.".to_string())?;
            let conn = store::db_conn(app)?;
            let detail = store::get_artifact(&conn, id)?;
            let parsed: Value = serde_json::from_str(&detail.source).unwrap_or(Value::Null);
            let document = normalize_document(&parsed).ok();
            let scene = if document.is_none() && !parsed.is_null() {
                Some(parsed)
            } else {
                None
            };
            let fence = genui_fence(
                &detail.title,
                document.as_ref(),
                scene.as_ref(),
                Some(&detail.id),
            )?;
            Ok(format!(
                "{fence}\n\nArtifact {} · v{}.",
                detail.id, detail.version
            ))
        }
        "list" => {
            let conn = store::db_conn(app)?;
            let dir = arg_str(args, &["dir", "project_dir"]).unwrap_or(&project_dir);
            let rows = store::list_artifacts(&conn, Some(dir), Some("excalidraw"), None, None)?;
            let rows: Vec<Value> = rows
                .into_iter()
                .map(|row| {
                    json!({
                        "id": row.id,
                        "title": row.title,
                        "version": row.version,
                        "updated_at_ms": row.updated_at_ms,
                    })
                })
                .collect();
            Ok(serde_json::to_string_pretty(&rows).map_err(|error| error.to_string())?)
        }
        other => Err(format!("Unknown diagram op '{other}'.")),
    }
}

/// Summarize a schema in one plain sentence for the tool one-liner.
pub fn schema_summary(document: &DiagramDocument) -> String {
    format!(
        "{} tables · {} relations",
        document.nodes.len(),
        document.edges.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_text_parses_tables_columns_and_foreign_keys() {
        let doc = introspect_sql_text(
            "-- the app schema\n
             CREATE TABLE orgs (
               id INTEGER PRIMARY KEY,
               name TEXT NOT NULL
             );
             CREATE TABLE users (
               id INTEGER PRIMARY KEY,
               org_id INTEGER REFERENCES orgs(id),
               email TEXT NOT NULL
             );
             CREATE TABLE posts (
               id INTEGER PRIMARY KEY,
               author_id INTEGER,
               FOREIGN KEY (author_id) REFERENCES users(id)
             );",
            60,
        );
        assert_eq!(doc.kind.as_deref(), Some("database"));
        let labels: Vec<&str> = doc.nodes.iter().map(|node| node.label.as_str()).collect();
        assert_eq!(labels, vec!["orgs", "users", "posts"]);
        let users = doc.nodes.iter().find(|node| node.label == "users").unwrap();
        assert!(users
            .items
            .iter()
            .any(|item| item.label == "id" && item.badges.iter().any(|b| b == "PK")));
        assert!(users
            .items
            .iter()
            .any(|item| item.label == "org_id" && item.badges.iter().any(|b| b == "FK")));
        assert!(doc
            .edges
            .iter()
            .any(|edge| edge.from == "table:orgs" && edge.to == "table:users"));
        assert!(doc
            .edges
            .iter()
            .any(|edge| edge.from == "table:users" && edge.to == "table:posts"));
    }

    #[test]
    fn sqlite_introspection_reads_tables_columns_and_foreign_keys() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE orgs (id INTEGER PRIMARY KEY, name TEXT);
             CREATE TABLE members (
               id INTEGER PRIMARY KEY,
               org_id INTEGER NOT NULL REFERENCES orgs(id),
               role TEXT
             );
             CREATE TABLE ignored (id INTEGER);",
        )
        .unwrap();
        let doc = introspect_sqlite_conn(&conn, 2).unwrap();
        assert_eq!(doc.nodes.len(), 2);
        assert!(doc.notes.iter().any(|note| note.contains("Showing 2 of 3")));
        let members = doc
            .nodes
            .iter()
            .find(|node| node.label == "members")
            .unwrap();
        let fk = members
            .items
            .iter()
            .find(|item| item.label == "org_id")
            .unwrap();
        assert!(fk.badges.iter().any(|badge| badge == "FK"));
        assert!(doc
            .edges
            .iter()
            .any(|edge| edge.from == "table:orgs" && edge.to == "table:members"));
    }

    #[test]
    fn a_document_accepts_tables_and_relations_aliases() {
        let doc = normalize_document(&json!({
            "title": "App",
            "tables": [
                { "name": "sessions", "columns": ["id", { "name": "title", "type": "TEXT" }] },
                { "name": "messages", "columns": [{ "name": "session_id", "type": "TEXT" }] }
            ],
            "relations": [{ "from_table": "sessions", "to_table": "messages", "label": "1:N" }]
        }))
        .unwrap();
        assert_eq!(doc.title.as_deref(), Some("App"));
        assert_eq!(doc.nodes.len(), 2);
        assert_eq!(doc.nodes[0].items.len(), 2);
        assert_eq!(doc.edges.len(), 1);
        assert_eq!(doc.edges[0].label.as_deref(), Some("1:N"));
    }

    #[test]
    fn the_chat_block_is_a_genui_fence_with_the_document_and_artifact() {
        let doc = introspect_sql_text("CREATE TABLE a (id INTEGER PRIMARY KEY);", 10);
        let fence = genui_fence("A diagram", Some(&doc), None, Some("art-123")).unwrap();
        assert!(fence.starts_with("```genui"));
        assert!(fence.ends_with("```"));
        let body = fence
            .trim_start_matches("```genui")
            .trim_end_matches("```")
            .trim();
        let parsed: Value = serde_json::from_str(body).unwrap();
        let block = &parsed["blocks"][0];
        assert_eq!(block["type"], "excalidraw");
        assert_eq!(block["artifactId"], "art-123");
        assert_eq!(block["document"]["nodes"][0]["label"], "a");
        assert_eq!(block["document"]["nodes"][0]["items"][0]["badges"][0], "PK");
    }

    #[test]
    fn an_empty_or_missing_source_is_a_clear_error() {
        // An empty directory, not the shared temp dir: other files there
        // would legitimately be discovered as schema sources.
        let root = std::env::temp_dir().join(format!(
            "aleph-diagram-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        assert!(resolve_schema_source(&root, None, Some("  ")).is_err());
        assert!(resolve_schema_source(&root, Some("missing.db"), None).is_err());
        let _ = std::fs::remove_dir_all(&root);
        assert!(introspect_sql_text("SELECT 1;", 10).nodes.is_empty());
    }
}
