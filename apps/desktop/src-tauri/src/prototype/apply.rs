//! `prototype.patch.apply`: revalidate, back up, replace atomically, announce.
//!
//! This is the only Prototype tool that mutates source. It refuses unless every
//! precondition recorded by the planner still holds: the whole-file hash, each
//! edit's byte range and old text, and the resulting after-hash. A recoverable
//! copy is written under `.haru/prototype/backups/` before the file is touched.

use serde::{Deserialize, Serialize};

use super::plan::load_plan;
use super::{atomic_write, component_file, hash_file, read_source, sha256_hex, write_backup};

/// What an apply did, for the model and for the UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApplyResult {
    pub applied: bool,
    pub plan_id: String,
    pub component_id: String,
    pub file: String,
    /// The edited file relative to the project root, for the run loop's
    /// component detection and history.
    pub project_path: String,
    pub before_hash: String,
    pub after_hash: String,
    /// The recoverable copy of the pre-apply file.
    pub backup: String,
    pub diff: String,
}

/// Apply one persisted plan. The caller (the normal tool permission gate) has
/// already decided whether the write is allowed.
pub fn apply_patch(project_dir: &str, plan_id: &str) -> Result<ApplyResult, String> {
    let plan = load_plan(project_dir, plan_id)?;
    let path = component_file(project_dir, &plan.component_id, &plan.file)?;
    let content = read_source(&path)?;
    let before_hash = sha256_hex(content.as_bytes());
    if before_hash != plan.before_hash {
        return Err(format!(
            "Hash mismatch: plan {plan_id} was made for {}, but {} is now {}. Re-read the file and re-plan.",
            plan.before_hash, plan.file, before_hash
        ));
    }

    let mut edits = plan.edits.clone();
    edits.sort_by_key(|edit| edit.start);
    for (index, edit) in edits.iter().enumerate() {
        if edit.end > content.len() || edit.start >= edit.end {
            return Err(format!(
                "Plan edit {} has an out-of-range span; re-plan",
                index + 1
            ));
        }
        if content.get(edit.start..edit.end) != Some(edit.old_text.as_str()) {
            return Err(format!(
                "Plan edit {} (line {}) no longer matches the file; re-plan",
                index + 1,
                edit.line
            ));
        }
        if let Some(next) = edits.get(index + 1) {
            if edit.end > next.start {
                return Err("Plan edits overlap; re-plan".to_string());
            }
        }
    }

    let mut after = content.clone();
    for edit in edits.iter().rev() {
        after.replace_range(edit.start..edit.end, &edit.new_text);
    }
    let after_hash = sha256_hex(after.as_bytes());
    if after_hash != plan.after_hash {
        return Err(format!(
            "Plan {plan_id} is inconsistent: applying its edits produced {after_hash}, not {}. Re-plan.",
            plan.after_hash
        ));
    }

    // Back up first: the hash check above makes the window small, but a crash
    // between backup and write must leave a recoverable copy either way.
    let backup = write_backup(
        project_dir,
        &plan.plan_id,
        &path,
        &plan.file,
        &before_hash,
        &plan.component_id,
    )?;

    // Re-check the hash after the backup copy, in case something changed while
    // it was written.
    let current = hash_file(&path)?;
    if current != plan.before_hash {
        return Err(format!(
            "Hash mismatch after backup: {} changed to {current}. Nothing was applied.",
            plan.file
        ));
    }
    atomic_write(&path, &after)?;

    let component = crate::components::read(project_dir, &plan.component_id).ok();
    let payload = match &component {
        Some(component) => serde_json::json!({
            "id": component.info.id,
            "name": component.info.name,
            "path": plan.file,
            "visible": true,
        }),
        None => serde_json::json!({
            "id": plan.component_id,
            "name": plan.component_id.replace('-', " "),
            "path": plan.file,
            "visible": false,
        }),
    };
    crate::event_bus::publish(crate::events::COMPONENT_SAVED, payload);

    let project_path = super::project_root(project_dir)
        .ok()
        .and_then(|root| {
            path.strip_prefix(root)
                .ok()
                .map(|value| value.to_path_buf())
        })
        .map(|value| value.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|| plan.file.clone());

    Ok(ApplyResult {
        applied: true,
        plan_id: plan.plan_id,
        component_id: plan.component_id,
        file: plan.file,
        project_path,
        before_hash,
        after_hash,
        backup: backup.to_string_lossy().replace('\\', "/"),
        diff: plan.diff,
    })
}
