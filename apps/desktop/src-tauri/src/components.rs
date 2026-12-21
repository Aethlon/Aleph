//! Agent-designed UI components.
//!
//! Components live in `<project>/.haru/components/<id>/` as ordinary files the
//! agent writes directly (`index.html`, `styles.css`, `script.js`, or React
//! modules such as `Component.tsx` / `index.tsx` + CSS). Existing folders under
//! legacy `<project>/components/<id>/` remain readable as a fallback. The Canvas
//! tab discovers, bundles, and previews both HTML/CSS/JS and TSX/JSX modules.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_FILE_BYTES: usize = 512 * 1024;
const MAX_FILES: usize = 48;

/// Total bytes one component may store. Kept below the 2 MiB preview-document
/// limit (`component_preview_document`) with headroom for the injected React
/// runtime, theme CSS and inspector, so anything that saves can also preview.
const MAX_COMPONENT_BYTES: usize = 2 * 1024 * 1024 - 256 * 1024;

/// Recoverable copies of deleted components, always inside `.haru` (git-ignored).
const TRASH_DIR: &str = "components-trash";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ComponentInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub updated_at: i64,
    pub file_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Component {
    pub info: ComponentInfo,
    pub files: Vec<ComponentFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentSave {
    pub id: String,
    pub name: String,
    pub path: String,
    pub file_count: usize,
    pub visible: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct Meta {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    updated_at: i64,
}

fn components_root(dir: &str) -> PathBuf {
    Path::new(dir).join(".haru").join("components")
}

fn legacy_components_root(dir: &str) -> PathBuf {
    Path::new(dir).join("components")
}

pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 60 {
            break;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        format!("component-{}", chrono::Utc::now().timestamp_millis())
    } else {
        out
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

/// A relative file path inside one component folder. Rejects absolute paths,
/// parent traversal and Windows drive/UNC prefixes.
pub fn valid_relative_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    if normalized.is_empty() || normalized.len() > 200 {
        return false;
    }
    if normalized.starts_with('/') || normalized.contains(':') || normalized.starts_with("//") {
        return false;
    }
    normalized.split('/').all(|segment| {
        !segment.is_empty() && segment != "." && segment != ".." && !segment.contains('\0')
    })
}

fn folder_for_write(dir: &str, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err(format!("Invalid component id: {id}"));
    }
    let root = components_root(dir);
    let folder = root.join(id);
    if !folder.starts_with(&root) {
        return Err("Component path escaped the project".to_string());
    }
    Ok(folder)
}

/// Resolve `candidate` and return its real path only when it is a directory
/// strictly inside the already-resolved `root`. Symlinks/junctions that escape
/// the root resolve outside it and are refused.
fn canonical_dir_within(root: &Path, candidate: &Path) -> Option<PathBuf> {
    let root = std::fs::canonicalize(root).ok()?;
    let candidate = std::fs::canonicalize(candidate).ok()?;
    (candidate != root && candidate.starts_with(&root) && candidate.is_dir()).then_some(candidate)
}

fn folder_for_read(dir: &str, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err(format!("Invalid component id: {id}"));
    }
    let primary_root = components_root(dir);
    let primary = primary_root.join(id);
    if let Some(folder) = canonical_dir_within(&primary_root, &primary) {
        return Ok(folder);
    }
    let legacy_root = legacy_components_root(dir);
    let legacy = legacy_root.join(id);
    if let Some(folder) = canonical_dir_within(&legacy_root, &legacy) {
        return Ok(folder);
    }
    Ok(primary)
}

fn read_meta(folder: &Path) -> Meta {
    let path = folder.join("meta.json");
    // Metadata is still component content: never follow a link out of the folder.
    if std::fs::symlink_metadata(&path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Meta::default();
    }
    if let (Ok(root), Ok(real)) = (std::fs::canonicalize(folder), std::fs::canonicalize(&path)) {
        if !real.starts_with(&root) {
            return Meta::default();
        }
    }
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn is_renderable_entry(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "html" | "htm" | "tsx" | "jsx"
    )
}

fn info_for(folder: &Path, id: &str) -> Option<ComponentInfo> {
    let files = walk_files(folder);
    if !files.iter().any(|path| is_renderable_entry(path)) {
        return None;
    }
    let meta = read_meta(folder);
    let file_count = files.len();
    let modified = files
        .iter()
        .filter_map(|p| {
            std::fs::metadata(p)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
        })
        .max()
        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
    Some(ComponentInfo {
        id: id.to_string(),
        name: if meta.name.trim().is_empty() {
            id.replace(['-', '_'], " ")
        } else {
            meta.name
        },
        description: meta.description,
        updated_at: if meta.updated_at > 0 {
            meta.updated_at
        } else {
            modified
        },
        file_count,
    })
}

fn walk_files(folder: &Path) -> Vec<PathBuf> {
    let Ok(base) = std::fs::canonicalize(folder) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut visited = HashSet::new();
    let mut stack = vec![base.clone()];
    while let Some(dir) = stack.pop() {
        // Every directory is re-resolved before it is read, so a symlinked
        // directory can only be entered when its real path is still inside the
        // component. `visited` also stops symlink loops.
        let Ok(real_dir) = std::fs::canonicalize(&dir) else {
            continue;
        };
        if !real_dir.starts_with(&base) || !visited.insert(real_dir) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let name_ok = path.file_name().and_then(|n| n.to_str()) != Some("meta.json");
            if meta.file_type().is_symlink() {
                // Follow a link only when its real target stays in the component.
                let Ok(real) = std::fs::canonicalize(&path) else {
                    continue;
                };
                if !real.starts_with(&base) {
                    continue;
                }
                if real.is_dir() {
                    if out.len() < MAX_FILES {
                        stack.push(path);
                    }
                } else if real.is_file() && name_ok {
                    out.push(path);
                    if out.len() >= MAX_FILES {
                        return out;
                    }
                }
                continue;
            }
            if meta.is_dir() {
                if out.len() < MAX_FILES {
                    stack.push(path);
                }
            } else if meta.is_file() && name_ok {
                out.push(path);
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out
}

/// Write one file of a component under `<project>/.haru/components/<id>/`.
pub fn save_file(
    dir: &str,
    name: &str,
    relative_path: &str,
    content: &str,
    description: Option<&str>,
) -> Result<ComponentSave, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("component_save needs a name".to_string());
    }
    if !valid_relative_path(relative_path) {
        return Err(format!("Invalid component file path: {relative_path}"));
    }
    if content.len() > MAX_FILE_BYTES {
        return Err(format!(
            "Component file is too large ({} bytes); max {} bytes.",
            content.len(),
            MAX_FILE_BYTES
        ));
    }
    let id = slug(name);
    let folder = folder_for_write(dir, &id)?;
    let normalized = relative_path.replace('\\', "/");
    let target = folder.join(&normalized);
    if !target.starts_with(&folder) {
        return Err("Component file escaped its folder".to_string());
    }

    // Keep the stored component within the preview document budget. The
    // existing files are measured without following links outside the folder.
    let existing_files = walk_files(&folder);
    let existing_total: usize = existing_files
        .iter()
        .filter_map(|path| std::fs::metadata(path).ok())
        .map(|meta| meta.len() as usize)
        .sum();
    let replacing = std::fs::metadata(&target)
        .map(|meta| meta.len() as usize)
        .unwrap_or(0);
    if replacing == 0 && existing_files.len() >= MAX_FILES {
        return Err(format!(
            "Component already has {MAX_FILES} files; remove one before adding another."
        ));
    }
    let projected = existing_total.saturating_sub(replacing) + content.len();
    if projected > MAX_COMPONENT_BYTES {
        return Err(format!(
            "Component is too large ({projected} bytes); max {MAX_COMPONENT_BYTES} bytes. \
             Remove unused files or split it into smaller components."
        ));
    }

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create the component folder: {e}"))?;
    }
    // Resolve after creating, so a symlinked directory cannot redirect the
    // write outside `<project>/.haru/components`.
    let root = components_root(dir);
    let canonical_root = std::fs::canonicalize(&root)
        .map_err(|e| format!("Could not resolve the components root: {e}"))?;
    let canonical_parent = std::fs::canonicalize(target.parent().unwrap_or(&folder))
        .map_err(|e| format!("Could not resolve the component folder: {e}"))?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err("Component file escaped the components root".to_string());
    }
    let meta_path = folder.join("meta.json");
    for guarded in [&target, &meta_path] {
        if std::fs::symlink_metadata(guarded)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err("Refusing to write through a symlinked component file".to_string());
        }
    }
    std::fs::write(&target, content.as_bytes())
        .map_err(|e| format!("Could not write the component file: {e}"))?;

    let existing = read_meta(&folder);
    let meta = Meta {
        name: name.to_string(),
        description: description
            .unwrap_or(existing.description.as_str())
            .trim()
            .to_string(),
        updated_at: chrono::Utc::now().timestamp_millis(),
    };
    let _ = std::fs::write(
        &meta_path,
        serde_json::to_string_pretty(&meta).unwrap_or_else(|_| "{}".to_string()),
    );
    let file_count = walk_files(&folder).len();
    Ok(ComponentSave {
        id: id.clone(),
        name: name.to_string(),
        path: normalized,
        file_count,
        visible: info_for(&folder, &id).is_some(),
    })
}

fn collect_components_from(root: &Path, seen: &mut HashSet<String>, out: &mut Vec<ComponentInfo>) {
    let Ok(canon_root) = std::fs::canonicalize(root) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&canon_root) else {
        return;
    };
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().to_string();
        if !valid_id(&id) || seen.contains(&id) {
            continue;
        }
        let Ok(real) = std::fs::canonicalize(entry.path()) else {
            continue;
        };
        if !real.starts_with(&canon_root) || !real.is_dir() {
            continue;
        }
        if let Some(info) = info_for(&real, &id) {
            seen.insert(id);
            out.push(info);
        }
    }
}

pub fn list(dir: &str) -> Vec<ComponentInfo> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    collect_components_from(&components_root(dir), &mut seen, &mut out);
    collect_components_from(&legacy_components_root(dir), &mut seen, &mut out);
    out.sort_by_key(|info| std::cmp::Reverse(info.updated_at));
    out
}

pub fn read(dir: &str, id: &str) -> Result<Component, String> {
    let folder = folder_for_read(dir, id)?;
    let info = info_for(&folder, id).ok_or_else(|| {
        format!("Component not found: {id} (needs index.html, *.html, or *.tsx/*.jsx entry)")
    })?;
    let mut files = Vec::new();
    for path in walk_files(&folder) {
        let Ok(relative) = path.strip_prefix(&folder) else {
            continue;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        if content.len() > MAX_FILE_BYTES {
            continue;
        }
        files.push(ComponentFile {
            path: relative,
            content,
        });
    }
    files.sort_by(|a, b| {
        let rank = |p: &str| {
            if p == "index.html" {
                0
            } else if p.ends_with(".html") || p.ends_with(".htm") {
                1
            } else if p.ends_with(".tsx") || p.ends_with(".jsx") {
                2
            } else if p.ends_with(".css") {
                3
            } else if p.ends_with(".js") || p.ends_with(".ts") {
                4
            } else {
                5
            }
        };
        rank(&a.path)
            .cmp(&rank(&b.path))
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(Component { info, files })
}

/// Copy regular files and directories, never following symlinks. Used to keep
/// a recoverable snapshot of a component before it is deleted.
fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        let name = entry.file_name();
        if meta.file_type().is_symlink() {
            // A link is not component content; skipping it also guarantees the
            // snapshot cannot pull in anything outside the component.
            continue;
        }
        if meta.is_dir() {
            copy_tree(&path, &dst.join(name))?;
        } else if meta.is_file() {
            std::fs::copy(&path, dst.join(name))?;
        }
    }
    Ok(())
}

/// Delete a component from `<project>/.haru/components/<id>/` only.
///
/// The legacy `<project>/components/<id>/` tree is read-only: it is never
/// removed here. The canonical component is first copied to
/// `<project>/.haru/components-trash/` (git-ignored), so a delete is
/// recoverable, and the real path is checked against the real components root
/// so a symlink cannot redirect the removal outside it.
pub fn delete(dir: &str, id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err(format!("Invalid component id: {id}"));
    }
    let root = components_root(dir);
    let target = root.join(id);
    let meta =
        std::fs::symlink_metadata(&target).map_err(|_| format!("Component not found: {id}"))?;
    if meta.file_type().is_symlink() {
        return Err(format!("Refusing to delete symlinked component: {id}"));
    }
    let canonical_root =
        std::fs::canonicalize(&root).map_err(|_| format!("Component not found: {id}"))?;
    let canonical_target = std::fs::canonicalize(&target)
        .map_err(|e| format!("Could not resolve the component: {e}"))?;
    if canonical_target == canonical_root || !canonical_target.starts_with(&canonical_root) {
        return Err("Refusing to delete outside the components root".to_string());
    }

    let trash = Path::new(dir).join(".haru").join(TRASH_DIR);
    let backup = trash.join(format!("{}-{}", id, uuid::Uuid::new_v4()));
    copy_tree(&canonical_target, &backup)
        .map_err(|e| format!("Could not back up the component before deleting: {e}"))?;
    std::fs::remove_dir_all(&canonical_target)
        .map_err(|e| format!("Could not delete the component: {e}"))?;
    let _ = crate::event_bus::publish(
        crate::events::COMPONENT_DELETED,
        serde_json::json!({ "id": id, "backup": backup.to_string_lossy() }),
    );
    Ok(())
}

// -- Tauri commands ----------------------------------------------------------

#[tauri::command]
pub fn component_list(dir: String) -> Vec<ComponentInfo> {
    list(&dir)
}

#[tauri::command]
pub fn component_read(dir: String, id: String) -> Result<Component, String> {
    read(&dir, &id)
}

type PreviewDocuments = Arc<Mutex<HashMap<uuid::Uuid, (Instant, Arc<str>)>>>;

struct PreviewServer {
    port: u16,
    documents: PreviewDocuments,
}

static PREVIEW_SERVER: tokio::sync::OnceCell<PreviewServer> = tokio::sync::OnceCell::const_new();
const PREVIEW_LIFETIME: Duration = Duration::from_secs(600);

/// An isolated HTTP origin lets a sandboxed component run its own inline JS
/// without changing the main WebView's CSP.
#[tauri::command]
pub async fn component_preview_document(html: String) -> Result<String, String> {
    const PREVIEW_MAX_BYTES: usize = 2 * 1024 * 1024;
    if html.is_empty() {
        return Err("Preview HTML is empty.".into());
    }
    if html.len() > PREVIEW_MAX_BYTES {
        return Err(format!(
            "Preview document is {} bytes, over the {PREVIEW_MAX_BYTES}-byte limit. \
             Remove large assets or split the component.",
            html.len()
        ));
    }
    let server = PREVIEW_SERVER
        .get_or_try_init(|| async {
            let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .map_err(|error| error.to_string())?;
            let port = listener
                .local_addr()
                .map_err(|error| error.to_string())?
                .port();
            let documents: PreviewDocuments = Arc::new(Mutex::new(HashMap::new()));
            let routes = axum::Router::new()
                .route("/preview/:id", axum::routing::get(serve_preview))
                .with_state(documents.clone());
            tokio::spawn(async move {
                if let Err(error) = axum::serve(listener, routes).await {
                    tracing::warn!("component preview server stopped: {error}");
                }
            });
            Ok::<_, String>(PreviewServer { port, documents })
        })
        .await?;
    let mut documents = server.documents.lock().map_err(|error| error.to_string())?;
    documents.retain(|_, (created, _)| created.elapsed() < PREVIEW_LIFETIME);
    if documents.len() >= 16 {
        if let Some(oldest) = documents
            .iter()
            .min_by_key(|(_, (time, _))| *time)
            .map(|(id, _)| *id)
        {
            documents.remove(&oldest);
        }
    }
    let id = uuid::Uuid::new_v4();
    documents.insert(id, (Instant::now(), Arc::from(html)));
    Ok(format!("http://127.0.0.1:{}/preview/{id}", server.port))
}

async fn serve_preview(
    axum::extract::State(documents): axum::extract::State<PreviewDocuments>,
    axum::extract::Path(raw_id): axum::extract::Path<String>,
) -> Result<impl axum::response::IntoResponse, axum::http::StatusCode> {
    use axum::http::{header, StatusCode};
    let id = uuid::Uuid::parse_str(&raw_id).map_err(|_| StatusCode::NOT_FOUND)?;
    let document = documents
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .get(&id)
        .filter(|(created, _)| created.elapsed() < PREVIEW_LIFETIME)
        .map(|(_, document)| document.clone())
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok((
        [
            (header::CONTENT_SECURITY_POLICY, "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline' blob:; style-src 'unsafe-inline' blob:; img-src data: blob:; font-src data:; connect-src 'none'; form-action 'none'; base-uri 'none'"),
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        axum::response::Html(document.to_string()),
    ))
}

#[tauri::command]
pub fn component_delete(dir: String, id: String) -> Result<(), String> {
    delete(&dir, &id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project() -> PathBuf {
        let root = std::env::temp_dir().join(format!("haru-components-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn paths_and_ids_stay_inside_the_component() {
        assert!(valid_relative_path("index.html"));
        assert!(valid_relative_path("parts/card.css"));
        assert!(!valid_relative_path("../secret"));
        assert!(!valid_relative_path("/etc/passwd"));
        assert!(!valid_relative_path("C:/Windows/win.ini"));
        assert!(valid_id("hero-card"));
        assert!(!valid_id("a/b"));
    }

    #[test]
    fn save_one_file_at_a_time_then_list_read_delete() {
        let root = temp_project();
        let dir = root.to_string_lossy().to_string();
        // A CSS-only save is written under .haru/components but not visible until an entry exists.
        let style = save_file(&dir, "Hero Card", "styles.css", "body{color:red}", None).unwrap();
        assert!(!style.visible);
        assert!(root.join(".haru/components/hero-card/styles.css").exists());
        save_file(
            &dir,
            "Hero Card",
            "index.html",
            "<div class=\"hero\">Hi</div>",
            Some("A hero"),
        )
        .unwrap();
        save_file(&dir, "Hero Card", "styles.css", ".hero{color:red}", None).unwrap();
        save_file(&dir, "Hero Card", "script.js", "console.log('hi')", None).unwrap();

        let listed = list(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "hero-card");
        assert_eq!(listed[0].name, "Hero Card");
        assert_eq!(listed[0].description, "A hero");
        assert_eq!(listed[0].file_count, 3);

        let component = read(&dir, "hero-card").unwrap();
        let paths: Vec<&str> = component.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["index.html", "styles.css", "script.js"]);

        delete(&dir, "hero-card").unwrap();
        assert!(list(&dir).is_empty());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn discovers_direct_tsx_components_and_legacy_folders() {
        let root = temp_project();
        let dir = root.to_string_lossy().to_string();
        let tsx_dir = root.join(".haru/components/progress-tracker");
        std::fs::create_dir_all(&tsx_dir).unwrap();
        std::fs::write(
            tsx_dir.join("ProgressTracker.tsx"),
            "export function ProgressTracker(){return null;}",
        )
        .unwrap();

        let legacy_dir = root.join("components/legacy-card");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        std::fs::write(legacy_dir.join("index.html"), "<div>legacy</div>").unwrap();

        let listed = list(&dir);
        let ids: Vec<&str> = listed.iter().map(|c| c.id.as_str()).collect();
        assert!(ids.contains(&"progress-tracker"));
        assert!(ids.contains(&"legacy-card"));
        assert_eq!(
            read(&dir, "progress-tracker").unwrap().files[0].path,
            "ProgressTracker.tsx"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn traversal_and_oversized_files_are_rejected() {
        let root = temp_project();
        let dir = root.to_string_lossy().to_string();
        assert!(save_file(&dir, "x", "../escape.html", "x", None).is_err());
        let huge = "a".repeat(MAX_FILE_BYTES + 1);
        assert!(save_file(&dir, "x", "index.html", &huge, None).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn delete_never_touches_the_legacy_components_tree() {
        let root = temp_project();
        let dir = root.to_string_lossy().to_string();
        let legacy = root.join("components/legacy-card");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("index.html"), "<div>legacy</div>").unwrap();

        // A legacy-only component is readable but cannot be deleted.
        assert!(read(&dir, "legacy-card").is_ok());
        assert!(delete(&dir, "legacy-card").is_err());
        assert!(legacy.join("index.html").exists());

        // With a canonical twin, deleting removes only the canonical copy.
        save_file(&dir, "Legacy Card", "index.html", "<div>new</div>", None).unwrap();
        delete(&dir, "legacy-card").unwrap();
        assert!(!root.join(".haru/components/legacy-card").exists());
        assert!(legacy.join("index.html").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn delete_keeps_a_recoverable_copy_inside_haru() {
        let root = temp_project();
        let dir = root.to_string_lossy().to_string();
        save_file(&dir, "Recover Me", "index.html", "<div>keep me</div>", None).unwrap();
        save_file(&dir, "Recover Me", "styles.css", ".x{color:red}", None).unwrap();

        delete(&dir, "recover-me").unwrap();
        assert!(!root.join(".haru/components/recover-me").exists());

        let trash = root.join(".haru").join(TRASH_DIR);
        let backups: Vec<PathBuf> = std::fs::read_dir(&trash)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        assert_eq!(backups.len(), 1, "one backup per delete");
        assert_eq!(
            std::fs::read_to_string(backups[0].join("index.html")).unwrap(),
            "<div>keep me</div>"
        );
        assert_eq!(
            std::fs::read_to_string(backups[0].join("styles.css")).unwrap(),
            ".x{color:red}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    fn try_symlink_dir(src: &Path, dst: &Path) -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(src, dst).is_ok()
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(src, dst).is_ok()
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (src, dst);
            false
        }
    }

    #[test]
    fn symlinked_paths_that_escape_the_component_are_refused() {
        let root = temp_project();
        let outside = temp_project();
        let dir = root.to_string_lossy().to_string();
        std::fs::write(outside.join("secret.txt"), "top secret").unwrap();
        std::fs::write(outside.join("index.html"), "<div>outside</div>").unwrap();

        let component = root.join(".haru/components/linked");
        std::fs::create_dir_all(&component).unwrap();
        std::fs::write(component.join("index.html"), "<div>inside</div>").unwrap();
        if !try_symlink_dir(&outside, &component.join("leak")) {
            // Windows without symlink privilege: the containment logic still
            // runs in the other tests, but this scenario cannot be staged.
            std::fs::remove_dir_all(&root).ok();
            std::fs::remove_dir_all(&outside).ok();
            return;
        }

        // A linked directory escaping the component is not read or listed.
        let read_back = read(&dir, "linked").unwrap();
        assert!(read_back
            .files
            .iter()
            .all(|file| !file.content.contains("top secret")));
        assert!(read_back
            .files
            .iter()
            .all(|file| file.path != "leak/secret.txt"));

        // A component folder that is itself a link to the outside is not listed.
        let evil = root.join(".haru/components/evil");
        if try_symlink_dir(&outside, &evil) {
            assert!(list(&dir).iter().all(|info| info.id != "evil"));
        }

        // Deletion removes only the canonical component; the outside tree stays.
        delete(&dir, "linked").unwrap();
        assert!(outside.join("secret.txt").exists());
        assert!(outside.join("index.html").exists());
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&outside).ok();
    }
}
