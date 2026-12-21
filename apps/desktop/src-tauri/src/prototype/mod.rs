//! HARU Prototype: the ARK tools that read, search, plan, apply and validate
//! agent-designed UI components under `<project>/.haru/components/<id>/`.
//!
//! This module is deliberately separate from [`crate::prototypes`] (the HTML
//! prototype store used by the Canvas tab). A *component* is a folder of real
//! source files (`index.html`, `styles.css`, `script.js`, `Card.tsx`, ...); a
//! *prototype* is one self-contained HTML document. The tools here operate on
//! components and never rewrite unrelated code:
//!
//! * `prototype.context` reads one component and enriches it with Vanta symbols
//!   and usages when the project's Vanta service is open (read-only, graceful
//!   empty).
//! * `prototype.search` ranks components by name, description, file paths and
//!   file symbols, using Vanta when it can resolve a symbol.
//! * `prototype.patch.plan` resolves one style declaration or JSX/HTML
//!   attribute with exact preconditions (file hash + a unique match) and
//!   persists a deterministic plan under `.haru/prototype/plans/<planId>.json`.
//! * `prototype.patch.apply` revalidates the plan's hashes, keeps a recoverable
//!   backup, replaces the file atomically, and publishes `component.saved` so
//!   the Canvas/preview refreshes. It is a write/approval tool.
//! * `prototype.validate` runs bounded, offline checks that apply to the
//!   component's files and returns typed rows.
//!
//! ## Code Mode
//!
//! ARK agents can call these tools from Code Mode as ordinary canonical tools
//! once their schemas are in Code Mode's tool catalog:
//! `await haru.tool("prototype.context", { componentId: "hero-card" })`. The
//! dotted names are also valid direct tool names, so the same call works from a
//! normal tool envelope. Read tools are auto-allowed; `prototype.patch.apply`
//! is classified as a write and goes through the normal approval gate.
//!
//! ## Safety
//!
//! Every path is resolved through [`crate::components`] (which already refuses
//! symlink escapes and legacy-folder writes) and then re-canonicalised here.
//! Only known source extensions are editable; executables, binaries, out-of-
//! project paths and symlinked files are refused. A plan is bound to the exact
//! bytes it was made from, so a concurrent edit turns into a clear hash mismatch
//! instead of a wrong replacement.

pub mod apply;
pub mod context;
pub mod plan;
pub mod validate;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub use apply::{apply_patch, ApplyResult};
pub use context::{
    component_context, search_components, ComponentContext, ComponentProp, ComponentSearchHit,
    ComponentUsage, DesignToken, VantaHints,
};
pub use plan::{plan_patch, PatchChange, PatchPlan};
pub use validate::{validate_component, CheckRow, CheckStatus, ValidateReport};

// The names the Prototype spec uses. These are the Tauri commands the
// frontend invokes; each is a thin wrapper over the service function above.
// Tauri maps the frontend's camelCase keys (`projectDir`, `componentId`,
// `planId`, `expectedHash`) onto these snake_case arguments by default.
pub const COMMAND_NAMES: &[&str] = &[
    "prototype_component_context",
    "prototype_search_components",
    "prototype_plan_patch",
    "prototype_apply_patch",
    "prototype_validate",
];

#[tauri::command]
pub fn prototype_component_context(
    project_dir: String,
    component_id: String,
) -> Result<ComponentContext, String> {
    component_context(&project_dir, &component_id)
}

#[tauri::command]
pub fn prototype_search_components(
    project_dir: String,
    query: String,
) -> Result<Vec<ComponentSearchHit>, String> {
    search_components(&project_dir, &query)
}

#[tauri::command]
pub fn prototype_plan_patch(
    project_dir: String,
    component_id: String,
    file: String,
    changes: Vec<PatchChange>,
    expected_hash: Option<String>,
) -> Result<PatchPlan, String> {
    plan_patch(
        &project_dir,
        &component_id,
        &file,
        &changes,
        expected_hash.as_deref(),
    )
}

#[tauri::command]
pub fn prototype_apply_patch(project_dir: String, plan_id: String) -> Result<ApplyResult, String> {
    apply_patch(&project_dir, &plan_id)
}

#[tauri::command]
pub fn prototype_validate(
    project_dir: String,
    component_id: String,
) -> Result<ValidateReport, String> {
    validate_component(&project_dir, &component_id)
}

/// The model-facing read tools. Code Mode and the permission gate both use
/// this list, so a name cannot be a read in one place and a write in another.
pub const READ_TOOL_NAMES: &[&str] = &[
    "prototype.context",
    "prototype.search",
    "prototype.patch.plan",
    "prototype.validate",
];

/// The model-facing write tools. `prototype.patch.apply` changes a component
/// file and therefore needs the approval gate.
pub const WRITE_TOOL_NAMES: &[&str] = &["prototype.patch.apply"];

/// Whether `name` is one of the Prototype tools.
pub fn is_prototype_tool(name: &str) -> bool {
    READ_TOOL_NAMES.contains(&name) || WRITE_TOOL_NAMES.contains(&name)
}

/// Whether `name` mutates a component source file.
pub fn is_write_tool(name: &str) -> bool {
    WRITE_TOOL_NAMES.contains(&name)
}

/// Every Prototype tool, in the order the schemas are registered.
pub fn tool_names() -> Vec<&'static str> {
    READ_TOOL_NAMES
        .iter()
        .chain(WRITE_TOOL_NAMES.iter())
        .copied()
        .collect()
}

/// Dispatch one Prototype tool call. `project_dir` is the harness sandbox root
/// (the project or worktree checkout), never a path supplied by the model.
pub async fn execute_tool(
    name: &str,
    project_dir: &str,
    args: &serde_json::Value,
) -> Result<String, String> {
    match name {
        "prototype.context" => {
            let component_id = str_arg(args, "componentId")?;
            let context = component_context(project_dir, component_id)?;
            json(&context)
        }
        "prototype.search" => {
            let query = args
                .get("query")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let limit = args
                .get("limit")
                .and_then(|value| value.as_u64())
                .map(|value| value.clamp(1, 50) as usize);
            let mut hits = search_components(project_dir, query)?;
            if let Some(limit) = limit {
                hits.truncate(limit);
            }
            json(&serde_json::json!({ "query": query, "results": hits }))
        }
        "prototype.patch.plan" => {
            let component_id = str_arg(args, "componentId")?;
            let file = str_arg(args, "file")?;
            let expected_hash = args.get("expectedHash").and_then(|v| v.as_str());
            let changes = parse_changes(args)?;
            let plan = plan_patch(project_dir, component_id, file, &changes, expected_hash)?;
            json(&plan)
        }
        "prototype.patch.apply" => {
            let plan_id = str_arg(args, "planId")?;
            let result = apply_patch(project_dir, plan_id)?;
            json(&result)
        }
        "prototype.validate" => {
            let component_id = str_arg(args, "componentId")?;
            let report = validate_component(project_dir, component_id)?;
            json(&report)
        }
        other => Err(format!("Unknown Prototype tool: {other}")),
    }
}

fn str_arg<'a>(args: &'a serde_json::Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("prototype tool needs a non-empty '{key}'"))
}

fn parse_changes(args: &serde_json::Value) -> Result<Vec<PatchChange>, String> {
    let raw = args
        .get("changes")
        .ok_or_else(|| "prototype.patch.plan needs 'changes'".to_string())?;
    let changes = if raw.is_array() {
        serde_json::from_value::<Vec<PatchChange>>(raw.clone())
    } else {
        serde_json::from_value::<PatchChange>(raw.clone()).map(|one| vec![one])
    }
    .map_err(|error| format!("invalid 'changes': {error}"))?;
    if changes.is_empty() {
        return Err("'changes' is empty; nothing to plan".to_string());
    }
    if changes.len() > 16 {
        return Err("at most 16 changes per plan".to_string());
    }
    Ok(changes)
}

fn json(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string_pretty(value).map_err(|error| error.to_string())
}

// -- Shared filesystem and hashing helpers ------------------------------------

pub(crate) fn project_root(project_dir: &str) -> Result<PathBuf, String> {
    let root = Path::new(project_dir);
    if !root.is_dir() {
        return Err(format!("Project directory not found: {project_dir}"));
    }
    std::fs::canonicalize(root).map_err(|error| format!("Could not resolve the project: {error}"))
}

/// The canonical folder of an existing component. Mirrors
/// [`crate::components`]' lookup: `.haru/components/<id>` first, then the legacy
/// `components/<id>` tree. Both are checked after canonicalisation so a
/// symlinked folder cannot point outside its root.
pub(crate) fn component_folder(project_dir: &str, id: &str) -> Result<PathBuf, String> {
    if !crate::components::valid_id(id) {
        return Err(format!("Invalid component id: {id}"));
    }
    let project = Path::new(project_dir);
    for base in [
        project.join(".haru").join("components"),
        project.join("components"),
    ] {
        let Ok(canon_base) = std::fs::canonicalize(&base) else {
            continue;
        };
        let candidate = base.join(id);
        let Ok(real) = std::fs::canonicalize(&candidate) else {
            continue;
        };
        if real != canon_base && real.starts_with(&canon_base) && real.is_dir() {
            return Ok(real);
        }
    }
    Err(format!("Component not found: {id}"))
}

/// Resolve one relative file inside a component to its canonical path.
///
/// Refuses traversal, absolute/drive paths, symlinked files, files that resolve
/// outside the component, and non-source extensions.
pub(crate) fn component_file(
    project_dir: &str,
    component_id: &str,
    relative: &str,
) -> Result<PathBuf, String> {
    if !crate::components::valid_relative_path(relative) {
        return Err(format!("Invalid component file path: {relative}"));
    }
    let folder = component_folder(project_dir, component_id)?;
    let normalized = relative.replace('\\', "/");
    if normalized == "meta.json" {
        return Err(
            "Component metadata (meta.json) is not editable through prototype tools".to_string(),
        );
    }
    let candidate = folder.join(&normalized);
    let meta = std::fs::symlink_metadata(&candidate)
        .map_err(|_| format!("File not found in component {component_id}: {relative}"))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "Refusing to touch symlinked component file: {relative}"
        ));
    }
    let real = std::fs::canonicalize(&candidate)
        .map_err(|error| format!("Could not resolve {relative}: {error}"))?;
    if !real.starts_with(&folder) {
        return Err(format!("Component file escaped its folder: {relative}"));
    }
    if !real.is_file() {
        return Err(format!("Not a regular file: {relative}"));
    }
    if !is_source_file(&real) {
        return Err(format!(
            "Refusing to edit a non-source or executable file type: {relative}"
        ));
    }
    Ok(real)
}

/// Extensions the planner may rewrite. A whitelist, not a blacklist: an
/// unknown extension is refused even if it is text.
pub(crate) fn is_source_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|value| value.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "html"
            | "htm"
            | "css"
            | "tsx"
            | "jsx"
            | "ts"
            | "js"
            | "mjs"
            | "cjs"
            | "json"
            | "svg"
            | "md"
    )
}

/// A directory under `<project>/.haru/prototype/<sub>` that is proven to stay
/// inside the project after canonicalisation.
pub(crate) fn prototype_dir(project_dir: &str, sub: &str) -> Result<PathBuf, String> {
    let root = project_root(project_dir)?;
    let dir = root.join(".haru").join("prototype").join(sub);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Could not create the prototype directory: {error}"))?;
    let canonical = std::fs::canonicalize(&dir)
        .map_err(|error| format!("Could not resolve the prototype directory: {error}"))?;
    if !canonical.starts_with(&root) {
        return Err("Prototype directory escaped the project".to_string());
    }
    Ok(canonical)
}

/// A safe artifact id. Plans use timestamp + uuid, so only ASCII alphanumerics,
/// `-` and `_` are ever legitimate.
pub(crate) fn valid_artifact_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 100
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub(crate) fn hash_file(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|error| format!("Could not read {path:?}: {error}"))?;
    Ok(sha256_hex(&bytes))
}

/// Read a file with the same bounded policy as the component store: UTF-8 text
/// only, at most 512 KiB.
pub(crate) fn read_source(path: &Path) -> Result<String, String> {
    const MAX: u64 = 512 * 1024;
    let meta =
        std::fs::metadata(path).map_err(|error| format!("Could not stat {path:?}: {error}"))?;
    if meta.len() > MAX {
        return Err(format!(
            "File is too large to edit safely ({} bytes)",
            meta.len()
        ));
    }
    std::fs::read_to_string(path)
        .map_err(|error| format!("{path:?} is not readable UTF-8 text: {error}"))
}

/// Replace `path` with `content`, keeping a rollback copy at every step.
///
/// `rename` is atomic within one directory on both Unix and Windows, but Windows
/// refuses to rename over an existing file. So the target is first renamed to a
/// sibling backup, the temp file is renamed into place, and only then is the
/// backup removed. A failure at either rename restores the original.
pub(crate) fn atomic_write(path: &Path, content: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "target has no parent directory".to_string())?;
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "target has no file name".to_string())?;
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let temp = parent.join(format!(".{name}.haru-tmp-{nonce}"));
    let backup = parent.join(format!(".{name}.haru-bak-{nonce}"));

    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|error| format!("Could not create a temp file: {error}"))?;
        file.write_all(content.as_bytes())
            .and_then(|_| file.sync_all())
            .map_err(|error| {
                let _ = std::fs::remove_file(&temp);
                format!("Could not write the temp file: {error}")
            })?;
    }

    std::fs::rename(path, &backup).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        format!("Could not stage the original file: {error}")
    })?;
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::rename(&backup, path);
        let _ = std::fs::remove_file(&temp);
        return Err(format!("Could not install the patched file: {error}"));
    }
    let _ = std::fs::remove_file(&backup);
    Ok(())
}

/// Keep a recoverable copy of `file` under
/// `.haru/prototype/backups/<planId>/<relative>` with a small manifest.
pub(crate) fn write_backup(
    project_dir: &str,
    plan_id: &str,
    file: &Path,
    relative: &str,
    before_hash: &str,
    component_id: &str,
) -> Result<PathBuf, String> {
    if !valid_artifact_id(plan_id) {
        return Err(format!("Invalid plan id: {plan_id}"));
    }
    let root = prototype_dir(project_dir, "backups")?;
    let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S%.3f");
    let folder = root.join(format!("{plan_id}-{stamp}"));
    let target = folder.join(relative.replace('\\', "/"));
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create the backup folder: {error}"))?;
    }
    let bytes =
        std::fs::read(file).map_err(|error| format!("Could not read for backup: {error}"))?;
    std::fs::write(&target, &bytes)
        .map_err(|error| format!("Could not write the backup: {error}"))?;
    let manifest = serde_json::json!({
        "planId": plan_id,
        "componentId": component_id,
        "file": relative,
        "beforeHash": before_hash,
        "createdAt": chrono::Utc::now().timestamp_millis(),
    });
    let _ = std::fs::write(
        folder.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).unwrap_or_default(),
    );
    Ok(target)
}

// -- Shared value types -------------------------------------------------------

/// One file of a component, as returned by the context tool.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileContext {
    pub path: String,
    pub content: String,
    pub hash: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_classification_matches_tool_effects() {
        for name in READ_TOOL_NAMES {
            assert!(
                crate::agent::permissions::is_read_only_tool(name),
                "{name} should be auto-allowed as a read"
            );
            assert_eq!(
                crate::vanta::service::classify_tool(name),
                crate::vanta::ToolEffect::Read,
                "{name} should be a Vanta read"
            );
        }
        for name in WRITE_TOOL_NAMES {
            assert!(
                !crate::agent::permissions::is_read_only_tool(name),
                "{name} must not be auto-allowed"
            );
            assert_eq!(
                crate::vanta::service::classify_tool(name),
                crate::vanta::ToolEffect::Write,
                "{name} should be a Vanta write"
            );
        }
        let (risk, reason) = crate::agent::permissions::classify_tool_call(
            "prototype.patch.apply",
            &serde_json::json!({ "planId": "p" }),
            ".",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Confirm);
        assert!(reason.contains("backup"), "{reason}");
        let (risk, _) = crate::agent::permissions::classify_tool_call(
            "prototype.context",
            &serde_json::json!({ "componentId": "card" }),
            ".",
        );
        assert_eq!(risk, crate::db::chat::CommandRisk::Safe);
    }

    #[test]
    fn command_names_are_unique_and_complete() {
        assert_eq!(COMMAND_NAMES.len(), 5);
        let mut sorted = COMMAND_NAMES.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 5, "command names must not collide");
    }

    /// Exercise every Tauri command wrapper against a real temp project. The
    /// wrappers are plain functions, so the test calls exactly what the IPC
    /// layer calls, including the owned argument types Tauri requires.
    #[test]
    fn command_wrappers_round_trip_a_component() {
        let root = test_support::temp_project("commands");
        test_support::write_component(
            &root,
            "card",
            &[
                ("index.html", "<div class=\"card\">Hi</div>"),
                ("styles.css", ".card { padding: 8px; }"),
            ],
        );
        let dir = root.to_string_lossy().to_string();

        let context = prototype_component_context(dir.clone(), "card".to_string()).unwrap();
        assert_eq!(context.id, "card");
        assert_eq!(context.files.len(), 2);

        let hits = prototype_search_components(dir.clone(), "card".to_string()).unwrap();
        assert!(hits.iter().any(|hit| hit.id == "card"), "{hits:?}");

        let plan = prototype_plan_patch(
            dir.clone(),
            "card".to_string(),
            "styles.css".to_string(),
            vec![PatchChange {
                kind: None,
                property: Some("padding".to_string()),
                name: None,
                value: "12px".to_string(),
                selector: None,
            }],
            None,
        )
        .unwrap();
        assert_eq!(plan.edits.len(), 1);

        let applied = prototype_apply_patch(dir.clone(), plan.plan_id.clone()).unwrap();
        assert!(applied.applied);
        assert_eq!(applied.plan_id, plan.plan_id);

        let report = prototype_validate(dir, "card".to_string()).unwrap();
        assert!(report.ok, "{:?}", report.checks);

        std::fs::remove_dir_all(&root).ok();
    }

    /// Golden wire fixtures shared with the frontend adapter test. Run with
    /// `HARU_UPDATE_GOLDEN=1` to regenerate them from real serde output; the
    /// normal run only compares, so a Rust DTO change fails here first.
    #[test]
    fn frontend_contract_golden_matches_rust_serialization() {
        use super::context::{VantaSymbol, VantaUsage};
        use super::plan::{ChangeKind, PlanEdit, TokenUse};

        let hash_a = "a".repeat(64);
        let hash_b = "b".repeat(64);
        let plan_id = "20260101000000-abcdef12".to_string();
        let diff = "--- a/card.css\n+++ b/card.css\n@@ -1,3 +1,3 @@\n .card {\n-  padding: 8px;\n+  padding: 12px;\n }\n".to_string();

        let context = ComponentContext {
            id: "card".to_string(),
            name: "Card".to_string(),
            description: "A titled surface.".to_string(),
            entry: Some("Card.tsx".to_string()),
            source_revision: "vanta:7".to_string(),
            source_hash: hash_a.clone(),
            files: vec![FileContext {
                path: "Card.tsx".to_string(),
                content:
                    "export function Card({ title }: CardProps) { return <div>{title}</div>; }"
                        .to_string(),
                hash: hash_b.clone(),
            }],
            props: vec![ComponentProp {
                name: "title".to_string(),
                kind: "tsx-prop".to_string(),
                prop_type: Some("string".to_string()),
                value: None,
                file: "Card.tsx".to_string(),
                line: Some(1),
            }],
            tokens: vec![DesignToken {
                name: "--radius-card".to_string(),
                value: Some("12px".to_string()),
                file: "card.css".to_string(),
                line: Some(1),
            }],
            usages: vec![ComponentUsage {
                file: "Card".to_string(),
                line: None,
                snippet: "Card → button (call)".to_string(),
            }],
            vanta: VantaHints {
                available: true,
                revision: Some("vanta:7".to_string()),
                symbols: vec![VantaSymbol {
                    name: "Card".to_string(),
                    path: Some("src/Card.tsx".to_string()),
                    kind: "function".to_string(),
                    symbol_id: 42,
                }],
                usages: vec![VantaUsage {
                    symbol: "Card".to_string(),
                    from: "Card".to_string(),
                    to: "button".to_string(),
                    kind: "call".to_string(),
                }],
            },
        };

        let plan = PatchPlan {
            version: 1,
            plan_id: plan_id.clone(),
            created_at: 1_767_225_600_000,
            component_id: "card".to_string(),
            file: "card.css".to_string(),
            before_hash: hash_b.clone(),
            after_hash: hash_a.clone(),
            before_size: 42,
            after_size: 44,
            edits: vec![PlanEdit {
                kind: ChangeKind::Style,
                property: "padding".to_string(),
                old_value: "8px".to_string(),
                new_value: "12px".to_string(),
                start: 10,
                end: 13,
                line: 2,
                old_text: "8px".to_string(),
                new_text: "12px".to_string(),
            }],
            token_uses: vec![TokenUse {
                token: "--space-2".to_string(),
                value: "8px".to_string(),
                requested: "8px".to_string(),
            }],
            diff: diff.clone(),
        };

        let applied = ApplyResult {
            applied: true,
            plan_id: plan_id.clone(),
            component_id: "card".to_string(),
            file: "card.css".to_string(),
            project_path: ".haru/components/card/card.css".to_string(),
            before_hash: hash_b,
            after_hash: hash_a,
            backup: ".haru/prototype/backups/20260101000000-abcdef12/card.css".to_string(),
            diff,
        };

        let validation = ValidateReport {
            component_id: "card".to_string(),
            ok: false,
            checks: vec![
                CheckRow {
                    check: "html-structure".to_string(),
                    status: CheckStatus::Fail,
                    file: Some("index.html".to_string()),
                    line: Some(4),
                    message: "<div> is never closed".to_string(),
                    source: "prototype".to_string(),
                },
                CheckRow {
                    check: "css-structure".to_string(),
                    status: CheckStatus::Warn,
                    file: Some("card.css".to_string()),
                    line: None,
                    message: "Unused custom property".to_string(),
                    source: "prototype".to_string(),
                },
                CheckRow {
                    check: "json".to_string(),
                    status: CheckStatus::Pass,
                    file: Some("meta.json".to_string()),
                    line: None,
                    message: "JSON parsed".to_string(),
                    source: "serde_json".to_string(),
                },
            ],
        };

        let cases = [
            ("context.json", serde_json::to_value(&context).unwrap()),
            ("plan.json", serde_json::to_value(&plan).unwrap()),
            ("apply.json", serde_json::to_value(&applied).unwrap()),
            ("validate.json", serde_json::to_value(&validation).unwrap()),
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../src/packages/prototype/__tests__/golden");
        for (name, value) in cases {
            let actual = format!("{}\n", serde_json::to_string_pretty(&value).unwrap());
            let path = dir.join(name);
            if std::env::var_os("HARU_UPDATE_GOLDEN").is_some() {
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(&path, &actual).unwrap();
                continue;
            }
            let expected = std::fs::read_to_string(&path).unwrap_or_else(|_| {
                panic!(
                    "missing golden {}; run with HARU_UPDATE_GOLDEN=1",
                    path.display()
                )
            });
            assert_eq!(
                actual,
                expected.replace("\r\n", "\n"),
                "golden drift for {name}"
            );
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub fn temp_project(tag: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("haru-prototype-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    pub fn write_component(root: &Path, id: &str, files: &[(&str, &str)]) -> PathBuf {
        let folder = root.join(".haru").join("components").join(id);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("meta.json"),
            serde_json::json!({ "name": id.replace('-', " "), "description": format!("{id} component") })
                .to_string(),
        )
        .unwrap();
        for (path, content) in files {
            let target = folder.join(path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(target, content).unwrap();
        }
        folder
    }
}
