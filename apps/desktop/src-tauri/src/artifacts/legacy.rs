//! Read-only aggregation of pre-existing on-disk artifacts.
//!
//! Three legacy shapes are exposed through the unified registry without ever
//! modifying them:
//!
//! * `.haru/prototypes/<slug>/index.html` (+ optional `meta.json`) as
//!   `legacy-prototype:<slug>` / `legacy-html`
//! * `.haru/components/<id>/` as `legacy-component:<id>` / `legacy-component`
//! * `.haru/artifacts/*.md` (falling back to `.haru/*.md`) as
//!   `legacy-doc:<project-relative path>` / `markdown`

use super::model::{is_legacy_id, ArtifactDetail, ArtifactSummary, MAX_SOURCE_BYTES};
use serde_json::json;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

static REMEMBERED_ROOTS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

fn roots_cache() -> &'static Mutex<Vec<String>> {
    REMEMBERED_ROOTS.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn remember_root(dir: &str) {
    let dir = dir.trim();
    if dir.is_empty() {
        return;
    }
    let Ok(mut guard) = roots_cache().lock() else {
        return;
    };
    if !guard.iter().any(|existing| existing == dir) {
        guard.push(dir.to_string());
        if guard.len() > 64 {
            let overflow = guard.len() - 64;
            guard.drain(0..overflow);
        }
    }
}

pub fn remembered_roots() -> Vec<String> {
    roots_cache()
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn file_times(path: &Path) -> (i64, i64) {
    let meta = std::fs::metadata(path).ok();
    let modified = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or_else(now_ms);
    let created = meta
        .as_ref()
        .and_then(|m| m.created().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(modified);
    (created, modified)
}

fn truncate_utf8(mut text: String, max: usize) -> String {
    if text.len() <= max {
        return text;
    }
    let mut cut = max;
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    text
}

fn read_text_capped(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let len = bytes.len().min(MAX_SOURCE_BYTES);
    let text = String::from_utf8_lossy(&bytes[..len]).to_string();
    Some(truncate_utf8(text, MAX_SOURCE_BYTES))
}

fn read_head(path: &Path, max: usize) -> String {
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    let len = bytes.len().min(max);
    String::from_utf8_lossy(&bytes[..len]).to_string()
}

fn meta_json(path: &Path) -> serde_json::Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| json!({}))
}

fn meta_string(meta: &serde_json::Value, key: &str) -> Option<String> {
    meta.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

fn markdown_title(path: &Path, fallback_stem: &str) -> String {
    let head = read_head(path, 4096);
    for line in head.lines() {
        let trimmed = line.trim();
        if is_heading(trimmed) {
            return trimmed.trim_start_matches('#').trim().to_string();
        }
        if !trimmed.is_empty() {
            break;
        }
    }
    fallback_stem.to_string()
}

fn is_heading(line: &str) -> bool {
    line.starts_with("# ") && !line.trim_start_matches('#').trim().is_empty()
}

fn stem_title(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("document")
        .replace(['-', '_'], " ")
}

// -- prototypes ---------------------------------------------------------------

fn prototype_detail(root: &str, slug: &str) -> Option<ArtifactDetail> {
    if !crate::prototypes::valid_id(slug) {
        return None;
    }
    let html_path = Path::new(root)
        .join(".haru")
        .join("prototypes")
        .join(slug)
        .join("index.html");
    if !html_path.is_file() {
        return None;
    }
    let meta = meta_json(
        &Path::new(root)
            .join(".haru")
            .join("prototypes")
            .join(slug)
            .join("meta.json"),
    );
    let title = meta_string(&meta, "name").unwrap_or_else(|| slug.replace('-', " "));
    let (created, updated) = file_times(&html_path);
    let source = read_text_capped(&html_path).unwrap_or_default();
    let relative = format!(".haru/prototypes/{slug}/index.html");
    Some(ArtifactDetail {
        id: format!("legacy-prototype:{slug}"),
        project_dir: root.to_string(),
        session_id: String::new(),
        agent_id: String::new(),
        title,
        artifact_type: "prototype".to_string(),
        renderer: "legacy-html".to_string(),
        version: 1,
        created_at_ms: created,
        updated_at_ms: updated,
        read_only: true,
        legacy_source: Some(relative),
        source,
        state: json!({}),
        dependencies: Vec::new(),
        permissions: vec!["read".to_string()],
        references: json!([]),
        versions_count: 1,
    })
}

// -- components ---------------------------------------------------------------

fn component_detail(root: &str, id: &str) -> Option<ArtifactDetail> {
    if !crate::components::valid_id(id) {
        return None;
    }
    let component = crate::components::read(root, id).ok()?;
    let mut source = String::new();
    for file in &component.files {
        let header = format!("/* file: {} */\n", file.path);
        if source.len() + header.len() >= MAX_SOURCE_BYTES {
            break;
        }
        source.push_str(&header);
        let remaining = MAX_SOURCE_BYTES.saturating_sub(source.len());
        if file.content.len() <= remaining {
            source.push_str(&file.content);
            source.push('\n');
        } else {
            let clipped = truncate_utf8(file.content.clone(), remaining);
            source.push_str(&clipped);
            break;
        }
    }
    let updated = component.info.updated_at;
    let folder = Path::new(root).join(".haru").join("components").join(id);
    let created = file_times(&folder).0.min(updated);
    Some(ArtifactDetail {
        id: format!("legacy-component:{id}"),
        project_dir: root.to_string(),
        session_id: String::new(),
        agent_id: String::new(),
        title: component.info.name,
        artifact_type: "prototype".to_string(),
        renderer: "legacy-component".to_string(),
        version: 1,
        created_at_ms: if created > 0 { created } else { updated },
        updated_at_ms: updated,
        read_only: true,
        legacy_source: Some(format!(".haru/components/{id}")),
        source,
        state: json!({}),
        dependencies: Vec::new(),
        permissions: vec!["read".to_string()],
        references: json!([]),
        versions_count: 1,
    })
}

// -- markdown documents -------------------------------------------------------

fn safe_doc_relative(relative: &str) -> Option<PathBuf> {
    let normalized = relative.replace('\\', "/");
    if !normalized.starts_with(".haru/") || !normalized.to_ascii_lowercase().ends_with(".md") {
        return None;
    }
    if normalized.starts_with('/') || normalized.contains(':') {
        return None;
    }
    let mut path = PathBuf::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return None;
        }
        path.push(segment);
    }
    Some(path)
}

fn doc_detail(root: &str, id: &str) -> Option<ArtifactDetail> {
    let relative = id.strip_prefix("legacy-doc:")?;
    let safe = safe_doc_relative(relative)?;
    let root_path = Path::new(root);
    let file_path = root_path.join(&safe);
    if !file_path.is_file() {
        return None;
    }
    // Never follow a symlink outside the project's .haru tree.
    let Ok(canon_root) = std::fs::canonicalize(root_path) else {
        return None;
    };
    let Ok(canon_file) = std::fs::canonicalize(&file_path) else {
        return None;
    };
    if !canon_file.starts_with(&canon_root) {
        return None;
    }
    let relative = relative.replace('\\', "/");
    let (created, updated) = file_times(&file_path);
    let title = markdown_title(&file_path, &stem_title(&file_path));
    let source = read_text_capped(&file_path).unwrap_or_default();
    Some(ArtifactDetail {
        id: format!("legacy-doc:{relative}"),
        project_dir: root.to_string(),
        session_id: String::new(),
        agent_id: String::new(),
        title,
        artifact_type: "document".to_string(),
        renderer: "markdown".to_string(),
        version: 1,
        created_at_ms: created,
        updated_at_ms: updated,
        read_only: true,
        legacy_source: Some(relative),
        source,
        state: json!({}),
        dependencies: Vec::new(),
        permissions: vec!["read".to_string()],
        references: json!([]),
        versions_count: 1,
    })
}

fn collect_markdown(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let artifacts_dir = root.join(".haru").join("artifacts");
    if let Ok(entries) = std::fs::read_dir(&artifacts_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            {
                out.push(path);
            }
        }
    }
    if !out.is_empty() {
        return out;
    }
    let haru_dir = root.join(".haru");
    if let Ok(entries) = std::fs::read_dir(&haru_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("md"))
            {
                out.push(path);
            }
        }
    }
    out
}

// -- public aggregation -------------------------------------------------------

/// All legacy artifact summaries for one project directory, newest first.
pub fn collect_summaries(root: &str) -> Vec<ArtifactSummary> {
    if root.trim().is_empty() {
        return Vec::new();
    }
    let root_path = Path::new(root);
    if !root_path.is_dir() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // Prototypes.
    if let Ok(entries) = std::fs::read_dir(root_path.join(".haru").join("prototypes")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let slug = entry.file_name().to_string_lossy().to_string();
            if let Some(detail) = prototype_detail(root, &slug) {
                if seen.insert(detail.id.clone()) {
                    out.push(detail.summary());
                }
            }
        }
    }

    // Components.
    for info in crate::components::list(root) {
        if let Some(detail) = component_detail(root, &info.id) {
            if seen.insert(detail.id.clone()) {
                out.push(detail.summary());
            }
        }
    }

    // Markdown documents.
    for path in collect_markdown(root_path) {
        let Ok(relative) = path.strip_prefix(root_path) else {
            continue;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        let id = format!("legacy-doc:{relative}");
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(detail) = doc_detail(root, &id) {
            out.push(detail.summary());
        }
    }

    out.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// Synthesize a read-only detail for a legacy id under one project root.
pub fn detail_for(root: &str, id: &str) -> Option<ArtifactDetail> {
    if !is_legacy_id(id) {
        return None;
    }
    if let Some(slug) = id.strip_prefix("legacy-prototype:") {
        return prototype_detail(root, slug);
    }
    if let Some(component_id) = id.strip_prefix("legacy-component:") {
        return component_detail(root, component_id);
    }
    if id.starts_with("legacy-doc:") {
        return doc_detail(root, id);
    }
    None
}
