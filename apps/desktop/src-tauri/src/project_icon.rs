//! Project favicon discovery for sidebar glyphs.
//!
//! The rail shows a project's favicon when it has one and falls back to the
//! folder initial otherwise. Discovery is bounded and contained: only known
//! icon file names inside the project root, at most [`MAX_ICON_BYTES`], and a
//! canonicalized path that must still be under that root (a symlink cannot
//! point the read somewhere else). The bytes come back as a data URL so the
//! webview needs no extra asset protocol.

use base64::Engine;
use std::path::Path;

const MAX_ICON_BYTES: u64 = 512 * 1024;

/// Checked in order; the first readable icon wins.
const CANDIDATES: &[&str] = &[
    "favicon.ico",
    "favicon.png",
    "favicon.svg",
    "public/favicon.ico",
    "public/favicon.png",
    "public/favicon.svg",
    "app/favicon.ico",
    "app/icon.png",
    "app/icon.svg",
    "app/icon.jpg",
    "src/app/favicon.ico",
    "src/app/icon.png",
    "src/app/icon.svg",
    "static/favicon.ico",
    "static/favicon.png",
    "static/favicon.svg",
    "assets/favicon.ico",
    "assets/favicon.png",
    "assets/favicon.svg",
    "icon.png",
    "icon.svg",
    "logo.png",
    "logo.svg",
];

#[tauri::command]
pub fn project_icon(dir: String) -> Option<String> {
    let root = std::fs::canonicalize(dir.trim()).ok()?;
    if !root.is_dir() {
        return None;
    }
    for relative in CANDIDATES {
        let candidate = root.join(relative);
        let Ok(metadata) = std::fs::metadata(&candidate) else {
            continue;
        };
        if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_ICON_BYTES {
            continue;
        }
        let Ok(canonical) = std::fs::canonicalize(&candidate) else {
            continue;
        };
        if !canonical.starts_with(&root) {
            continue;
        }
        let Some(mime) = mime_for(&canonical) else {
            continue;
        };
        let Ok(bytes) = std::fs::read(&canonical) else {
            continue;
        };
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        return Some(format!("data:{mime};base64,{encoded}"));
    }
    None
}

fn mime_for(path: &Path) -> Option<&'static str> {
    match path
        .extension()?
        .to_string_lossy()
        .to_ascii_lowercase()
        .as_str()
    {
        "ico" => Some("image/x-icon"),
        "png" => Some("image/png"),
        "svg" => Some("image/svg+xml"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("haru-project-icon-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_a_public_favicon_as_a_data_url() {
        let dir = temp_dir("public");
        std::fs::create_dir_all(dir.join("public")).unwrap();
        std::fs::write(dir.join("public").join("favicon.png"), b"png-bytes").unwrap();
        let icon = project_icon(dir.to_string_lossy().to_string()).expect("icon");
        assert!(icon.starts_with("data:image/png;base64,"), "{icon}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn prefers_the_root_favicon_and_ignores_unknown_extensions() {
        let dir = temp_dir("order");
        std::fs::write(dir.join("favicon.ico"), b"ico").unwrap();
        std::fs::write(dir.join("favicon.txt"), b"nope").unwrap();
        let icon = project_icon(dir.to_string_lossy().to_string()).expect("icon");
        assert!(icon.starts_with("data:image/x-icon;base64,"), "{icon}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn missing_folder_or_no_icon_is_none() {
        assert!(project_icon("C:/definitely/not/here".to_string()).is_none());
        let dir = temp_dir("empty");
        assert!(project_icon(dir.to_string_lossy().to_string()).is_none());
        std::fs::remove_dir_all(dir).ok();
    }
}
