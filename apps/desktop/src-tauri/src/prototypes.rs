//! Agent UI prototypes for the Canvas tab.
//!
//! A prototype is a self-contained HTML document the agent writes before the
//! component is wired into the real app. Storing it on disk (rather than only
//! in the transcript) means the user can open the Canvas tab, interact with
//! the prototype in a sandboxed frame, request changes, and then ask the agent
//! to implement it.
//!
//! Files live in `<project>/.haru/prototypes/<id>/index.html` (+ `meta.json`).
//! Ids are slugs so a path can never escape the prototypes root.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_HTML_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PrototypeInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub updated_at: i64,
    pub size: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Prototype {
    pub info: PrototypeInfo,
    pub html: String,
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

fn roots(dir: &str) -> PathBuf {
    Path::new(dir).join(".haru").join("prototypes")
}

/// A filesystem-safe id. Only lowercase letters, digits and single hyphens.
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
        format!("prototype-{}", chrono::Utc::now().timestamp_millis())
    } else {
        out
    }
}

/// Ids come from the wire, so validate before joining a path.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

/// A pasted fragment is still a usable prototype: wrap it in a minimal page.
fn ensure_document(html: &str) -> String {
    let head = html.trim_start().to_ascii_lowercase();
    if head.starts_with("<!doctype") || head.starts_with("<html") {
        return html.to_string();
    }
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <style>html,body{{margin:0;min-height:100%;font-family:system-ui,-apple-system,'Segoe UI',sans-serif}}</style>\n\
         </head>\n<body>\n{html}\n</body>\n</html>\n"
    )
}

fn read_meta(folder: &Path) -> Meta {
    std::fs::read_to_string(folder.join("meta.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn info_for(folder: &Path, id: &str) -> Option<PrototypeInfo> {
    let html_path = folder.join("index.html");
    let meta = read_meta(folder);
    let size = std::fs::metadata(&html_path).ok()?.len() as usize;
    let modified = std::fs::metadata(&html_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
    Some(PrototypeInfo {
        id: id.to_string(),
        name: if meta.name.trim().is_empty() {
            id.replace('-', " ")
        } else {
            meta.name
        },
        description: meta.description,
        updated_at: if meta.updated_at > 0 {
            meta.updated_at
        } else {
            modified
        },
        size,
    })
}

fn folder_for(dir: &str, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err(format!("Invalid prototype id: {id}"));
    }
    let root = roots(dir);
    let folder = root.join(id);
    if !folder.starts_with(&root) {
        return Err("Prototype path escaped the project".to_string());
    }
    Ok(folder)
}

/// Save (or replace) a prototype by its slug. A full HTML document is kept
/// as-is; a fragment is wrapped in a minimal page.
pub fn save(
    dir: &str,
    name: &str,
    html: &str,
    description: Option<&str>,
) -> Result<PrototypeInfo, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("prototype_save needs a name".to_string());
    }
    let html = html.trim();
    if html.is_empty() {
        return Err("prototype_save needs html".to_string());
    }
    if html.len() > MAX_HTML_BYTES {
        return Err(format!(
            "Prototype is too large ({} bytes). Keep it under {} bytes.",
            html.len(),
            MAX_HTML_BYTES
        ));
    }
    let id = slug(name);
    let folder = folder_for(dir, &id)?;
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("Could not create the prototype folder: {e}"))?;
    let document = ensure_document(html);
    std::fs::write(folder.join("index.html"), document.as_bytes())
        .map_err(|e| format!("Could not write the prototype: {e}"))?;
    let info = PrototypeInfo {
        id: id.clone(),
        name: name.to_string(),
        description: description.unwrap_or("").trim().to_string(),
        updated_at: chrono::Utc::now().timestamp_millis(),
        size: document.len(),
    };
    let meta = Meta {
        name: info.name.clone(),
        description: info.description.clone(),
        updated_at: info.updated_at,
    };
    let _ = std::fs::write(
        folder.join("meta.json"),
        serde_json::to_string_pretty(&meta).unwrap_or_else(|_| "{}".to_string()),
    );
    crate::event_bus::publish(
        "prototype.published",
        serde_json::json!({
            "id": info.id,
            "name": info.name,
            "description": info.description,
        }),
    );
    Ok(info)
}

/// Every valid prototype in the project, newest first.
pub fn list(dir: &str) -> Vec<PrototypeInfo> {
    let root = roots(dir);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().to_string();
        if !valid_id(&id) {
            continue;
        }
        if let Some(info) = info_for(&entry.path(), &id) {
            out.push(info);
        }
    }
    out.sort_by_key(|info| std::cmp::Reverse(info.updated_at));
    out
}

pub fn read(dir: &str, id: &str) -> Result<Prototype, String> {
    let folder = folder_for(dir, id)?;
    let html = std::fs::read_to_string(folder.join("index.html"))
        .map_err(|_| format!("Prototype not found: {id}"))?;
    let info = info_for(&folder, id).ok_or_else(|| format!("Prototype not found: {id}"))?;
    Ok(Prototype { info, html })
}

pub fn delete(dir: &str, id: &str) -> Result<(), String> {
    let folder = folder_for(dir, id)?;
    if !folder.exists() {
        return Err(format!("Prototype not found: {id}"));
    }
    std::fs::remove_dir_all(&folder).map_err(|e| format!("Could not delete the prototype: {e}"))?;
    let _ = crate::event_bus::publish("prototype.deleted", serde_json::json!({ "id": id }));
    Ok(())
}

// -- Tauri commands ----------------------------------------------------------

#[tauri::command]
pub fn prototype_list(dir: String) -> Vec<PrototypeInfo> {
    list(&dir)
}

#[tauri::command]
pub fn prototype_read(dir: String, id: String) -> Result<Prototype, String> {
    read(&dir, &id)
}

#[tauri::command]
pub fn prototype_delete(dir: String, id: String) -> Result<(), String> {
    delete(&dir, &id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project() -> PathBuf {
        let root = std::env::temp_dir().join(format!("haru-proto-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn slugs_are_safe_and_stable() {
        assert_eq!(slug("Settings Card / v2!"), "settings-card-v2");
        assert_eq!(slug("  --  "), slug("  --  "));
        assert!(slug("!!").starts_with("prototype-"));
    }

    #[test]
    fn ids_reject_path_traversal() {
        assert!(valid_id("abc-123"));
        assert!(!valid_id("../secret"));
        assert!(!valid_id("a/b"));
        assert!(!valid_id(""));
        assert!(folder_for(".", "../secret").is_err());
    }

    #[test]
    fn fragments_get_a_document_wrapper() {
        let wrapped = ensure_document("<button>Save</button>");
        assert!(wrapped.starts_with("<!doctype html>"));
        assert!(wrapped.contains("<button>Save</button>"));
        let full = "<!doctype html><html><body>x</body></html>";
        assert_eq!(ensure_document(full), full);
    }

    #[test]
    fn save_list_read_and_delete_round_trip() {
        let root = temp_project();
        let dir = root.to_string_lossy().to_string();
        let info = save(&dir, "Settings Card", "<div>hello</div>", Some("A card")).unwrap();
        assert_eq!(info.id, "settings-card");
        assert!(info.size > 20);
        let listed = list(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Settings Card");
        assert_eq!(listed[0].description, "A card");
        let proto = read(&dir, "settings-card").unwrap();
        assert!(proto.html.contains("hello"));
        delete(&dir, "settings-card").unwrap();
        assert!(list(&dir).is_empty());
        assert!(delete(&dir, "settings-card").is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn oversized_and_empty_payloads_are_rejected() {
        let root = temp_project();
        let dir = root.to_string_lossy().to_string();
        assert!(save(&dir, "x", "", None).is_err());
        let huge = "a".repeat(MAX_HTML_BYTES + 1);
        assert!(save(&dir, "x", &huge, None).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn saving_the_same_name_replaces_the_prototype() {
        let root = temp_project();
        let dir = root.to_string_lossy().to_string();
        save(&dir, "Card", "<p>one</p>", None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        save(&dir, "Card", "<p>two</p>", None).unwrap();
        let listed = list(&dir);
        assert_eq!(listed.len(), 1);
        assert!(read(&dir, "card").unwrap().html.contains("two"));
        std::fs::remove_dir_all(&root).ok();
    }
}
