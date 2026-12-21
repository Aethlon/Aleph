//! Universal Artifact runtime and registry.
//!
//! Artifacts are durable, versioned descriptions of agent-created surfaces
//! (canvas, prototype, visualization, notebook, workflow, tool, document,
//! custom). Metadata, source, state and version snapshots live in additive
//! global SQLite tables; legacy on-disk prototypes, components and markdown
//! documents are aggregated read-only alongside them.
//!
//! Execution is deliberately *not* performed in the Rust host. `artifact_execute`
//! validates permissions and returns a sandbox descriptor for the frontend's
//! sandboxed iframe; it never exposes host filesystem, network or credentials.

pub mod diagram;
pub mod legacy;
pub mod model;
pub mod store;

#[cfg(test)]
mod tests;

use model::{
    ArtifactCreateInput, ArtifactDetail, ArtifactExecution, ArtifactLink, ArtifactSummary,
    ArtifactUpdateInput, ArtifactVersion,
};
use serde::Serialize;
use serde_json::Value;
use tauri::AppHandle;

// -- Tauri commands -----------------------------------------------------------

#[tauri::command]
pub fn artifact_list(
    app_handle: AppHandle,
    dir: Option<String>,
    type_filter: Option<String>,
    renderer: Option<String>,
    query: Option<String>,
) -> Result<Vec<ArtifactSummary>, String> {
    let conn = store::db_conn(&app_handle)?;
    store::list_artifacts(
        &conn,
        dir.as_deref(),
        type_filter.as_deref(),
        renderer.as_deref(),
        query.as_deref(),
    )
}

#[tauri::command]
pub fn artifact_get(app_handle: AppHandle, id: String) -> Result<ArtifactDetail, String> {
    let conn = store::db_conn(&app_handle)?;
    store::get_artifact(&conn, &id)
}

#[tauri::command]
pub fn artifact_create(
    app_handle: AppHandle,
    input: ArtifactCreateInput,
) -> Result<ArtifactDetail, String> {
    let conn = store::db_conn(&app_handle)?;
    store::create_artifact(&conn, input, store::current_time_ms())
}

#[tauri::command]
pub fn artifact_update(
    app_handle: AppHandle,
    id: String,
    patch: ArtifactUpdateInput,
) -> Result<ArtifactDetail, String> {
    let conn = store::db_conn(&app_handle)?;
    store::update_artifact(&conn, &id, patch, store::current_time_ms())
}

#[tauri::command]
pub fn artifact_patch(
    app_handle: AppHandle,
    id: String,
    patch: Value,
) -> Result<ArtifactDetail, String> {
    let conn = store::db_conn(&app_handle)?;
    store::patch_artifact(&conn, &id, patch, store::current_time_ms())
}

#[tauri::command]
pub fn artifact_link(
    app_handle: AppHandle,
    from_id: String,
    to_id: String,
    relation: Option<String>,
) -> Result<ArtifactLink, String> {
    let conn = store::db_conn(&app_handle)?;
    store::link_artifacts(
        &conn,
        &from_id,
        &to_id,
        relation.as_deref(),
        store::current_time_ms(),
    )
}

#[tauri::command]
pub fn artifact_export(app_handle: AppHandle, id: String) -> Result<String, String> {
    let conn = store::db_conn(&app_handle)?;
    store::export_artifact(&conn, &id)
}

#[tauri::command]
pub fn artifact_restore(
    app_handle: AppHandle,
    id: String,
    version: i64,
) -> Result<ArtifactDetail, String> {
    let conn = store::db_conn(&app_handle)?;
    store::restore_artifact(&conn, &id, version, store::current_time_ms())
}

#[tauri::command]
pub fn artifact_versions(
    app_handle: AppHandle,
    id: String,
) -> Result<Vec<ArtifactVersion>, String> {
    let conn = store::db_conn(&app_handle)?;
    store::versions_artifact(&conn, &id)
}

#[tauri::command]
pub fn artifact_delete(app_handle: AppHandle, id: String) -> Result<bool, String> {
    let conn = store::db_conn(&app_handle)?;
    store::delete_artifact(&conn, &id)
}

#[tauri::command]
pub fn artifact_execute(
    app_handle: AppHandle,
    id: String,
    input: Option<Value>,
) -> Result<ArtifactExecution, String> {
    let conn = store::db_conn(&app_handle)?;
    store::execute_artifact(&conn, &id, input)
}

// -- Model tool dispatch ------------------------------------------------------

pub const ARTIFACT_TOOL_NAMES: &[&str] = &[
    "artifact_create",
    "artifact_update",
    "artifact_patch",
    "artifact_inspect",
    "artifact_list",
    "artifact_link",
    "artifact_export",
    "artifact_restore",
    "artifact_execute",
];

pub fn is_artifact_tool(name: &str) -> bool {
    ARTIFACT_TOOL_NAMES.contains(&name)
}

fn to_json<T: Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value)
        .map_err(|error| format!("Could not encode artifact output: {error}"))
}

fn arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(value) = args.get(*key).and_then(|v| v.as_str()) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn required_str(args: &Value, keys: &[&str], label: &str) -> Result<String, String> {
    arg_str(args, keys)
        .map(str::to_string)
        .ok_or_else(|| format!("'{label}' is required."))
}

/// Execute one deferred artifact tool call for the model. Outputs are JSON
/// strings; `artifact_execute` only returns a sandbox descriptor.
pub fn execute_artifact_tool(
    app_handle: &AppHandle,
    name: &str,
    args: &Value,
    session_id: Option<&str>,
    agent_id: Option<&str>,
) -> Result<String, String> {
    let conn = store::db_conn(app_handle)?;
    match name {
        "artifact_create" => {
            let mut input: ArtifactCreateInput = serde_json::from_value(args.clone())
                .map_err(|error| format!("Invalid artifact_create arguments: {error}"))?;
            if input
                .session_id
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                input.session_id = session_id.map(str::to_string);
            }
            if input
                .agent_id
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                input.agent_id = agent_id.map(str::to_string);
            }
            let detail = store::create_artifact(&conn, input, store::current_time_ms())?;
            to_json(&detail)
        }
        "artifact_update" => {
            let id = required_str(args, &["id", "artifact_id"], "id")?;
            let patch_value = if let Some(patch) = args.get("patch") {
                if !patch.is_object() {
                    return Err("artifact_update 'patch' must be an object.".to_string());
                }
                patch.clone()
            } else {
                let mut map = args
                    .as_object()
                    .cloned()
                    .ok_or_else(|| "artifact_update arguments must be an object.".to_string())?;
                map.remove("id");
                map.remove("artifact_id");
                Value::Object(map)
            };
            let patch: ArtifactUpdateInput = serde_json::from_value(patch_value)
                .map_err(|error| format!("Invalid artifact_update patch: {error}"))?;
            let detail = store::update_artifact(&conn, &id, patch, store::current_time_ms())?;
            to_json(&detail)
        }
        "artifact_patch" => {
            let id = required_str(args, &["id", "artifact_id"], "id")?;
            let patch = args
                .get("patch")
                .or_else(|| args.get("merge_patch"))
                .cloned()
                .ok_or_else(|| "artifact_patch requires a 'patch' object.".to_string())?;
            let detail = store::patch_artifact(&conn, &id, patch, store::current_time_ms())?;
            to_json(&detail)
        }
        "artifact_inspect" => {
            let id = required_str(args, &["id", "artifact_id"], "id")?;
            let detail = store::get_artifact(&conn, &id)?;
            to_json(&detail)
        }
        "artifact_list" => {
            let dir = arg_str(args, &["dir", "project_dir"]);
            let type_filter = arg_str(args, &["type", "type_filter"]);
            let renderer = arg_str(args, &["renderer"]);
            let query = arg_str(args, &["query", "search"]);
            let summaries = store::list_artifacts(&conn, dir, type_filter, renderer, query)?;
            to_json(&summaries)
        }
        "artifact_link" => {
            let from_id = required_str(args, &["from_id", "from", "from_artifact_id"], "from_id")?;
            let to_id = required_str(args, &["to_id", "to", "to_artifact_id"], "to_id")?;
            let relation = arg_str(args, &["relation"]);
            let link =
                store::link_artifacts(&conn, &from_id, &to_id, relation, store::current_time_ms())?;
            to_json(&link)
        }
        "artifact_export" => {
            let id = required_str(args, &["id", "artifact_id"], "id")?;
            store::export_artifact(&conn, &id)
        }
        "artifact_restore" => {
            let id = required_str(args, &["id", "artifact_id"], "id")?;
            let version = args
                .get("version")
                .and_then(|v| v.as_i64())
                .ok_or_else(|| "artifact_restore requires an integer 'version'.".to_string())?;
            let detail = store::restore_artifact(&conn, &id, version, store::current_time_ms())?;
            to_json(&detail)
        }
        "artifact_execute" => {
            let id = required_str(args, &["id", "artifact_id"], "id")?;
            let input = args.get("input").cloned();
            let execution = store::execute_artifact(&conn, &id, input)?;
            to_json(&execution)
        }
        other => Err(format!("Unknown artifact tool '{other}'.")),
    }
}
