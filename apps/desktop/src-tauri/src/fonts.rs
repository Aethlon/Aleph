//! User-installed fonts.
//!
//! A font the user picks off their disk is copied into the app's data dir
//! (`<app_data>/fonts/`) and never into the repo, then handed to the webview as
//! a base64 payload the frontend turns into an `@font-face`. Persistence is the
//! directory itself: `font_list` re-scans it on every launch, so a font survives
//! a restart without a manifest that could drift out of sync with the files.

use std::fs;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde::Serialize;
use tauri::Manager;

/// The whole file has to cross IPC as base64 to become an `@font-face` source,
/// so the memory cost is paid up front. Anything larger is a variable CJK font
/// at best and a mis-picked video at worst.
const MAX_FONT_BYTES: u64 = 8 * 1024 * 1024;
/// Every accepted container has a 4-byte magic number, so a shorter file cannot
/// be one regardless of its extension.
const MIN_FONT_BYTES: u64 = 4;

const ALLOWED_EXTENSIONS: [&str; 4] = ["ttf", "otf", "woff2", "woff"];

const RESERVED_STEMS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct InstalledFont {
    /// Base name inside the font directory. This is the identity used for
    /// removal, and it is always a validated leaf name - never a path.
    pub file_name: String,
    /// CSS `font-family` the `@font-face` is registered under.
    pub family: String,
    /// Human-facing label (family + style when they differ).
    pub label: String,
    pub format: String,
    pub mime: String,
    pub weight: u16,
    pub italic: bool,
    pub size_bytes: u64,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FontIssue {
    pub source: String,
    pub message: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FontInstallResult {
    pub installed: Vec<InstalledFont>,
    pub errors: Vec<FontIssue>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FontFaceSource {
    pub file_name: String,
    pub family: String,
    pub mime: String,
    pub weight: u16,
    pub italic: bool,
    pub base64: String,
}

/// The font directory, created on demand. App data (never the repo) is the only
/// place a user-supplied binary belongs.
fn font_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("fonts");
    fs::create_dir_all(&dir).map_err(|e| format!("could not create the font directory: {}", e))?;
    Ok(dir)
}

#[tauri::command]
pub async fn font_list(app: tauri::AppHandle) -> Result<Vec<InstalledFont>, String> {
    tauri::async_runtime::spawn_blocking(move || list_inner(&app))
        .await
        .map_err(|e| format!("font_list join failed: {}", e))?
}

#[tauri::command]
pub async fn font_install(
    app: tauri::AppHandle,
    paths: Vec<String>,
) -> Result<FontInstallResult, String> {
    tauri::async_runtime::spawn_blocking(move || install_inner(&app, &paths))
        .await
        .map_err(|e| format!("font_install join failed: {}", e))?
}

#[tauri::command]
pub async fn font_remove(app: tauri::AppHandle, file_name: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || remove_inner(&app, &file_name))
        .await
        .map_err(|e| format!("font_remove join failed: {}", e))?
}

#[tauri::command]
pub async fn font_face(app: tauri::AppHandle, file_name: String) -> Result<FontFaceSource, String> {
    tauri::async_runtime::spawn_blocking(move || face_inner(&app, &file_name))
        .await
        .map_err(|e| format!("font_face join failed: {}", e))?
}

fn list_inner(app: &tauri::AppHandle) -> Result<Vec<InstalledFont>, String> {
    let dir = font_dir(app)?;
    let entries =
        fs::read_dir(&dir).map_err(|e| format!("could not read the font directory: {}", e))?;
    let mut fonts = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        match inspect(&dir, &name) {
            Ok(font) => fonts.push(font),
            // A file that cannot be described is a leftover from an interrupted
            // copy or a hand-dropped file; it is skipped rather than listed as
            // something the UI cannot use.
            Err(_) => continue,
        }
    }
    fonts.sort_by_key(|f| f.label.to_lowercase());
    Ok(fonts)
}

fn install_inner(app: &tauri::AppHandle, paths: &[String]) -> Result<FontInstallResult, String> {
    let dir = font_dir(app)?;
    let mut installed = Vec::new();
    let mut errors = Vec::new();
    for raw in paths {
        match install_one(&dir, raw) {
            Ok(font) => installed.push(font),
            Err(message) => errors.push(FontIssue {
                source: raw.clone(),
                message,
            }),
        }
    }
    // A batch is reported as one result rather than a hard failure: picking six
    // fonts and having two rejected must still install the other four, and the
    // two rejections come back as `errors` for the UI to show.
    Ok(FontInstallResult { installed, errors })
}

fn install_one(dir: &Path, raw: &str) -> Result<InstalledFont, String> {
    let src = Path::new(raw);
    let base = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let file_name = validate_file_name(&base)?;
    let format = format_from_extension(&file_name)?;

    let meta = fs::metadata(src).map_err(|e| format!("{} could not be read: {}", file_name, e))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", file_name));
    }
    let size = meta.len();
    if size < MIN_FONT_BYTES {
        return Err(format!("{} is too small to be a font", file_name));
    }
    if size > MAX_FONT_BYTES {
        return Err(format!(
            "{} is larger than the {} MB install limit",
            file_name,
            MAX_FONT_BYTES / 1024 / 1024
        ));
    }

    let head = read_prefix(src, 12)?;
    let detected = format_from_magic(&head)?;
    if detected != format {
        return Err(format!(
            "{} is not a {} file (its contents are {})",
            file_name, format, detected
        ));
    }

    let dest = dir.join(&file_name);
    if dest.exists() {
        return Err(format!(
            "{} is already installed - remove it before installing it again",
            file_name
        ));
    }

    let bytes = fs::read(src).map_err(|e| format!("{} could not be read: {}", file_name, e))?;
    let descriptor = describe_sfnt(&bytes);
    let family = descriptor
        .as_ref()
        .map(|d| d.family.clone())
        .unwrap_or_else(|| family_from_file_name(&file_name));
    let weight = descriptor.as_ref().map(|d| d.weight).unwrap_or(400);
    let italic = descriptor.as_ref().map(|d| d.italic).unwrap_or(false);

    // Two files that claim the same (family, weight, italic) cannot both be
    // registered: the second `@font-face` would silently win and the first
    // would be dead weight on disk. Refuse rather than guess.
    if let Some(clash) = list_inner_from_dir(dir)?
        .iter()
        .find(|f| f.family == family && f.weight == weight && f.italic == italic)
    {
        return Err(format!(
            "{} is already installed as {} - remove it first",
            family, clash.file_name
        ));
    }

    fs::write(&dest, &bytes).map_err(|e| format!("{} could not be installed: {}", file_name, e))?;
    // A copy that landed truncated is worse than no copy: remove it so the next
    // scan cannot rediscover a file that will never load.
    if fs::metadata(&dest).map(|m| m.len()).unwrap_or(0) != bytes.len() as u64 {
        let _ = fs::remove_file(&dest);
        return Err(format!(
            "{} could not be installed (short write)",
            file_name
        ));
    }

    let mime = mime_for(&format).to_string();
    Ok(InstalledFont {
        label: label_for(&family, descriptor.as_ref()),
        family,
        file_name,
        format,
        mime,
        weight,
        italic,
        size_bytes: size,
    })
}

fn remove_inner(app: &tauri::AppHandle, file_name: &str) -> Result<(), String> {
    let dir = font_dir(app)?;
    let path = resolve_installed(&dir, file_name)?;
    if !path.exists() {
        return Err(format!("{} is not installed", file_name));
    }
    fs::remove_file(&path).map_err(|e| format!("{} could not be removed: {}", file_name, e))
}

fn face_inner(app: &tauri::AppHandle, file_name: &str) -> Result<FontFaceSource, String> {
    let dir = font_dir(app)?;
    let path = resolve_installed(&dir, file_name)?;
    let meta = fs::metadata(&path).map_err(|_| format!("{} is not installed", file_name))?;
    if meta.len() > MAX_FONT_BYTES {
        return Err(format!(
            "{} is larger than the {} MB load limit",
            file_name,
            MAX_FONT_BYTES / 1024 / 1024
        ));
    }
    let bytes = fs::read(&path).map_err(|e| format!("{} could not be read: {}", file_name, e))?;
    let font = inspect(&dir, file_name)?;
    Ok(FontFaceSource {
        file_name: font.file_name,
        family: font.family,
        mime: font.mime,
        weight: font.weight,
        italic: font.italic,
        base64: BASE64.encode(&bytes),
    })
}

fn list_inner_from_dir(dir: &Path) -> Result<Vec<InstalledFont>, String> {
    let mut fonts = Vec::new();
    let entries =
        fs::read_dir(dir).map_err(|e| format!("could not read the font directory: {}", e))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        if let Ok(font) = inspect(dir, &name) {
            fonts.push(font);
        }
    }
    Ok(fonts)
}

fn inspect(dir: &Path, file_name: &str) -> Result<InstalledFont, String> {
    let path = resolve_installed(dir, file_name)?;
    let meta =
        fs::metadata(&path).map_err(|e| format!("{} could not be read: {}", file_name, e))?;
    let bytes = fs::read(&path).map_err(|e| format!("{} could not be read: {}", file_name, e))?;
    let format = format_from_magic(bytes.get(0..4).ok_or("truncated")?)?;
    let descriptor = describe_sfnt(&bytes);
    let family = descriptor
        .as_ref()
        .map(|d| d.family.clone())
        .unwrap_or_else(|| family_from_file_name(file_name));
    let mime = mime_for(&format).to_string();
    Ok(InstalledFont {
        label: label_for(&family, descriptor.as_ref()),
        family,
        file_name: file_name.to_string(),
        format,
        mime,
        weight: descriptor.as_ref().map(|d| d.weight).unwrap_or(400),
        italic: descriptor.as_ref().map(|d| d.italic).unwrap_or(false),
        size_bytes: meta.len(),
    })
}

fn resolve_installed(dir: &Path, file_name: &str) -> Result<PathBuf, String> {
    let safe = validate_file_name(file_name)?;
    let path = dir.join(&safe);
    // Defence in depth: `validate_file_name` already refuses separators, so this
    // can only ever be a direct child of the font directory.
    if path.parent() != Some(dir) {
        return Err("that is not an installed font".to_string());
    }
    Ok(path)
}

fn read_prefix(path: &Path, len: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut file = fs::File::open(path).map_err(|e| format!("could not be read: {}", e))?;
    let mut buf = vec![0u8; len];
    let mut filled = 0usize;
    while filled < len {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) => return Err(format!("could not be read: {}", e)),
        }
    }
    buf.truncate(filled);
    Ok(buf)
}

fn extension_of(file_name: &str) -> String {
    Path::new(file_name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn format_from_extension(file_name: &str) -> Result<String, String> {
    let ext = extension_of(file_name);
    if ALLOWED_EXTENSIONS.contains(&ext.as_str()) {
        Ok(ext)
    } else {
        Err(format!(
            "{} is not a supported font file (.ttf, .otf, .woff2, .woff)",
            file_name
        ))
    }
}

/// Magic bytes win over the extension: a `.ttf` that is really a zip is the case
/// that matters, and a renamed font is not a font.
fn format_from_magic(head: &[u8]) -> Result<String, String> {
    let sig = head.get(0..4).ok_or("the file is too short to be a font")?;
    match sig {
        [0x00, 0x01, 0x00, 0x00] | [b't', b'r', b'u', b'e'] | [b't', b't', b'c', b'f'] => {
            Ok("ttf".to_string())
        }
        [b'O', b'T', b'T', b'O'] => Ok("otf".to_string()),
        [b'w', b'O', b'F', b'F'] => Ok("woff".to_string()),
        [b'w', b'O', b'F', b'2'] => Ok("woff2".to_string()),
        _ => Err("this file is not a font".to_string()),
    }
}

fn mime_for(format: &str) -> &'static str {
    match format {
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        _ => "font/woff2",
    }
}

/// Every name the app stores or looks up has to survive being a file name on
/// every platform we ship, so validation is allowlist-shaped rather than a
/// denylist: anything not explicitly fine is refused.
fn validate_file_name(file_name: &str) -> Result<String, String> {
    if file_name.is_empty() {
        return Err("the file has no name".to_string());
    }
    if file_name.len() > 96 {
        return Err("the file name is too long".to_string());
    }
    if file_name == "." || file_name == ".." || file_name.starts_with('.') {
        return Err("that file name is not allowed".to_string());
    }
    if file_name.ends_with(' ') || file_name.ends_with('.') {
        return Err("that file name is not allowed".to_string());
    }
    if file_name.chars().any(|c| {
        matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
    }) {
        return Err("that file name is not allowed".to_string());
    }
    let stem = file_name
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    if RESERVED_STEMS.contains(&stem.as_str()) {
        return Err("that file name is reserved by the operating system".to_string());
    }
    format_from_extension(file_name)?;
    Ok(file_name.to_string())
}

fn label_for(family: &str, descriptor: Option<&FontDescriptor>) -> String {
    match descriptor {
        Some(d) if !d.style.is_empty() => format!("{} {}", family, d.style),
        _ => family.to_string(),
    }
}

fn be_u16(bytes: &[u8], off: usize) -> Option<u16> {
    let s = bytes.get(off..off + 2)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

fn be_u32(bytes: &[u8], off: usize) -> Option<u32> {
    let s = bytes.get(off..off + 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontDescriptor {
    pub family: String,
    pub style: String,
    pub weight: u16,
    pub italic: bool,
}

/// Read the family / style / weight out of an sfnt container's tables.
///
/// Returns `None` for anything that is not a plain sfnt (woff and woff2 keep
/// their tables brotli-compressed, so the name table is not readable without a
/// decompressor) and for containers that are damaged - the caller falls back to
/// the file name there, which is the same thing a browser does when a family
/// name is unavailable.
pub fn describe_sfnt(bytes: &[u8]) -> Option<FontDescriptor> {
    let signature = bytes.get(0..4)?;
    let base = match signature {
        [0x00, 0x01, 0x00, 0x00] | [b't', b'r', b'u', b'e'] => 0usize,
        [b't', b't', b'c', b'f'] => be_u32(bytes, 12)? as usize,
        [b'O', b'T', b'T', b'O'] => 0usize,
        _ => return None,
    };
    let num_tables = be_u16(bytes, base + 4)? as usize;
    if num_tables == 0 || num_tables > 512 {
        return None;
    }

    let mut name: Option<(usize, usize)> = None;
    let mut os2: Option<usize> = None;
    let mut head: Option<usize> = None;
    for i in 0..num_tables {
        let rec = base + 12 + i * 16;
        let tag = bytes.get(rec..rec + 4)?;
        let off = be_u32(bytes, rec + 8)? as usize;
        let len = be_u32(bytes, rec + 12)? as usize;
        if off.checked_add(len)? > bytes.len() {
            continue;
        }
        match tag {
            b"name" => name = Some((off, len)),
            b"OS/2" => os2 = Some(off),
            b"head" => head = Some(off),
            _ => {}
        }
    }

    let (family, style) = match name {
        Some((off, _)) => read_names(bytes, off)?,
        None => (None, None),
    };
    let family = family?;
    let style = style.unwrap_or_default();

    let weight = os2
        .and_then(|o| be_u16(bytes, o + 4))
        .map(|w| w.clamp(1, 1000))
        .unwrap_or(400);
    let bold = head
        .filter(|h| be_u32(bytes, h + 12) == Some(0x5F0F_3CF5))
        .and_then(|h| be_u16(bytes, h + 44))
        .map(|m| m & 0x01 != 0)
        .unwrap_or(false);
    let slanted = os2
        .and_then(|o| be_u16(bytes, o + 62))
        .map(|f| f & 0x0001 != 0)
        .unwrap_or(false);
    let italic = slanted
        || head
            .filter(|h| be_u32(bytes, h + 12) == Some(0x5F0F_3CF5))
            .and_then(|h| be_u16(bytes, h + 44))
            .map(|m| m & 0x02 != 0)
            .unwrap_or(false);

    Some(FontDescriptor {
        family,
        style,
        weight: if bold { weight.max(700) } else { weight },
        italic,
    })
}

/// Best available family name (typographic family 16, else legacy family 1) and
/// the style string (subfamily 17, else 2), decoded from the `name` table.
fn read_names(bytes: &[u8], name_off: usize) -> Option<(Option<String>, Option<String>)> {
    let count = be_u16(bytes, name_off + 2)? as usize;
    if count == 0 || count > 4096 {
        return None;
    }
    // stringOffset is relative to the start of the name table.
    let storage = name_off + be_u16(bytes, name_off + 4)? as usize;
    if storage > bytes.len() {
        return None;
    }

    let mut best_family: Option<(u8, String)> = None;
    let mut best_style: Option<(u8, String)> = None;

    for i in 0..count {
        let rec = name_off + 6 + i * 12;
        let platform = be_u16(bytes, rec)?;
        let encoding = be_u16(bytes, rec + 2)?;
        let name_id = be_u16(bytes, rec + 6)?;
        let len = be_u16(bytes, rec + 8)? as usize;
        let off = be_u16(bytes, rec + 10)? as usize;
        let start = storage.checked_add(off)?;
        let raw = bytes.get(start..start.checked_add(len)?)?;
        let text = match decode_name_string(platform, encoding, raw) {
            Some(t) => clean_name(&t),
            None => continue,
        };
        if text.is_empty() {
            continue;
        }
        // Rank: name id first, then the platform that decodes most faithfully.
        let (id_rank, sink) = match name_id {
            16 => (0u8, &mut best_family),
            1 => (1u8, &mut best_family),
            4 => (2u8, &mut best_family),
            6 => (3u8, &mut best_family),
            17 => (0u8, &mut best_style),
            2 => (1u8, &mut best_style),
            _ => continue,
        };
        let score = id_rank * 4 + platform_rank(platform, encoding);
        let better = sink.as_ref().map(|(s, _)| score < *s).unwrap_or(true);
        if better {
            *sink = Some((score, text));
        }
    }

    Some((best_family.map(|(_, t)| t), best_style.map(|(_, t)| t)))
}

fn platform_rank(platform: u16, encoding: u16) -> u8 {
    match (platform, encoding) {
        (3, 1) | (0, 0) | (0, 1) | (0, 3) | (0, 4) => 0,
        (3, 10) => 1,
        (1, 0) => 2,
        _ => 3,
    }
}

fn decode_name_string(platform: u16, encoding: u16, raw: &[u8]) -> Option<String> {
    match platform {
        0 | 3 => {
            if !raw.len().is_multiple_of(2) {
                return None;
            }
            let units: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&units).ok()
        }
        1 if encoding == 0 => Some(raw.iter().map(|b| *b as char).collect()),
        _ => None,
    }
}

fn clean_name(raw: &str) -> String {
    let joined = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    let collapsed = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > 64 {
        collapsed.chars().take(64).collect()
    } else {
        collapsed
    }
}

/// Best-effort family for containers whose tables cannot be read. Title-casing
/// the file stem matches what a user named the file on disk, which is far more
/// recognisable than the raw `intervar-latin-wght-normal`.
pub fn family_from_file_name(file_name: &str) -> String {
    let stem = Path::new(file_name)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| file_name.to_string());
    let words: Vec<String> = stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() {
        "Installed font".to_string()
    } else {
        words.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal_and_reserved_names() {
        assert!(validate_file_name("../evil.ttf").is_err());
        assert!(validate_file_name("..\\evil.ttf").is_err());
        assert!(validate_file_name("a/b.ttf").is_err());
        assert!(validate_file_name("a\\b.ttf").is_err());
        assert!(validate_file_name("C:evil.ttf").is_err());
        assert!(validate_file_name("NUL.ttf").is_err());
        assert!(validate_file_name(".hidden.ttf").is_err());
        assert!(validate_file_name("trailing.ttf ").is_err());
        assert!(validate_file_name("bad.txt").is_err());
        assert!(validate_file_name("").is_err());
        assert_eq!(
            validate_file_name("Inter-Regular.ttf").unwrap(),
            "Inter-Regular.ttf"
        );
    }

    #[test]
    fn magic_bytes_beat_the_extension() {
        assert_eq!(format_from_magic(&[0x00, 0x01, 0x00, 0x00]).unwrap(), "ttf");
        assert_eq!(format_from_magic(b"OTTO").unwrap(), "otf");
        assert_eq!(format_from_magic(b"wOF2").unwrap(), "woff2");
        assert_eq!(format_from_magic(b"wOFF").unwrap(), "woff");
        assert!(format_from_magic(b"PK\x03\x04").is_err());
        assert!(format_from_magic(b"ab").is_err());
    }

    #[test]
    fn derives_a_family_from_the_file_name_when_tables_are_unreadable() {
        assert_eq!(
            family_from_file_name("inter-var-latin.woff2"),
            "Inter Var Latin"
        );
        assert_eq!(
            family_from_file_name("FiraCode-Regular.ttf"),
            "FiraCode Regular"
        );
        assert_eq!(family_from_file_name("___.ttf"), "Installed font");
    }

    /// A hand-built sfnt with a `name` table, so the parser is exercised without
    /// shipping a font binary in the repo.
    fn sfnt_with_name(records: &[(u16, u16, u16, &str)]) -> Vec<u8> {
        let mut name_table: Vec<u8> = Vec::new();
        name_table.extend_from_slice(&0u16.to_be_bytes());
        name_table.extend_from_slice(&(records.len() as u16).to_be_bytes());
        name_table.extend_from_slice(&((6 + records.len() * 12) as u16).to_be_bytes());
        let mut strings: Vec<u8> = Vec::new();
        let mut record_bytes: Vec<u8> = Vec::new();
        for (platform, name_id, _encoding, text) in records {
            let units: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
            record_bytes.extend_from_slice(&platform.to_be_bytes());
            record_bytes.extend_from_slice(&0u16.to_be_bytes());
            record_bytes.extend_from_slice(&0u16.to_be_bytes());
            record_bytes.extend_from_slice(&name_id.to_be_bytes());
            record_bytes.extend_from_slice(&(units.len() as u16).to_be_bytes());
            record_bytes.extend_from_slice(&(strings.len() as u16).to_be_bytes());
            strings.extend_from_slice(&units);
        }
        name_table.extend_from_slice(&record_bytes);
        name_table.extend_from_slice(&strings);

        let header = 12 + 16;
        let name_off = header;
        let mut out: Vec<u8> = Vec::new();
        out.extend_from_slice(&[0x00, 0x01, 0x00, 0x00]);
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(b"name");
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&(name_off as u32).to_be_bytes());
        out.extend_from_slice(&(name_table.len() as u32).to_be_bytes());
        out.extend_from_slice(&name_table);
        out
    }

    #[test]
    fn reads_the_family_out_of_the_name_table() {
        let bytes = sfnt_with_name(&[(3, 1, 0x409, "Inter"), (3, 2, 0x409, "Bold")]);
        let d = describe_sfnt(&bytes).expect("descriptor");
        assert_eq!(d.family, "Inter");
        assert_eq!(d.style, "Bold");
        assert_eq!(d.weight, 400);
        assert!(!d.italic);
    }

    #[test]
    fn prefers_the_typographic_family() {
        let bytes = sfnt_with_name(&[(3, 1, 0x409, "Inter"), (3, 16, 0x409, "Inter Display")]);
        assert_eq!(describe_sfnt(&bytes).unwrap().family, "Inter Display");
    }

    #[test]
    fn returns_nothing_for_compressed_containers() {
        assert!(describe_sfnt(b"wOF2").is_none());
        assert!(describe_sfnt(b"wOFF").is_none());
        assert!(describe_sfnt(b"not a font at all").is_none());
    }
}
