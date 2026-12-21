//! SQLite persistence for the unified artifact registry (global DB) plus the
//! read-only legacy aggregation bridge.

use super::legacy;
use super::model::{
    is_legacy_id, merge_patch, normalize_dir, renderer_is_sandbox_allowed, validate_artifact_id,
    validate_dependencies, validate_link_relation, validate_optional_id_field,
    validate_permissions, validate_project_dir, validate_references, validate_renderer,
    validate_source, validate_state, validate_title, validate_type, ArtifactCreateInput,
    ArtifactDetail, ArtifactExecution, ArtifactLink, ArtifactSummary, ArtifactUpdateInput,
    ArtifactVersion,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use std::collections::HashSet;
use tauri::AppHandle;

const ARTIFACT_COLUMNS: &str = "id, project_dir, session_id, agent_id, title, type, renderer, \
    source, state_json, dependencies_json, permissions_json, references_json, version, \
    created_at_ms, updated_at_ms";

const VERSION_COLUMNS: &str = "id, artifact_id, version, title, type, renderer, source, \
    state_json, dependencies_json, permissions_json, references_json, created_at_ms";

const MAX_LIST_ROWS: i64 = 1000;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn uuid_id(prefix: &str) -> String {
    format!("{prefix}-{}", uuid::Uuid::new_v4())
}

/// Additive, idempotent schema creation in the user-global database.
pub fn ensure_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS artifacts (
           id TEXT PRIMARY KEY,
           project_dir TEXT NOT NULL DEFAULT '',
           session_id TEXT NOT NULL DEFAULT '',
           agent_id TEXT NOT NULL DEFAULT '',
           title TEXT NOT NULL,
           type TEXT NOT NULL,
           renderer TEXT NOT NULL,
           source TEXT NOT NULL DEFAULT '',
           state_json TEXT NOT NULL DEFAULT '{}',
           dependencies_json TEXT NOT NULL DEFAULT '[]',
           permissions_json TEXT NOT NULL DEFAULT '[\"read\"]',
           references_json TEXT NOT NULL DEFAULT '[]',
           version INTEGER NOT NULL DEFAULT 1,
           created_at_ms INTEGER NOT NULL,
           updated_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_artifacts_updated
           ON artifacts(updated_at_ms DESC);
         CREATE INDEX IF NOT EXISTS idx_artifacts_project
           ON artifacts(project_dir);
         CREATE TABLE IF NOT EXISTS artifact_versions (
           id TEXT PRIMARY KEY,
           artifact_id TEXT NOT NULL,
           version INTEGER NOT NULL,
           title TEXT NOT NULL,
           type TEXT NOT NULL,
           renderer TEXT NOT NULL,
           source TEXT NOT NULL DEFAULT '',
           state_json TEXT NOT NULL DEFAULT '{}',
           dependencies_json TEXT NOT NULL DEFAULT '[]',
           permissions_json TEXT NOT NULL DEFAULT '[\"read\"]',
           references_json TEXT NOT NULL DEFAULT '[]',
           created_at_ms INTEGER NOT NULL,
           UNIQUE(artifact_id, version)
         );
         CREATE INDEX IF NOT EXISTS idx_artifact_versions_artifact
           ON artifact_versions(artifact_id, version DESC);
         CREATE TABLE IF NOT EXISTS artifact_links (
           id TEXT PRIMARY KEY,
           from_artifact_id TEXT NOT NULL,
           to_artifact_id TEXT NOT NULL,
           relation TEXT NOT NULL DEFAULT 'related',
           created_at_ms INTEGER NOT NULL,
           UNIQUE(from_artifact_id, to_artifact_id, relation)
         );
         CREATE INDEX IF NOT EXISTS idx_artifact_links_from
           ON artifact_links(from_artifact_id);
         CREATE INDEX IF NOT EXISTS idx_artifact_links_to
           ON artifact_links(to_artifact_id);
         CREATE TABLE IF NOT EXISTS artifact_events (
           id TEXT PRIMARY KEY,
           artifact_id TEXT NOT NULL,
           kind TEXT NOT NULL,
           detail_json TEXT NOT NULL DEFAULT '{}',
           created_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_artifact_events_artifact
           ON artifact_events(artifact_id, created_at_ms DESC);",
    )
    .map_err(|error| format!("Could not initialize artifact tables: {error}"))
}

pub fn db_conn(app_handle: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app_handle)?;
    ensure_schema(&conn)?;
    Ok(conn)
}

fn parse_state(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| json!({}))
}

fn parse_strings(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

fn parse_references(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or_else(|_| json!([]))
}

fn encode_json<T: serde::Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| format!("Could not encode artifact JSON: {error}"))
}

struct StoredArtifact {
    id: String,
    project_dir: String,
    session_id: String,
    agent_id: String,
    title: String,
    artifact_type: String,
    renderer: String,
    source: String,
    state_json: String,
    dependencies_json: String,
    permissions_json: String,
    references_json: String,
    version: i64,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl StoredArtifact {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            project_dir: row.get(1)?,
            session_id: row.get(2)?,
            agent_id: row.get(3)?,
            title: row.get(4)?,
            artifact_type: row.get(5)?,
            renderer: row.get(6)?,
            source: row.get(7)?,
            state_json: row.get(8)?,
            dependencies_json: row.get(9)?,
            permissions_json: row.get(10)?,
            references_json: row.get(11)?,
            version: row.get(12)?,
            created_at_ms: row.get(13)?,
            updated_at_ms: row.get(14)?,
        })
    }

    fn detail(&self, versions_count: i64) -> ArtifactDetail {
        ArtifactDetail {
            id: self.id.clone(),
            project_dir: self.project_dir.clone(),
            session_id: self.session_id.clone(),
            agent_id: self.agent_id.clone(),
            title: self.title.clone(),
            artifact_type: self.artifact_type.clone(),
            renderer: self.renderer.clone(),
            version: self.version,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            read_only: false,
            legacy_source: None,
            source: self.source.clone(),
            state: parse_state(&self.state_json),
            dependencies: parse_strings(&self.dependencies_json),
            permissions: parse_strings(&self.permissions_json),
            references: parse_references(&self.references_json),
            versions_count,
        }
    }
}

fn load_stored(conn: &Connection, id: &str) -> Result<Option<StoredArtifact>, String> {
    let sql = format!("SELECT {ARTIFACT_COLUMNS} FROM artifacts WHERE id = ?1");
    conn.query_row(&sql, params![id], StoredArtifact::from_row)
        .optional()
        .map_err(|error| format!("Could not read artifact: {error}"))
}

fn insert_version_row(
    conn: &Connection,
    artifact_id: &str,
    version: i64,
    title: &str,
    artifact_type: &str,
    renderer: &str,
    source: &str,
    state_json: &str,
    dependencies_json: &str,
    permissions_json: &str,
    references_json: &str,
    created_at_ms: i64,
    ignore_existing: bool,
) -> Result<(), String> {
    let sql = if ignore_existing {
        "INSERT OR IGNORE INTO artifact_versions
         (id, artifact_id, version, title, type, renderer, source, state_json,
          dependencies_json, permissions_json, references_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
    } else {
        "INSERT INTO artifact_versions
         (id, artifact_id, version, title, type, renderer, source, state_json,
          dependencies_json, permissions_json, references_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
    };
    conn.execute(
        sql,
        params![
            uuid_id("ver"),
            artifact_id,
            version,
            title,
            artifact_type,
            renderer,
            source,
            state_json,
            dependencies_json,
            permissions_json,
            references_json,
            created_at_ms,
        ],
    )
    .map_err(|error| format!("Could not write artifact version: {error}"))?;
    Ok(())
}

fn insert_event(
    conn: &Connection,
    artifact_id: &str,
    kind: &str,
    detail: &Value,
    created_at_ms: i64,
) -> Result<(), String> {
    let detail_json = encode_json(detail)?;
    conn.execute(
        "INSERT INTO artifact_events (id, artifact_id, kind, detail_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            uuid_id("evt"),
            artifact_id,
            kind,
            detail_json,
            created_at_ms
        ],
    )
    .map_err(|error| format!("Could not write artifact event: {error}"))?;
    Ok(())
}

fn versions_count(conn: &Connection, artifact_id: &str) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM artifact_versions WHERE artifact_id = ?1",
        params![artifact_id],
        |row| row.get::<_, i64>(0),
    )
    .map_err(|error| format!("Could not count artifact versions: {error}"))
}

fn db_detail(conn: &Connection, id: &str) -> Result<ArtifactDetail, String> {
    let stored = load_stored(conn, id)?.ok_or_else(|| format!("Artifact not found: {id}"))?;
    let count = versions_count(conn, id)?;
    Ok(stored.detail(count))
}

fn legacy_roots(conn: &Connection, explicit: Option<&str>) -> Result<Vec<String>, String> {
    if let Some(dir) = explicit {
        legacy::remember_root(dir);
        return Ok(vec![dir.to_string()]);
    }
    let mut roots: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push = |dir: &str| {
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            return;
        }
        let key = normalize_dir(trimmed);
        if seen.insert(key) {
            roots.push(trimmed.to_string());
        }
    };
    for dir in legacy::remembered_roots() {
        push(&dir);
    }
    let mut stmt = conn
        .prepare("SELECT DISTINCT project_dir FROM artifacts WHERE project_dir <> ''")
        .map_err(|error| error.to_string())?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| error.to_string())?;
    for row in rows.flatten() {
        push(&row);
    }
    for project in crate::projects::load_all() {
        push(&project.path);
    }
    Ok(roots)
}

fn get_legacy_detail(conn: &Connection, id: &str) -> Result<ArtifactDetail, String> {
    let roots = legacy_roots(conn, None)?;
    for root in roots {
        if let Some(detail) = legacy::detail_for(&root, id) {
            return Ok(detail);
        }
    }
    Err(format!("Artifact not found: {id}"))
}

pub fn get_artifact(conn: &Connection, id: &str) -> Result<ArtifactDetail, String> {
    let id = validate_artifact_id(id)?;
    if is_legacy_id(&id) {
        return get_legacy_detail(conn, &id);
    }
    db_detail(conn, &id)
}

pub fn create_artifact(
    conn: &Connection,
    input: ArtifactCreateInput,
    now: i64,
) -> Result<ArtifactDetail, String> {
    let title = validate_title(&input.title)?;
    let artifact_type = validate_type(&input.artifact_type)?;
    let renderer = validate_renderer(&input.renderer, &artifact_type)?;
    let source = validate_source(&input.source)?;
    let state = validate_state(input.state)?;
    let project_dir = validate_project_dir(&input.project_dir)?;
    let session_id = validate_optional_id_field(input.session_id.as_deref(), "session_id")?;
    let agent_id = validate_optional_id_field(input.agent_id.as_deref(), "agent_id")?;
    let dependencies = validate_dependencies(input.dependencies.unwrap_or_default())?;
    let permissions = validate_permissions(input.permissions)?;
    let references = validate_references(input.references)?;

    let state_json = encode_json(&state)?;
    let dependencies_json = encode_json(&dependencies)?;
    let permissions_json = encode_json(&permissions)?;
    let references_json = encode_json(&references)?;
    let id = uuid_id("art");

    let tx = conn
        .unchecked_transaction()
        .map_err(|error| format!("Could not start artifact transaction: {error}"))?;
    tx.execute(
        "INSERT INTO artifacts
         (id, project_dir, session_id, agent_id, title, type, renderer, source,
          state_json, dependencies_json, permissions_json, references_json,
          version, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 1, ?13, ?13)",
        params![
            id,
            project_dir,
            session_id,
            agent_id,
            title,
            artifact_type,
            renderer,
            source,
            state_json,
            dependencies_json,
            permissions_json,
            references_json,
            now,
        ],
    )
    .map_err(|error| format!("Could not create artifact: {error}"))?;
    insert_version_row(
        &tx,
        &id,
        1,
        &title,
        &artifact_type,
        &renderer,
        &source,
        &state_json,
        &dependencies_json,
        &permissions_json,
        &references_json,
        now,
        false,
    )?;
    insert_event(
        &tx,
        &id,
        "created",
        &json!({ "version": 1, "title": title, "type": artifact_type }),
        now,
    )?;
    tx.commit()
        .map_err(|error| format!("Could not commit artifact: {error}"))?;
    db_detail(conn, &id)
}

pub fn update_artifact(
    conn: &Connection,
    id: &str,
    patch: ArtifactUpdateInput,
    now: i64,
) -> Result<ArtifactDetail, String> {
    let id = validate_artifact_id(id)?;
    if is_legacy_id(&id) {
        return Err("Legacy artifacts are read-only and cannot be updated.".to_string());
    }
    let current = load_stored(conn, &id)?.ok_or_else(|| format!("Artifact not found: {id}"))?;

    let title = match patch.title {
        Some(value) => validate_title(&value)?,
        None => current.title.clone(),
    };
    let artifact_type = match patch.artifact_type {
        Some(value) => validate_type(&value)?,
        None => current.artifact_type.clone(),
    };
    let renderer = match patch.renderer {
        Some(value) => validate_renderer(&value, &artifact_type)?,
        None => validate_renderer(&current.renderer, &artifact_type)?,
    };
    let source = match patch.source {
        Some(value) => validate_source(&value)?,
        None => current.source.clone(),
    };
    let state = match patch.state {
        Some(value) => validate_state(value)?,
        None => validate_state(parse_state(&current.state_json))?,
    };
    let project_dir = match patch.project_dir {
        Some(value) => validate_project_dir(&value)?,
        None => current.project_dir.clone(),
    };
    let session_id = match patch.session_id {
        Some(value) => validate_optional_id_field(Some(&value), "session_id")?,
        None => current.session_id.clone(),
    };
    let agent_id = match patch.agent_id {
        Some(value) => validate_optional_id_field(Some(&value), "agent_id")?,
        None => current.agent_id.clone(),
    };
    let dependencies = match patch.dependencies {
        Some(value) => validate_dependencies(value)?,
        None => validate_dependencies(parse_strings(&current.dependencies_json))?,
    };
    let permissions = match patch.permissions {
        Some(value) => validate_permissions(Some(value))?,
        None => validate_permissions(Some(parse_strings(&current.permissions_json)))?,
    };
    let references = match patch.references {
        Some(value) => validate_references(Some(value))?,
        None => validate_references(Some(parse_references(&current.references_json)))?,
    };

    let state_json = encode_json(&state)?;
    let dependencies_json = encode_json(&dependencies)?;
    let permissions_json = encode_json(&permissions)?;
    let references_json = encode_json(&references)?;
    let new_version = current.version + 1;
    let updated_at = now.max(current.updated_at_ms + 1);

    let tx = conn
        .unchecked_transaction()
        .map_err(|error| format!("Could not start artifact transaction: {error}"))?;
    // Keep the pre-update snapshot if a legacy/migrated row somehow lacks it.
    insert_version_row(
        &tx,
        &id,
        current.version,
        &current.title,
        &current.artifact_type,
        &current.renderer,
        &current.source,
        &current.state_json,
        &current.dependencies_json,
        &current.permissions_json,
        &current.references_json,
        current.updated_at_ms,
        true,
    )?;
    tx.execute(
        "UPDATE artifacts SET
           project_dir = ?1, session_id = ?2, agent_id = ?3, title = ?4, type = ?5,
           renderer = ?6, source = ?7, state_json = ?8, dependencies_json = ?9,
           permissions_json = ?10, references_json = ?11, version = ?12,
           updated_at_ms = ?13
         WHERE id = ?14",
        params![
            project_dir,
            session_id,
            agent_id,
            title,
            artifact_type,
            renderer,
            source,
            state_json,
            dependencies_json,
            permissions_json,
            references_json,
            new_version,
            updated_at,
            id,
        ],
    )
    .map_err(|error| format!("Could not update artifact: {error}"))?;
    insert_version_row(
        &tx,
        &id,
        new_version,
        &title,
        &artifact_type,
        &renderer,
        &source,
        &state_json,
        &dependencies_json,
        &permissions_json,
        &references_json,
        updated_at,
        false,
    )?;
    insert_event(
        &tx,
        &id,
        "updated",
        &json!({ "version": new_version, "previous_version": current.version }),
        updated_at,
    )?;
    tx.commit()
        .map_err(|error| format!("Could not commit artifact update: {error}"))?;
    db_detail(conn, &id)
}

pub fn patch_artifact(
    conn: &Connection,
    id: &str,
    patch: Value,
    now: i64,
) -> Result<ArtifactDetail, String> {
    let id = validate_artifact_id(id)?;
    if is_legacy_id(&id) {
        return Err("Legacy artifacts are read-only and cannot be patched.".to_string());
    }
    let current = load_stored(conn, &id)?.ok_or_else(|| format!("Artifact not found: {id}"))?;
    let Value::Object(map) = patch else {
        return Err("artifact_patch expects a JSON object patch.".to_string());
    };
    let allowed = [
        "title",
        "source",
        "renderer",
        "type",
        "state",
        "dependencies",
        "permissions",
        "references",
        // Accepted for forward compatibility with the UI contract; mode is
        // not persisted in the schema yet, so it is intentionally ignored.
        "mode",
    ];
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!(
                "Unsupported artifact patch key '{}'; allowed: {}.",
                key,
                allowed.join(", ")
            ));
        }
    }
    let mut update = ArtifactUpdateInput::default();
    if let Some(value) = map.get("title") {
        update.title = Some(
            value
                .as_str()
                .ok_or_else(|| "Patch 'title' must be a string.".to_string())?
                .to_string(),
        );
    }
    if let Some(value) = map.get("source") {
        update.source = Some(
            value
                .as_str()
                .ok_or_else(|| "Patch 'source' must be a string.".to_string())?
                .to_string(),
        );
    }
    if let Some(value) = map.get("renderer") {
        update.renderer = Some(
            value
                .as_str()
                .ok_or_else(|| "Patch 'renderer' must be a string.".to_string())?
                .to_string(),
        );
    }
    if let Some(value) = map.get("type") {
        update.artifact_type = Some(
            value
                .as_str()
                .ok_or_else(|| "Patch 'type' must be a string.".to_string())?
                .to_string(),
        );
    }
    if let Some(value) = map.get("state") {
        let current_state = parse_state(&current.state_json);
        update.state = Some(merge_patch(&current_state, value));
    }
    if let Some(value) = map.get("dependencies") {
        let deps: Vec<String> = serde_json::from_value(value.clone())
            .map_err(|_| "Patch 'dependencies' must be an array of strings.".to_string())?;
        update.dependencies = Some(deps);
    }
    if let Some(value) = map.get("permissions") {
        let perms: Vec<String> = serde_json::from_value(value.clone())
            .map_err(|_| "Patch 'permissions' must be an array of strings.".to_string())?;
        update.permissions = Some(perms);
    }
    if let Some(value) = map.get("references") {
        update.references = Some(value.clone());
    }
    update_artifact(conn, &id, update, now)
}

pub fn restore_artifact(
    conn: &Connection,
    id: &str,
    version: i64,
    now: i64,
) -> Result<ArtifactDetail, String> {
    let id = validate_artifact_id(id)?;
    if is_legacy_id(&id) {
        return Err("Legacy artifacts are read-only and cannot be restored.".to_string());
    }
    if version < 1 {
        return Err("Version must be >= 1.".to_string());
    }
    let sql = format!(
        "SELECT {VERSION_COLUMNS} FROM artifact_versions WHERE artifact_id = ?1 AND version = ?2"
    );
    let snapshot: Option<ArtifactVersion> = conn
        .query_row(&sql, params![id, version], version_from_row)
        .optional()
        .map_err(|error| format!("Could not read artifact version: {error}"))?;
    let snapshot = snapshot.ok_or_else(|| format!("Artifact '{id}' has no version {version}."))?;
    let update = ArtifactUpdateInput {
        title: Some(snapshot.title),
        artifact_type: Some(snapshot.artifact_type),
        renderer: Some(snapshot.renderer),
        source: Some(snapshot.source),
        state: Some(snapshot.state),
        dependencies: Some(snapshot.dependencies),
        permissions: Some(snapshot.permissions),
        references: Some(snapshot.references),
        ..Default::default()
    };
    let detail = update_artifact(conn, &id, update, now)?;
    let _ = insert_event(
        conn,
        &id,
        "restored",
        &json!({ "restored_from_version": version, "new_version": detail.version }),
        detail.updated_at_ms,
    );
    Ok(detail)
}

pub fn link_artifacts(
    conn: &Connection,
    from_id: &str,
    to_id: &str,
    relation: Option<&str>,
    now: i64,
) -> Result<ArtifactLink, String> {
    let from_id = validate_artifact_id(from_id)?;
    let to_id = validate_artifact_id(to_id)?;
    if is_legacy_id(&from_id) || is_legacy_id(&to_id) {
        return Err("Links can only be created between stored artifacts.".to_string());
    }
    if from_id == to_id {
        return Err("An artifact cannot be linked to itself.".to_string());
    }
    let relation = validate_link_relation(relation)?;
    let from =
        load_stored(conn, &from_id)?.ok_or_else(|| format!("Artifact not found: {from_id}"))?;
    load_stored(conn, &to_id)?.ok_or_else(|| format!("Artifact not found: {to_id}"))?;

    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM artifact_links
             WHERE from_artifact_id = ?1 AND to_artifact_id = ?2 AND relation = ?3",
            params![from_id, to_id, relation],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| format!("Could not check artifact link: {error}"))?;
    if existing.is_some() {
        return Err(format!(
            "Link already exists: {from_id} -[{relation}]-> {to_id}."
        ));
    }

    let mut dependencies = parse_strings(&from.dependencies_json);
    // Every link records the target in the source's dependency list as well
    // as its typed references array, so consumers that only read dependencies
    // still see the edge.
    if !dependencies.iter().any(|dep| dep == &to_id) {
        dependencies.push(to_id.clone());
    }
    let mut references = parse_references(&from.references_json);
    if !references.is_array() {
        references = json!([]);
    }
    let already_referenced = references
        .as_array()
        .map(|items| {
            items.iter().any(|item| {
                item.as_str() == Some(to_id.as_str())
                    || (item.get("artifact_id").and_then(|v| v.as_str()) == Some(to_id.as_str())
                        && item.get("relation").and_then(|v| v.as_str()) == Some(relation.as_str()))
            })
        })
        .unwrap_or(false);
    if !already_referenced {
        if let Some(items) = references.as_array_mut() {
            items.push(json!({ "artifact_id": to_id, "relation": relation }));
        }
    }

    let update = ArtifactUpdateInput {
        dependencies: Some(dependencies),
        references: Some(references),
        ..Default::default()
    };
    let updated = update_artifact(conn, &from_id, update, now)?;

    let link = ArtifactLink {
        id: uuid_id("link"),
        from_artifact_id: from_id.clone(),
        to_artifact_id: to_id.clone(),
        relation: relation.clone(),
        created_at_ms: now,
    };
    conn.execute(
        "INSERT INTO artifact_links
         (id, from_artifact_id, to_artifact_id, relation, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            link.id,
            link.from_artifact_id,
            link.to_artifact_id,
            link.relation,
            link.created_at_ms
        ],
    )
    .map_err(|error| format!("Could not create artifact link: {error}"))?;
    let _ = insert_event(
        conn,
        &from_id,
        "linked",
        &json!({ "to_artifact_id": to_id, "relation": relation, "version": updated.version }),
        now,
    );
    Ok(link)
}

fn version_from_row(row: &Row<'_>) -> rusqlite::Result<ArtifactVersion> {
    Ok(ArtifactVersion {
        id: row.get(0)?,
        artifact_id: row.get(1)?,
        version: row.get(2)?,
        title: row.get(3)?,
        artifact_type: row.get(4)?,
        renderer: row.get(5)?,
        source: row.get(6)?,
        state: parse_state(&row.get::<_, String>(7)?),
        dependencies: parse_strings(&row.get::<_, String>(8)?),
        permissions: parse_strings(&row.get::<_, String>(9)?),
        references: parse_references(&row.get::<_, String>(10)?),
        created_at_ms: row.get(11)?,
    })
}

pub fn versions_artifact(conn: &Connection, id: &str) -> Result<Vec<ArtifactVersion>, String> {
    let id = validate_artifact_id(id)?;
    if is_legacy_id(&id) {
        let detail = get_legacy_detail(conn, &id)?;
        return Ok(vec![ArtifactVersion {
            id: format!("legacy:{}", detail.id),
            artifact_id: detail.id,
            version: 1,
            title: detail.title,
            artifact_type: detail.artifact_type,
            renderer: detail.renderer,
            source: detail.source,
            state: detail.state,
            dependencies: detail.dependencies,
            permissions: detail.permissions,
            references: detail.references,
            created_at_ms: detail.created_at_ms,
        }]);
    }
    let sql = format!(
        "SELECT {VERSION_COLUMNS} FROM artifact_versions
         WHERE artifact_id = ?1 ORDER BY version DESC LIMIT 100"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|error| format!("Could not read artifact versions: {error}"))?;
    let rows = stmt
        .query_map(params![id], version_from_row)
        .map_err(|error| format!("Could not read artifact versions: {error}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|error| format!("Could not read artifact version: {error}"))?);
    }
    if out.is_empty() && load_stored(conn, &id)?.is_none() {
        return Err(format!("Artifact not found: {id}"));
    }
    Ok(out)
}

pub fn delete_artifact(conn: &Connection, id: &str) -> Result<bool, String> {
    let id = validate_artifact_id(id)?;
    if is_legacy_id(&id) {
        return Err("Legacy artifacts are read-only and cannot be deleted.".to_string());
    }
    let tx = conn
        .unchecked_transaction()
        .map_err(|error| format!("Could not start artifact transaction: {error}"))?;
    tx.execute(
        "DELETE FROM artifact_links WHERE from_artifact_id = ?1 OR to_artifact_id = ?1",
        params![id],
    )
    .map_err(|error| format!("Could not delete artifact links: {error}"))?;
    tx.execute(
        "DELETE FROM artifact_versions WHERE artifact_id = ?1",
        params![id],
    )
    .map_err(|error| format!("Could not delete artifact versions: {error}"))?;
    tx.execute(
        "DELETE FROM artifact_events WHERE artifact_id = ?1",
        params![id],
    )
    .map_err(|error| format!("Could not delete artifact events: {error}"))?;
    let removed = tx
        .execute("DELETE FROM artifacts WHERE id = ?1", params![id])
        .map_err(|error| format!("Could not delete artifact: {error}"))?;
    tx.commit()
        .map_err(|error| format!("Could not commit artifact delete: {error}"))?;
    Ok(removed > 0)
}

pub fn export_artifact(conn: &Connection, id: &str) -> Result<String, String> {
    let id = validate_artifact_id(id)?;
    let detail = get_artifact(conn, &id)?;
    let versions = if is_legacy_id(&id) {
        Vec::new()
    } else {
        versions_artifact(conn, &id)?
    };
    let bundle = json!({
        "version": 1,
        "exported_at_ms": now_ms(),
        "artifact": detail,
        "versions": versions,
    });
    encode_json(&bundle)
}

pub fn execute_artifact(
    conn: &Connection,
    id: &str,
    input: Option<Value>,
) -> Result<ArtifactExecution, String> {
    let id = validate_artifact_id(id)?;
    let detail = get_artifact(conn, &id)?;
    if is_legacy_id(&id) {
        let executable = matches!(detail.renderer.as_str(), "legacy-html" | "legacy-component");
        if !executable {
            return Err(format!(
                "Legacy artifact '{id}' is read-only and renderer '{}' cannot be executed in the sandbox.",
                detail.renderer
            ));
        }
    } else {
        let declared_execute = detail.permissions.iter().any(|p| p == "execute");
        if !declared_execute && !renderer_is_sandbox_allowed(&detail.renderer) {
            return Err(format!(
                "Artifact '{id}' does not declare the 'execute' permission and renderer '{}' is not a sandbox renderer.",
                detail.renderer
            ));
        }
        let _ = insert_event(
            conn,
            &id,
            "executed",
            &json!({ "mode": "sandbox", "renderer": detail.renderer }),
            now_ms(),
        );
    }
    Ok(ArtifactExecution {
        mode: "sandbox".to_string(),
        artifact_id: detail.id,
        renderer: detail.renderer,
        artifact_type: detail.artifact_type,
        source: detail.source,
        state: detail.state,
        permissions: detail.permissions,
        input: input.unwrap_or(Value::Null),
    })
}

// -- listing and filters ------------------------------------------------------

fn summary_matches(
    summary: &ArtifactSummary,
    type_filter: Option<&str>,
    renderer: Option<&str>,
    query: Option<&str>,
) -> bool {
    if let Some(filter) = type_filter
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
    {
        if !summary.artifact_type.eq_ignore_ascii_case(filter) {
            return false;
        }
    }
    if let Some(filter) = renderer
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
    {
        if !summary.renderer.eq_ignore_ascii_case(filter) {
            return false;
        }
    }
    if let Some(query) = query.map(str::trim).filter(|s| !s.is_empty()) {
        let needle = query.to_lowercase();
        let haystacks = [
            summary.id.as_str(),
            summary.title.as_str(),
            summary.artifact_type.as_str(),
            summary.renderer.as_str(),
            summary.project_dir.as_str(),
            summary.legacy_source.as_deref().unwrap_or(""),
        ];
        if !haystacks
            .iter()
            .any(|value| value.to_lowercase().contains(&needle))
        {
            return false;
        }
    }
    true
}

fn list_db_summaries(conn: &Connection) -> Result<Vec<ArtifactSummary>, String> {
    let sql = format!(
        "SELECT id, project_dir, session_id, agent_id, title, type, renderer, version,
                created_at_ms, updated_at_ms
         FROM artifacts
         ORDER BY updated_at_ms DESC, created_at_ms DESC, id ASC
         LIMIT {MAX_LIST_ROWS}"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|error| format!("Could not list artifacts: {error}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(ArtifactSummary {
                id: row.get(0)?,
                project_dir: row.get(1)?,
                session_id: row.get(2)?,
                agent_id: row.get(3)?,
                title: row.get(4)?,
                artifact_type: row.get(5)?,
                renderer: row.get(6)?,
                version: row.get(7)?,
                created_at_ms: row.get(8)?,
                updated_at_ms: row.get(9)?,
                read_only: false,
                legacy_source: None,
            })
        })
        .map_err(|error| format!("Could not list artifacts: {error}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|error| format!("Could not read artifact row: {error}"))?);
    }
    Ok(out)
}

pub fn list_artifacts(
    conn: &Connection,
    dir: Option<&str>,
    type_filter: Option<&str>,
    renderer: Option<&str>,
    query: Option<&str>,
) -> Result<Vec<ArtifactSummary>, String> {
    let all_db = list_db_summaries(conn)?;
    let all_db_ids: HashSet<String> = all_db.iter().map(|s| s.id.clone()).collect();
    let dir_key = dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_dir);

    let mut combined: Vec<ArtifactSummary> = all_db
        .into_iter()
        .filter(|summary| {
            if let Some(key) = &dir_key {
                if normalize_dir(&summary.project_dir) != *key {
                    return false;
                }
            }
            summary_matches(summary, type_filter, renderer, query)
        })
        .collect();

    let roots = legacy_roots(conn, dir.map(str::trim).filter(|s| !s.is_empty()))?;
    let mut legacy_seen: HashSet<String> = HashSet::new();
    for root in roots {
        for summary in legacy::collect_summaries(&root) {
            if all_db_ids.contains(&summary.id) || !legacy_seen.insert(summary.id.clone()) {
                continue;
            }
            if !summary_matches(&summary, type_filter, renderer, query) {
                continue;
            }
            combined.push(summary);
        }
    }

    combined.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    combined.truncate(MAX_LIST_ROWS as usize);
    Ok(combined)
}

/// Current time helper for command wrappers.
pub fn current_time_ms() -> i64 {
    now_ms()
}
