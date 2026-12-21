//! Read Chrome's bookmarks for the built-in browser's "Import" action.
//!
//! Only bookmarks are read. Passwords and cookies are deliberately untouched:
//! they are secrets, not browsing convenience, and copying them into another
//! runtime needs explicit platform APIs and consent.

use serde::Serialize;
use std::path::PathBuf;

const MAX_BOOKMARKS: usize = 120;

#[derive(Debug, Clone, Serialize)]
pub struct ChromeBookmark {
    pub name: String,
    pub url: String,
}

fn bookmarks_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)?
        .join("Google")
        .join("Chrome")
        .join("User Data");
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)?
        .join("Library")
        .join("Application Support")
        .join("Google")
        .join("Chrome");
    #[cfg(all(unix, not(target_os = "macos")))]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)?
        .join(".config")
        .join("google-chrome");
    let candidate = base.join("Default").join("Bookmarks");
    if candidate.exists() {
        return Some(candidate);
    }
    // A non-default profile is still a real Chrome profile.
    let profiles = std::fs::read_dir(&base).ok()?;
    for entry in profiles.flatten() {
        let path = entry.path().join("Bookmarks");
        if path.exists() {
            return Some(path);
        }
    }
    None
}

fn collect(node: &serde_json::Value, out: &mut Vec<ChromeBookmark>) {
    if out.len() >= MAX_BOOKMARKS {
        return;
    }
    if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
        for child in children {
            collect(child, out);
            if out.len() >= MAX_BOOKMARKS {
                return;
            }
        }
    }
    let Some(url) = node.get("url").and_then(|v| v.as_str()) else {
        return;
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    let name = node
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(url)
        .trim()
        .chars()
        .take(120)
        .collect::<String>();
    out.push(ChromeBookmark {
        name: if name.is_empty() {
            url.to_string()
        } else {
            name
        },
        url: url.to_string(),
    });
}

/// Flatten Chrome's bookmark tree into a bounded list of http(s) links.
#[tauri::command]
pub fn chrome_bookmarks() -> Result<Vec<ChromeBookmark>, String> {
    let path = bookmarks_path().ok_or_else(|| "No Chrome profile was found.".to_string())?;
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("Could not read Chrome bookmarks: {e}"))?;
    let value: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Chrome bookmarks are not valid JSON: {e}"))?;
    let roots = value
        .get("roots")
        .ok_or_else(|| "Chrome bookmarks have no roots section.".to_string())?;
    let mut out = Vec::new();
    for key in ["bookmark_bar", "other", "synced"] {
        if let Some(node) = roots.get(key) {
            collect(node, &mut out);
        }
    }
    if out.is_empty() {
        return Err("Chrome has no bookmarks to import.".to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_only_http_links_and_respects_the_cap() {
        let tree = serde_json::json!({
            "children": [
                { "name": "Site", "url": "https://example.com" },
                { "name": "Bad", "url": "javascript:alert(1)" },
                { "children": [{ "name": "Nested", "url": "http://localhost:3000" }] }
            ]
        });
        let mut out = Vec::new();
        collect(&tree, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].name, "Site");
        assert_eq!(out[1].url, "http://localhost:3000");
    }
}
