//! User-editable instruction overrides for HARU's main agent and sub-agents.
//!
//! Stored in `<project>/.haru/instructions.json` when a project directory is
//! active, with fallback to `<appDataDir>/agent-instructions.json` so global
//! instructions apply even before a project file is created.
//!
//! This module is also the entry point of the layered instruction engine:
//!
//! - [`layer`] - the L0-L8 authority model and snapshot/delta types;
//! - [`compiler`] - precedence, dedupe, hashing, untrusted-content quarantine;
//! - [`cache`] - content-addressed snapshot reuse;
//! - [`updates`] - incremental update entry points;
//! - [`sources`] - `AGENTS.md`, `.haru/rules` and design-rule loading.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

pub mod cache;
pub mod compiler;
pub mod durable;
pub mod layer;
pub mod sources;
pub mod updates;

pub use cache::{CompiledInstructions, SnapshotCache};
pub use compiler::InstructionCompiler;
pub use layer::{
    InstructionDelta, InstructionLayer, InstructionSnapshot, InstructionSource, LayerSnapshot,
};
pub use updates::{InstructionUpdate, InstructionUpdateOutcome};

static SHARED_INSTRUCTION_CACHE: once_cell::sync::Lazy<Arc<SnapshotCache>> =
    once_cell::sync::Lazy::new(|| Arc::new(SnapshotCache::new(128)));

/// Process-wide snapshot cache. Compilers that share it also share revision
/// identities, so an unchanged prompt is one `Arc` clone across the process.
pub fn shared_cache() -> Arc<SnapshotCache> {
    Arc::clone(&SHARED_INSTRUCTION_CACHE)
}

/// Compile the project's on-disk instruction sources (`AGENTS.md`,
/// `.haru/rules`, design rules, global preferences) into one revisioned
/// snapshot.
pub fn compile_project_instructions(dir: &str) -> CompiledInstructions {
    let mut compiler = InstructionCompiler::with_cache(shared_cache());
    for (source, text) in sources::load(dir) {
        compiler.set(source, text);
    }
    compiler.compile()
}

pub(super) type InstructionFingerprints = BTreeMap<String, String>;

/// Fingerprint keys for the compiled snapshot identity. They live in the same
/// map (and therefore the same `harness_thread_instruction_state` row) as the
/// on-disk source hashes, so a thread's instruction baseline records *which
/// revision* was applied, not only which files existed.
const SNAPSHOT_REVISION_KEY: &str = "ark.snapshot.revision";
const SNAPSHOT_TOTAL_HASH_KEY: &str = "ark.snapshot.total_hash";
const SNAPSHOT_LAYER_PREFIX: &str = "ark.layer.";

/// Read-only accessors for the snapshot identity keys, so the marker writer
/// and the compiler cannot drift apart on the string.
pub(super) fn snapshot_revision_key() -> &'static str {
    SNAPSHOT_REVISION_KEY
}

pub(super) fn snapshot_total_hash_key() -> &'static str {
    SNAPSHOT_TOTAL_HASH_KEY
}

/// Merge a compiled snapshot's revision, total hash and per-layer hashes into
/// the fingerprints persisted for a thread.
///
/// Layer ids already carry their `L<n>` rank, so the marker delta names the
/// authority layer that actually moved. Only hashes are stored: the layer text
/// stays in the content-addressed [`SnapshotCache`], never duplicated into the
/// thread state.
pub(super) fn snapshot_fingerprints(compiled: &CompiledInstructions) -> InstructionFingerprints {
    let mut fingerprints = InstructionFingerprints::new();
    fingerprints.insert(
        SNAPSHOT_REVISION_KEY.to_string(),
        compiled.revision().to_string(),
    );
    fingerprints.insert(
        SNAPSHOT_TOTAL_HASH_KEY.to_string(),
        compiled.total_hash().to_string(),
    );
    for layer in compiled.layers() {
        fingerprints.insert(
            format!("{SNAPSHOT_LAYER_PREFIX}{}", layer.id),
            layer.hash.clone(),
        );
    }
    fingerprints
}

/// Volatile fingerprint keys are persisted but never announced as a
/// transcript marker: the L7/L8 layers and the snapshot identity change on
/// every task (goal-specific context), while the marker exists to surface a
/// real instruction change. The state row still records the exact revision.
pub(super) fn is_volatile_fingerprint_key(key: &str) -> bool {
    key.starts_with("ark.snapshot.")
        || key.starts_with("ark.layer.L7.")
        || key.starts_with("ark.layer.L8.")
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInstructions {
    #[serde(default)]
    pub main: String,
    #[serde(default)]
    pub subagents: BTreeMap<String, String>,
}

fn project_instructions_path(dir: &str) -> Option<PathBuf> {
    let trimmed = dir.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(Path::new(trimmed).join(".haru").join("instructions.json"))
}

fn global_instructions_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|d| d.join("agent-instructions.json"))
}

fn read_json_file(path: &Path) -> Result<Option<AgentInstructions>, ()> {
    match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).map(Some).map_err(|_| ()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

fn write_json_file(path: &Path, instructions: &AgentInstructions) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(instructions)
        .map_err(|e| format!("Could not serialize instructions: {e}"))?;
    std::fs::write(path, json).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

struct ResolvedInstructions {
    data: AgentInstructions,
    source: Option<&'static str>,
    read_failed: bool,
}

fn resolve_instructions(app: Option<&AppHandle>, dir: Option<&str>) -> ResolvedInstructions {
    let project = dir
        .and_then(project_instructions_path)
        .map_or(Ok(None), |path| read_json_file(&path));
    if let Ok(Some(data)) = project {
        return ResolvedInstructions {
            data,
            source: Some(".haru/instructions.json"),
            read_failed: false,
        };
    }
    let global = app.map_or(Ok(None), |app| {
        let path = global_instructions_path(app).ok_or(())?;
        read_json_file(&path)
    });
    let read_failed = project.is_err() || global.is_err();
    match global {
        Ok(Some(data)) => ResolvedInstructions {
            data,
            source: Some("agent-instructions.json (global)"),
            read_failed,
        },
        _ => ResolvedInstructions {
            data: AgentInstructions::default(),
            source: None,
            read_failed,
        },
    }
}

pub fn load_instructions(app: Option<&AppHandle>, dir: Option<&str>) -> AgentInstructions {
    resolve_instructions(app, dir).data
}

/// Return the exact text used in the prompt and its private source fingerprint.
/// An unreadable source retains the existing prompt fallback, but does not
/// advance the notice baseline as if the file had been removed.
pub(super) fn load_main_instructions(
    app: Option<&AppHandle>,
    dir: &str,
) -> (String, Option<InstructionFingerprints>) {
    let resolved = resolve_instructions(app, Some(dir));
    let text = resolved.data.main.trim().to_owned();
    let fingerprints = (!resolved.read_failed).then(|| {
        let mut sources = InstructionFingerprints::new();
        if let Some(source) = resolved.source.filter(|_| !text.is_empty()) {
            sources.insert(
                source.to_owned(),
                hex::encode(Sha256::digest(text.as_bytes())),
            );
        }
        sources
    });
    (text, fingerprints)
}

pub fn load_subagent_instructions(app: Option<&AppHandle>, dir: &str, kind: &str) -> String {
    let store = load_instructions(app, Some(dir));
    let key = kind.trim().to_ascii_lowercase();
    let specific = store
        .subagents
        .iter()
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(&key))
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default();
    if !specific.is_empty() {
        return specific;
    }
    store
        .subagents
        .iter()
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("default"))
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default()
}

#[tauri::command]
pub fn agent_instructions_get(
    app: AppHandle,
    dir: Option<String>,
) -> Result<AgentInstructions, String> {
    Ok(load_instructions(Some(&app), dir.as_deref()))
}

#[tauri::command]
pub fn agent_instructions_set(
    app: AppHandle,
    dir: Option<String>,
    instructions: AgentInstructions,
) -> Result<AgentInstructions, String> {
    let normalized = AgentInstructions {
        main: instructions.main.trim().to_string(),
        subagents: instructions
            .subagents
            .into_iter()
            .filter_map(|(k, v)| {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().to_string();
                if key.is_empty() || val.is_empty() {
                    None
                } else {
                    Some((key, val))
                }
            })
            .collect(),
    };

    if let Some(project_path) = dir.as_deref().and_then(project_instructions_path) {
        write_json_file(&project_path, &normalized)?;
    } else if let Some(global_path) = global_instructions_path(&app) {
        write_json_file(&global_path, &normalized)?;
    } else {
        return Err(
            "No project directory or app data path available to save instructions.".to_string(),
        );
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_subagent_lookup() {
        let dir = std::env::temp_dir().join(format!("haru-inst-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = project_instructions_path(&dir.to_string_lossy()).unwrap();
        let mut subagents = BTreeMap::new();
        subagents.insert("default".to_string(), "Keep diffs minimal.".to_string());
        subagents.insert("pr".to_string(), "Check security edge cases.".to_string());
        let data = AgentInstructions {
            main: "Prefer TypeScript strict types.".to_string(),
            subagents,
        };
        write_json_file(&path, &data).unwrap();
        let loaded = load_instructions(None, Some(&dir.to_string_lossy()));
        assert_eq!(loaded, data);
        assert_eq!(
            load_main_instructions(None, &dir.to_string_lossy()).0,
            "Prefer TypeScript strict types."
        );
        assert_eq!(
            load_subagent_instructions(None, &dir.to_string_lossy(), "pr"),
            "Check security edge cases."
        );
        assert_eq!(
            load_subagent_instructions(None, &dir.to_string_lossy(), "bug"),
            "Keep diffs minimal."
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_snapshot_is_revisioned_and_reused() {
        let dir = std::env::temp_dir().join(format!("haru-inst-project-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".haru").join("rules")).unwrap();
        std::fs::write(dir.join("AGENTS.md"), "Project rule one.").unwrap();
        std::fs::write(
            dir.join(".haru").join("rules").join("style.md"),
            "Style rule.",
        )
        .unwrap();

        let first = compile_project_instructions(&dir.to_string_lossy());
        assert!(first.revision() > 0);
        assert!(first
            .layers()
            .iter()
            .any(|layer| layer.text == "Project rule one."));
        assert!(first
            .layers()
            .iter()
            .any(|layer| layer.text == "Style rule."));

        let second = compile_project_instructions(&dir.to_string_lossy());
        assert!(second.reused(), "unchanged project snapshot is reused");
        assert!(first.same_snapshot(&second));
        assert_eq!(first.revision(), second.revision());

        // The persisted fingerprints carry the revision identity, not the
        // layer text: revision, total hash and one hash per layer.
        let fingerprints = snapshot_fingerprints(&first);
        assert_eq!(
            fingerprints.get(SNAPSHOT_REVISION_KEY),
            Some(&first.revision().to_string())
        );
        assert_eq!(
            fingerprints.get(SNAPSHOT_TOTAL_HASH_KEY),
            Some(&first.total_hash().to_string())
        );
        let layers: Vec<_> = fingerprints
            .iter()
            .filter(|(key, _)| key.starts_with(SNAPSHOT_LAYER_PREFIX))
            .collect();
        assert_eq!(layers.len(), first.layers().len());
        for layer in first.layers() {
            assert_eq!(
                fingerprints.get(&format!("{SNAPSHOT_LAYER_PREFIX}{}", layer.id)),
                Some(&layer.hash)
            );
            assert!(
                !fingerprints
                    .values()
                    .any(|value| value.contains(&layer.text)),
                "layer text is not copied into thread state"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
