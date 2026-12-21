//! Multimodal prompt attachments.
//!
//! The composer can attach files to a prompt. Text files are handed to the
//! agent as a path it reads with its own tools; images are additionally
//! encoded here and sent as provider vision content parts. Everything is
//! resolved against the run's checkout (the worktree when one is active) and
//! confined to it: an attachment is never a way to read `C:\Windows` or the
//! user's secret store.
//!
//! Limits are deliberately small. A vision turn carries the image on every
//! request in the turn (and on every retry), so a handful of multi-megabyte
//! images would quietly turn a text task into an expensive one.

use std::path::{Component, Path, PathBuf};

use base64::Engine as _;
use serde::Serialize;

use crate::agent::harness::HarnessAttachment;

/// Import a dropped file into the project when it came from outside it.
///
/// Tauri drag-and-drop gives absolute paths; the harness only reads inside the
/// checkout. A file already inside the project is returned project-relative and
/// is not copied. An outside file is copied under `.haru/attachments/` so the
/// agent can read it with the same tools and the path survives a worktree run.
#[tauri::command]
pub fn harness_attachment_import(dir: String, path: String) -> Result<String, String> {
    let root = Path::new(&dir)
        .canonicalize()
        .map_err(|e| format!("project root not found: {e}"))?;
    let source = Path::new(&path)
        .canonicalize()
        .map_err(|e| format!("attachment not found: {e}"))?;
    let meta = std::fs::metadata(&source).map_err(|e| format!("attachment metadata: {e}"))?;
    if !meta.is_file() {
        return Err("Only files can be attached, not directories.".to_string());
    }
    if meta.len() > 50 * 1024 * 1024 {
        return Err("Attachment is larger than 50 MB.".to_string());
    }
    if let Ok(relative) = source.strip_prefix(&root) {
        return Ok(relative.to_string_lossy().replace('\\', "/"));
    }
    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("attachment")
        .replace(['/', '\\'], "_");
    let folder = root.join(".haru").join("attachments");
    std::fs::create_dir_all(&folder).map_err(|e| format!("create attachment folder: {e}"))?;
    let destination = folder.join(format!("{}-{name}", uuid::Uuid::new_v4()));
    std::fs::copy(&source, &destination).map_err(|e| format!("copy attachment: {e}"))?;
    let relative = destination
        .strip_prefix(&root)
        .map_err(|_| "attachment copy escaped the project".to_string())?;
    Ok(relative.to_string_lossy().replace('\\', "/"))
}

/// One pasted/imported attachment. The bytes are already on disk under
/// `.haru/attachments`; the webview only needs the relative path and metadata.
#[derive(Debug, Clone, Serialize)]
pub struct ImportedAttachment {
    pub path: String,
    pub filename: String,
    pub media_type: String,
    pub size_bytes: u64,
}

/// Import bytes from the clipboard into the project attachment folder.
///
/// Clipboard images have no filesystem path, so the normal drag/drop import
/// cannot see them. Base64 is bounded before decoding, the name is sanitised,
/// and the destination is always a fresh UUID under `.haru/attachments`.
#[tauri::command]
pub fn harness_attachment_import_bytes(
    dir: String,
    filename: String,
    media_type: String,
    data_base64: String,
) -> Result<ImportedAttachment, String> {
    if !crate::projects::is_trusted(&dir) {
        return Err("workspace is not trusted".to_string());
    }
    let root = Path::new(&dir)
        .canonicalize()
        .map_err(|e| format!("project root not found: {e}"))?;
    // 50 MiB decoded ceiling; base64 expands by ~4/3.
    if data_base64.len() > 70 * 1024 * 1024 {
        return Err("Pasted attachment is larger than 50 MB.".to_string());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data_base64.as_bytes())
        .map_err(|e| format!("pasted attachment is not valid base64: {e}"))?;
    if bytes.is_empty() {
        return Err("Pasted attachment is empty.".to_string());
    }
    if bytes.len() > 50 * 1024 * 1024 {
        return Err("Pasted attachment is larger than 50 MB.".to_string());
    }
    let mut name = filename
        .trim()
        .replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
    if name.is_empty() || name == "." || name == ".." {
        name = "pasted-image.png".to_string();
    }
    // Keep the extension, and cap the stem so a pasted name cannot dominate
    // the path or the UI chip.
    let path = Path::new(&name);
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("bin")
        .to_ascii_lowercase();
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("pasted")
        .chars()
        .take(80)
        .collect::<String>();
    let filename = format!("{stem}.{extension}");
    let folder = root.join(".haru").join("attachments");
    std::fs::create_dir_all(&folder).map_err(|e| format!("create attachment folder: {e}"))?;
    let destination = folder.join(format!("{}-{filename}", uuid::Uuid::new_v4()));
    std::fs::write(&destination, &bytes).map_err(|e| format!("write attachment: {e}"))?;
    let relative = destination
        .strip_prefix(&root)
        .map_err(|_| "attachment escaped the project".to_string())?
        .to_string_lossy()
        .replace('\\', "/");
    Ok(ImportedAttachment {
        path: relative,
        filename,
        media_type: if media_type.trim().is_empty() {
            media_type_for_path(&destination)
                .unwrap_or("application/octet-stream")
                .to_string()
        } else {
            media_type
        },
        size_bytes: bytes.len() as u64,
    })
}

/// Most images sent with one prompt. Extra images are dropped with a warning.
pub const MAX_IMAGES: usize = 4;
/// Largest single image. Providers reject much beyond this anyway.
pub const MAX_IMAGE_BYTES: u64 = 5 * 1024 * 1024;

const ALLOWED_MEDIA_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/// A validated image ready to become a `ContentPart::Image`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedImage {
    /// Project-relative path as the user attached it (or absolute when the
    /// project root was unknown), for the transcript chip.
    pub path: String,
    pub media_type: String,
    /// Raw base64 bytes, without a `data:` prefix.
    pub data: String,
}

impl EncodedImage {
    /// The provider-facing pair; the path is transcript metadata only.
    pub fn as_input(&self) -> crate::llm::types::ImageInput {
        crate::llm::types::ImageInput {
            media_type: self.media_type.clone(),
            data: self.data.clone(),
        }
    }
}

/// Largest image thumbnail returned to the webview. Bigger files keep the
/// icon-only chip rather than shipping megabytes over IPC.
pub const MAX_PREVIEW_BYTES: u64 = 2 * 1024 * 1024;

/// A `data:` URL for a transcript thumbnail. Confined to `root` exactly like
/// the vision encoder, and limited to the media types providers accept.
pub fn image_preview(root: &str, attachment: &str) -> Result<String, String> {
    let root_path = Path::new(root);
    let canonical_root = root_path
        .canonicalize()
        .unwrap_or_else(|_| root_path.to_path_buf());
    let resolved = resolve_inside(&canonical_root, attachment)?;
    if !crate::projects::is_path_trusted(&resolved.to_string_lossy()) {
        return Err("workspace is not trusted".to_string());
    }
    let media_type =
        media_type_for_path(&resolved).ok_or_else(|| "not a supported image".to_string())?;
    let metadata = std::fs::metadata(&resolved).map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("not a file".to_string());
    }
    if metadata.len() > MAX_PREVIEW_BYTES {
        return Err("preview is too large".to_string());
    }
    let bytes = std::fs::read(&resolved).map_err(|error| error.to_string())?;
    Ok(format!(
        "data:{media_type};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

/// Encode the image attachments for a turn.
///
/// Returns the accepted images and one human-readable warning per rejected
/// attachment. Warnings are surfaced as a session event and are never fatal:
/// a prompt with one broken image still runs with the rest.
pub fn encode_image_attachments(
    root: &str,
    attachments: &[HarnessAttachment],
) -> (Vec<EncodedImage>, Vec<String>) {
    let mut images = Vec::new();
    let mut warnings = Vec::new();
    if attachments.is_empty() {
        return (images, warnings);
    }

    let root_path = Path::new(root);
    let canonical_root = root_path
        .canonicalize()
        .unwrap_or_else(|_| root_path.to_path_buf());

    for attachment in attachments {
        let declared = attachment.media_type.trim().to_ascii_lowercase();
        let is_image = declared.starts_with("image/") || has_image_extension(&attachment.path);
        if !is_image {
            // A non-image attachment is still useful: its path is in the
            // prompt and the agent reads it with `read_file`.
            continue;
        }
        if images.len() >= MAX_IMAGES {
            warnings.push(format!(
                "Only the first {MAX_IMAGES} images were sent; `{}` was dropped.",
                attachment.path
            ));
            continue;
        }

        let resolved = match resolve_inside(&canonical_root, &attachment.path) {
            Ok(path) => path,
            Err(reason) => {
                warnings.push(format!(
                    "Image `{}` was not sent: {reason}.",
                    attachment.path
                ));
                continue;
            }
        };

        let media_type = if ALLOWED_MEDIA_TYPES.contains(&declared.as_str()) {
            declared
        } else {
            match media_type_for_path(&resolved) {
                Some(kind) => kind.to_string(),
                None => {
                    warnings.push(format!(
                        "Image `{}` was not sent: unsupported type ({}).",
                        attachment.path,
                        if declared.is_empty() {
                            "unknown"
                        } else {
                            declared.as_str()
                        }
                    ));
                    continue;
                }
            }
        };

        let metadata = match std::fs::metadata(&resolved) {
            Ok(metadata) => metadata,
            Err(error) => {
                warnings.push(format!(
                    "Image `{}` was not sent: {}.",
                    attachment.path, error
                ));
                continue;
            }
        };
        if !metadata.is_file() {
            warnings.push(format!(
                "Image `{}` was not sent: it is not a file.",
                attachment.path
            ));
            continue;
        }
        if metadata.len() > MAX_IMAGE_BYTES {
            warnings.push(format!(
                "Image `{}` was not sent: it is larger than {} MB.",
                attachment.path,
                MAX_IMAGE_BYTES / (1024 * 1024)
            ));
            continue;
        }

        let bytes = match std::fs::read(&resolved) {
            Ok(bytes) => bytes,
            Err(error) => {
                warnings.push(format!(
                    "Image `{}` was not sent: {}.",
                    attachment.path, error
                ));
                continue;
            }
        };
        if bytes.len() as u64 > MAX_IMAGE_BYTES {
            warnings.push(format!(
                "Image `{}` was not sent: it is larger than {} MB.",
                attachment.path,
                MAX_IMAGE_BYTES / (1024 * 1024)
            ));
            continue;
        }

        images.push(EncodedImage {
            path: attachment.path.clone(),
            media_type,
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        });
    }

    (images, warnings)
}

/// Resolve `attachment` against the checkout and refuse anything that escapes
/// it. `canonicalize` resolves `..` and symlinks, so the containment test is
/// on the real path, not the string the UI sent.
fn resolve_inside(root: &Path, attachment: &str) -> Result<PathBuf, String> {
    let raw = Path::new(attachment.trim());
    if raw.as_os_str().is_empty() {
        return Err("the path is empty".to_string());
    }
    // Absolute roots are fine as long as the result is inside the checkout;
    // the composer normally sends a relative path.
    let candidate = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        root.join(raw)
    };
    let resolved = candidate
        .canonicalize()
        .map_err(|error| format!("it could not be opened ({error})"))?;
    if !path_is_inside(root, &resolved) {
        return Err("it is outside this project".to_string());
    }
    Ok(resolved)
}

fn path_is_inside(root: &Path, path: &Path) -> bool {
    let root = normalize_for_compare(root);
    let path = normalize_for_compare(path);
    // `starts_with` compares whole components, so `/project` never matches
    // `/project-other`.
    path == root || path.starts_with(&root)
}

/// Windows paths compare case-insensitively and may carry a `\\?\` prefix
/// after canonicalization. A plain component comparison is enough here: the
/// only paths involved are the checkout root and the resolved child.
fn normalize_for_compare(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                let part = component.as_os_str();
                let lower = if cfg!(windows) {
                    part.to_string_lossy().to_ascii_lowercase()
                } else {
                    part.to_string_lossy().to_string()
                };
                out.push(lower);
            }
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
        }
    }
    out
}

fn has_image_extension(path: &str) -> bool {
    media_type_for_path(Path::new(path)).is_some()
}

fn media_type_for_path(path: &Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg") | Some("jpeg") => Some("image/jpeg"),
        Some("webp") => Some("image/webp"),
        Some("gif") => Some("image/gif"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attachment(path: &str, media_type: &str) -> HarnessAttachment {
        HarnessAttachment {
            path: path.to_string(),
            media_type: media_type.to_string(),
        }
    }

    fn temp_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("haru-attach-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    // A valid 1x1 PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn encodes_a_project_image_as_raw_base64() {
        let root = temp_root();
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/logo.png"), PNG).unwrap();

        let (images, warnings) = encode_image_attachments(
            root.to_str().unwrap(),
            &[attachment("assets/logo.png", "image/png")],
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].media_type, "image/png");
        assert!(!images[0].data.starts_with("data:"));
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&images[0].data)
                .unwrap(),
            PNG
        );
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn refuses_paths_outside_the_checkout() {
        let root = temp_root();
        let outside =
            std::env::temp_dir().join(format!("haru-outside-{}.png", uuid::Uuid::new_v4()));
        std::fs::write(&outside, PNG).unwrap();

        let (images, warnings) = encode_image_attachments(
            root.to_str().unwrap(),
            &[attachment(outside.to_str().unwrap(), "image/png")],
        );
        assert!(images.is_empty());
        assert!(warnings[0].contains("outside this project"), "{warnings:?}");

        let (images, warnings) = encode_image_attachments(
            root.to_str().unwrap(),
            &[attachment("../escape.png", "image/png")],
        );
        assert!(images.is_empty());
        assert!(!warnings.is_empty());

        std::fs::remove_dir_all(root).ok();
        std::fs::remove_file(outside).ok();
    }

    #[test]
    fn drops_unsupported_types_and_oversized_files() {
        let root = temp_root();
        std::fs::write(root.join("notes.txt"), b"hello").unwrap();
        std::fs::write(
            root.join("big.png"),
            vec![0u8; (MAX_IMAGE_BYTES + 1) as usize],
        )
        .unwrap();

        let (images, warnings) = encode_image_attachments(
            root.to_str().unwrap(),
            &[
                attachment("notes.txt", "text/plain"),
                attachment("big.png", "image/png"),
                attachment("missing.png", "image/png"),
            ],
        );
        assert!(images.is_empty());
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("larger than"));
        assert!(warnings[1].contains("could not be opened"));

        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn caps_the_number_of_images() {
        let root = temp_root();
        let mut attachments = Vec::new();
        for index in 0..(MAX_IMAGES + 2) {
            let name = format!("shot-{index}.png");
            std::fs::write(root.join(&name), PNG).unwrap();
            attachments.push(attachment(&name, "image/png"));
        }
        let (images, warnings) = encode_image_attachments(root.to_str().unwrap(), &attachments);
        assert_eq!(images.len(), MAX_IMAGES);
        assert_eq!(warnings.len(), 2);
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn infers_an_allowed_type_from_the_extension() {
        let root = temp_root();
        std::fs::write(root.join("photo.jpeg"), PNG).unwrap();
        let (images, warnings) =
            encode_image_attachments(root.to_str().unwrap(), &[attachment("photo.jpeg", "")]);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(images[0].media_type, "image/jpeg");
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn preview_is_a_data_url_and_stays_bounded() {
        let root = temp_root();
        std::fs::write(root.join("shot.png"), PNG).unwrap();
        let url = image_preview(root.to_str().unwrap(), "shot.png").unwrap();
        assert!(url.starts_with("data:image/png;base64,"), "{url}");

        std::fs::write(
            root.join("huge.png"),
            vec![0u8; (MAX_PREVIEW_BYTES + 1) as usize],
        )
        .unwrap();
        assert!(image_preview(root.to_str().unwrap(), "huge.png").is_err());
        assert!(image_preview(root.to_str().unwrap(), "../outside.png").is_err());
        std::fs::remove_dir_all(root).ok();
    }
}
