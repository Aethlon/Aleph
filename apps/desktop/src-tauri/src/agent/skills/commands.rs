//! Tauri commands for the skills system (list + load for the UI).

use std::path::Path;

use crate::agent::skills::inject::render_skill_content;
use crate::agent::skills::loader::{load_all_skills, load_skill_by_name, Skill, SkillSource};

/// Relative paths of files sitting next to a SKILL.md (sorted, max 10).
/// Empty for any other skill file shape and for embedded builtins.
pub fn sibling_files(skill: &Skill) -> Vec<String> {
    if skill.embedded {
        return Vec::new();
    }
    let is_skill_md = Path::new(&skill.file_path)
        .file_name()
        .map(|n| n.eq_ignore_ascii_case("SKILL.md"))
        .unwrap_or(false);
    if !is_skill_md {
        return Vec::new();
    }
    let skill_path = Path::new(&skill.file_path);
    let Some(dir) = skill_path.parent() else {
        return Vec::new();
    };

    let mut rels: Vec<String> = Vec::new();
    for entry in walkdir::WalkDir::new(dir).follow_links(false) {
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_file() {
            continue;
        }
        if entry.file_name().eq_ignore_ascii_case("SKILL.md") {
            continue;
        }
        let rel = entry.path().strip_prefix(dir).unwrap_or(entry.path());
        rels.push(rel.to_string_lossy().replace('\\', "/"));
    }
    rels.sort();
    rels.truncate(10);
    rels
}

/// List all known skills (project precedence over user over builtin, except
/// that colliding workspace/user skills are qualified instead of replacing a
/// builtin).
#[tauri::command]
pub async fn list_skills_cmd(dir: String) -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let skills = load_all_skills(&dir);
        Ok(skills
            .iter()
            .map(|s| {
                serde_json::json!({
                    "name": s.name,
                    "base_name": s.base_name,
                    "description": s.description,
                    "user_invocable": s.user_invocable,
                    "file_path": s.file_path,
                    "builtin": s.source == SkillSource::Builtin,
                    "source": s.source.as_str(),
                    "trust": s.source.trust_label(),
                    "shadows": s.shadows,
                })
            })
            .collect())
    })
    .await
    .map_err(|e| format!("list_skills_cmd join failed: {}", e))?
}

/// Load one skill and render its content block plus sibling file list.
#[tauri::command]
pub async fn skill_load_cmd(dir: String, name: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let skill =
            load_skill_by_name(&dir, &name).ok_or_else(|| format!("Skill '{}' not found", name))?;
        let siblings = sibling_files(&skill);
        let content_block = render_skill_content(&skill, &siblings);
        Ok(serde_json::json!({
            "name": skill.name,
            "content_block": content_block,
            "sibling_files": siblings,
        }))
    })
    .await
    .map_err(|e| format!("skill_load_cmd join failed: {}", e))?
}
