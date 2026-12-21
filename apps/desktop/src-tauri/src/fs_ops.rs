//! Filesystem operations for the editor and file viewer.
//!
//! Exposed Tauri commands:
//!   • `fs_write_file`        — save buffer to disk (utf-8 only, length capped)
//!   • `fs_create_file`       — new file (fails if exists, creates parents)
//!   • `fs_create_dir`        — mkdir -p semantics
//!   • `fs_rename_path`       — rename/move; fails if target exists
//!   • `fs_delete_path`       — delete file/dir (recycle bin or permanent)
//!   • `fs_exists`            — existence probe
//!   • `fs_run_file`          — pick a runner for the file's extension and
//!                               write that runner's command into a PTY session
//!   • `viewer_kind`          — sniff a path: text / image / pdf / binary / too_large
//!   • `viewer_read_chunk`    — read up to N bytes starting at offset (hex view)
//!   • `fs_read_text`         — read as CLASSIFIED text: encoding, line ending,
//!                               BOM and mtime, or an actionable refusal. New;
//!                               `read_file` (lib.rs) is untouched for the
//!                               callers - search, harness sync - that need a
//!                               bare string.
//!
//! v1.0 keeps fs ops lightweight on purpose. Every command is contained to the
//! active project root (REQ-15.5) via `agent_tools::check_scope`: the frontend
//! passes it as the optional `sandboxRoot` argument. While a caller still omits
//! that argument the check is skipped (with a warning) and only the byte cap and
//! the denylist apply - callers must pass the project dir to get containment.
//!
//! ## Reading
//!
//! [`content`] holds the byte-level classifier and decoder (Zed's
//! `file_content.rs` / `worktree.rs` decisions) and [`reload`] holds the guard
//! that decides whether a reload may be applied at all. Two properties are
//! load-bearing and are asserted by tests, not by comment:
//!
//!   * **A reload is never a blind overwrite.** The caller must run the fresh
//!     bytes back through [`content::analyze_byte_content`] (the file may have
//!     been replaced since it was opened, exactly as Zed re-checks at
//!     `buffer.rs:1699`) and must gate the write on
//!     [`reload::decide_reload`]. A stale diff produces a conflict, never a
//!     silent clobber.
//!   * **A guess never becomes data.** A file that is not confidently UTF-8 is
//!     refused with a cause. A lossy decode would put U+FFFD in the buffer and
//!     the next save would write it over the original bytes.
//!
//! ## What is deliberately NOT here
//!
//! No Rope, and no incremental/streaming read *into a Rope*. HARU hands the
//! editor a `String` over IPC, so there is no rope to stream into and no
//! partial-render win to chase; the block-at-a-time read in [`content`] exists
//! only to keep peak memory at one copy and to validate per block. See
//! `content.rs`'s module note.

#[path = "fs_ops/content.rs"]
pub mod content;
#[path = "fs_ops/reload.rs"]
pub mod reload;

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

const MAX_TEXT_BYTES: u64 = content::MAX_EDITABLE_BYTES; // editor buffer cap
const MAX_VIEWER_BYTES: u64 = 200 * 1024 * 1024; // viewer outright refuses past this

/// Resolve a caller-supplied path and contain it to the project root.
/// `sandbox_root` arrives from the frontend as `sandboxRoot`; a relative path is
/// joined onto that root so a bare `src/main.rs` cannot be re-pointed elsewhere.
fn scoped(path: &str, sandbox_root: Option<&str>) -> Result<PathBuf, String> {
    scoped_access(path, sandbox_root, haru_host::RootAccess::Read)
}

/// Mutating fs operations: a `read` workspace grant cannot authorize a write.
fn scoped_write(path: &str, sandbox_root: Option<&str>) -> Result<PathBuf, String> {
    scoped_access(path, sandbox_root, haru_host::RootAccess::Write)
}

/// Executing a file needs exec access at a granted root.
fn scoped_exec(path: &str, sandbox_root: Option<&str>) -> Result<PathBuf, String> {
    scoped_access(path, sandbox_root, haru_host::RootAccess::Exec)
}

fn scoped_access(
    path: &str,
    sandbox_root: Option<&str>,
    need: haru_host::RootAccess,
) -> Result<PathBuf, String> {
    let p = strip_unc(PathBuf::from(path));
    let Some(root) = sandbox_root.map(str::trim).filter(|r| !r.is_empty()) else {
        tracing::warn!(
            path = %p.display(),
            "fs command invoked without sandboxRoot - path-scope check skipped"
        );
        return Ok(p);
    };
    let joined = if p.is_relative() {
        strip_unc(PathBuf::from(root)).join(&p)
    } else {
        p
    };
    crate::agent_tools::check_scope_access(&joined, root, need)?;
    Ok(joined)
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ViewerKind {
    Directory {
        size: u64,
    },
    Text {
        size: u64,
        encoding: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        line_ending: Option<&'static str>,
    },
    Image {
        size: u64,
        mime: String,
    },
    Pdf {
        size: u64,
    },
    Binary {
        size: u64,
        /// What the classifier matched. Absent when the file was called binary
        /// on control-character density rather than a magic number - a refusal
        /// the user can act on has to say *why*.
        #[serde(skip_serializing_if = "Option::is_none")]
        cause: Option<&'static str>,
    },
    TooLarge {
        size: u64,
    },
}

#[tauri::command]
pub async fn viewer_kind(path: String, sandbox_root: Option<String>) -> Result<ViewerKind, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = scoped(&path, sandbox_root.as_deref())?;
        let meta = fs::metadata(&p).map_err(|e| e.to_string())?;

        if meta.is_dir() {
            return Ok(ViewerKind::Directory { size: meta.len() });
        }

        let size = meta.len();

        if size > MAX_VIEWER_BYTES {
            return Ok(ViewerKind::TooLarge { size });
        }

        // Cheap extension hint first.
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());

        let mime_for_ext = |e: &str| -> Option<(&'static str, &'static str)> {
            Some(match e {
                "png" => ("image/png", "png"),
                "jpg" | "jpeg" => ("image/jpeg", "jpeg"),
                "gif" => ("image/gif", "gif"),
                "webp" => ("image/webp", "webp"),
                "svg" => ("image/svg+xml", "svg"),
                "bmp" => ("image/bmp", "bmp"),
                "ico" => ("image/x-icon", "ico"),
                _ => return None,
            })
        };

        if let Some(ref e) = ext {
            if let Some((mime, _)) = mime_for_ext(e) {
                return Ok(ViewerKind::Image {
                    size,
                    mime: mime.to_string(),
                });
            }
            if e == "pdf" {
                return Ok(ViewerKind::Pdf { size });
            }
        }

        // Classify from the first `FILE_ANALYSIS_BYTES` ONLY. The previous
        // shape read 64 bytes and called anything under 30% non-printable
        // "text", which both mis-read real binaries and refused every
        // accented/CJK file (every high byte counted as non-printable).
        let mut head = vec![0u8; content::FILE_ANALYSIS_BYTES];
        let read = read_first_bytes(&p, &mut head).unwrap_or(0);
        head.truncate(read);

        // A BOM is a definitive encoding statement, so it outranks the
        // heuristic - including for UTF-16, whose BOM is also its null-parity
        // signal and would otherwise never be reached.
        if let Some((encoding, _, is_utf16)) = bom_encoding(&head) {
            return Ok(ViewerKind::Text {
                size,
                encoding,
                line_ending: Some(guess_line_ending(&head, is_utf16).as_str()),
            });
        }

        Ok(match content::analyze_byte_content(&head) {
            content::ByteContent::Binary => ViewerKind::Binary {
                size,
                cause: content::known_binary_cause(&head),
            },
            content::ByteContent::Utf16Le => ViewerKind::Text {
                size,
                encoding: "utf-16le",
                line_ending: Some(content::detect_line_ending_bytes(&head).as_str()),
            },
            content::ByteContent::Utf16Be => ViewerKind::Text {
                size,
                encoding: "utf-16be",
                line_ending: Some(content::detect_line_ending_bytes(&head).as_str()),
            },
            // No evidence against text. A BOM-less empty file is text; the
            // decode step is where an actually-invalid file gets refused.
            content::ByteContent::Unknown => ViewerKind::Text {
                size,
                encoding: "utf-8",
                line_ending: Some(content::detect_line_ending_bytes(&head).as_str()),
            },
        })
    })
    .await
    .map_err(|e| format!("viewer_kind join failed: {}", e))?
}

#[tauri::command]
pub async fn viewer_read_chunk(
    path: String,
    offset: u64,
    len: u32,
    sandbox_root: Option<String>,
) -> Result<Vec<u8>, String> {
    use std::io::{Read, Seek, SeekFrom};

    tauri::async_runtime::spawn_blocking(move || {
        let p = scoped(&path, sandbox_root.as_deref())?;
        let mut f = fs::File::open(&p).map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; len.min(1024 * 1024) as usize]; // cap at 1MB per chunk
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        buf.truncate(n);
        Ok(buf)
    })
    .await
    .map_err(|e| format!("viewer_read_chunk join failed: {}", e))?
}

// -- Classified text read -----------------------------------------------------

/// A successful classified read. Line endings are REPORTED, never normalised —
/// see `content.rs`'s module note for why normalising here would rewrite the
/// file on the next save.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextFile {
    pub path: String,
    pub content: String,
    pub encoding: &'static str,
    pub has_bom: bool,
    /// "lf" | "crlf" | "none"
    pub line_ending: &'static str,
    pub size_bytes: u64,
    /// ms since the unix epoch, or null if the filesystem will not say. The
    /// cheap token a caller compares across a reload to notice the file moved.
    pub mtime_ms: Option<u64>,
}

/// A refusal that carries its own next action. Zed's rule (`invalid_item_view.rs`
/// `InvalidItemView`) is that an unopenable file gets a centred message, the
/// ROOT CAUSE, and an "Open in Default App" button - not a dead error. The
/// project panel additionally strips "Try Again" for the too-large case
/// (`project_panel.rs:966-968`), because retrying a refusal that is a property
/// of the file is a red herring. Both facts are encoded here: `cause` is always
/// present, and `retryable` is false for the two size refusals.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileRefusal {
    pub path: String,
    /// "binary" | "too_large" | "undecodable" | "not_a_file" | "io"
    pub reason: &'static str,
    /// The one-line root cause, suitable for display as-is.
    pub cause: String,
    /// "size" is the one that carries a size for the UI to show.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// False when "Try Again" would be misleading. See the note above.
    pub retryable: bool,
}

impl FileRefusal {
    fn from_read_error(path: &str, e: content::ReadError) -> Self {
        let (reason, size_bytes, retryable) = match &e {
            content::ReadError::Binary { .. } => ("binary", None, false),
            content::ReadError::Undecodable { .. } => ("undecodable", None, false),
            // A size refusal is a property of the file. Nothing about retrying
            // makes a 6 GB file openable - this is Zed's "strip Try Again".
            content::ReadError::TooLarge { size_bytes, .. } => {
                ("too_large", Some(*size_bytes), false)
            }
            content::ReadError::NotAFile => ("not_a_file", None, true),
            // The only genuinely transient class: the disk or the path may
            // come back.
            content::ReadError::Io(_) => ("io", None, true),
        };
        FileRefusal {
            path: path.to_string(),
            reason,
            cause: e.to_string(),
            size_bytes,
            retryable,
        }
    }
}

/// Read a file as classified text, or refuse with an actionable reason.
///
/// This is the editor's read path. It is deliberately a NEW command rather than
/// a change to `read_file`: `read_file` is a plain `read_to_string` with no
/// classification, and it is what workspace search and the harness sync call.
/// Changing its shape would break those. `read_file` stays exactly as it is;
/// callers that want classification, an encoding, a line ending and a refusal
/// come here instead.
///
/// The returned `mtime_ms` is the half of the reload guard that lives on this
/// side of IPC: a caller reads the file, keeps `mtime_ms` alongside the buffer
/// version, and on the next reload re-reads and compares before writing
/// anything back. The other half — `reload::decide_reload` — refuses the write
/// when the buffer moved.
#[tauri::command]
pub async fn fs_read_text(
    path: String,
    sandbox_root: Option<String>,
) -> Result<TextFile, FileRefusal> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = scoped(&path, sandbox_root.as_deref()).map_err(|e| {
            FileRefusal::from_read_error(
                &path,
                content::ReadError::Io(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    e,
                )),
            )
        })?;
        let opened = content::read_text_file(&p, MAX_TEXT_BYTES)
            .map_err(|e| FileRefusal::from_read_error(&path, e))?;
        Ok(TextFile {
            path,
            content: opened.content,
            encoding: opened.encoding,
            has_bom: opened.has_bom,
            line_ending: opened.line_ending.as_str(),
            size_bytes: opened.size_bytes,
            mtime_ms: opened.mtime_ms,
        })
    })
    .await
    .map_err(|e| {
        FileRefusal::from_read_error(
            "",
            content::ReadError::Io(std::io::Error::other(e.to_string())),
        )
    })?
}

/// The BOM's encoding, if the bytes start with one. Shared with `content`
/// rather than duplicated, so the viewer's verdict and the reader's can never
/// disagree about what a BOM means.
fn bom_encoding(head: &[u8]) -> Option<(&'static str, usize, bool)> {
    if head.starts_with(b"\xEF\xBB\xBF") {
        return Some(("utf-8", 3, false));
    }
    if head.starts_with(b"\x00\x00\xFE\xFF") || head.starts_with(b"\xFF\xFE\x00\x00") {
        return None; // UTF-32: we cannot decode it, and guessing is not an option.
    }
    if head.starts_with(b"\xFF\xFE") {
        return Some(("utf-16le", 2, true));
    }
    if head.starts_with(b"\xFE\xFF") {
        return Some(("utf-16be", 2, true));
    }
    None
}

/// Line ending from a raw head. UTF-16's newline is two bytes, so a byte scan
/// has to step by the code-unit width or it will never see the `\n`.
fn guess_line_ending(head: &[u8], is_utf16: bool) -> content::LineEnding {
    if !is_utf16 {
        return content::detect_line_ending_bytes(head);
    }
    let step = 2;
    for i in (0..head.len().saturating_sub(step)).step_by(step) {
        // Little-endian: 0x0A 0x00. Big-endian: 0x00 0x0A.
        if head[i] == b'\n' || head[i + 1] == b'\n' {
            let nl = if head[i] == b'\n' { i } else { i + 1 };
            return if nl > 0 && head[nl - 1] == b'\r' {
                content::LineEnding::Crlf
            } else {
                content::LineEnding::Lf
            };
        }
    }
    content::LineEnding::None
}

#[tauri::command]
pub async fn fs_write_file(
    path: String,
    content: String,
    sandbox_root: Option<String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = scoped_write(&path, sandbox_root.as_deref())?;

        if content.len() as u64 > MAX_TEXT_BYTES {
            return Err(format!(
                "File too large to save (>{} MB)",
                MAX_TEXT_BYTES / 1024 / 1024
            ));
        }

        denylist_check(&p)?;
        atomic_write_internal(&p, content.as_bytes())?;

        tracing::info!(path = %p.to_string_lossy(), "file saved via editor");
        Ok(())
    })
    .await
    .map_err(|e| format!("fs_write_file join failed: {}", e))?
}

/// OS-critical path denylist applied by every mutating fs op. Defence in depth
/// behind `scoped`: the root containment is the real guard, this only stops an
/// in-project path from resolving onto a system directory.
pub fn denylist_check(p: &Path) -> Result<(), String> {
    const DENYLIST: &[&str] = &[
        r"C:\Windows\System32",
        r"C:\Windows\SysWOW64",
        "/etc/passwd",
        "/etc/shadow",
        "/System/",
    ];
    let lp = p.to_string_lossy().to_string();
    for denied in DENYLIST {
        if lp.starts_with(denied) {
            return Err(format!("Refusing to modify {}", denied));
        }
    }
    Ok(())
}

/// Atomic save used by every fs write path (editor save, workspace replace,
/// apply_workspace_edit): tmp file in the target's dir, then rename over it.
/// Prevents partial writes on crash and acts as a safety net.
pub fn atomic_write_internal(p: &Path, content: &[u8]) -> Result<(), String> {
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension(format!(
        "{}.haru-tmp",
        p.extension().and_then(|e| e.to_str()).unwrap_or("")
    ));
    fs::write(&tmp, content).map_err(|e| e.to_string())?;
    fs::rename(&tmp, p).map_err(|e| {
        // If rename fails (cross-device, permissions), fall back to direct write
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

#[tauri::command]
pub async fn fs_create_file(
    path: String,
    contents: Option<String>,
    sandbox_root: Option<String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = scoped_write(&path, sandbox_root.as_deref())?;
        denylist_check(&p)?;
        if p.exists() {
            return Err(format!("File already exists: {}", path));
        }
        let content = contents.unwrap_or_default();
        if content.len() as u64 > MAX_TEXT_BYTES {
            return Err(format!(
                "File too large to create (>{} MB)",
                MAX_TEXT_BYTES / 1024 / 1024
            ));
        }
        // atomic_write_internal creates parent dirs and never clobbers on crash.
        atomic_write_internal(&p, content.as_bytes())
    })
    .await
    .map_err(|e| format!("fs_create_file join failed: {}", e))?
}

#[tauri::command]
pub async fn fs_create_dir(path: String, sandbox_root: Option<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = scoped_write(&path, sandbox_root.as_deref())?;
        denylist_check(&p)?;
        if p.exists() {
            if p.is_dir() {
                return Ok(()); // mkdir -p semantics
            }
            return Err(format!("Path exists as a file: {}", path));
        }
        fs::create_dir_all(&p).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("fs_create_dir join failed: {}", e))?
}

#[tauri::command]
pub async fn fs_rename_path(
    from: String,
    to: String,
    sandbox_root: Option<String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let src = scoped(&from, sandbox_root.as_deref())?;
        let dst = scoped_write(&to, sandbox_root.as_deref())?;
        denylist_check(&src)?;
        denylist_check(&dst)?;
        if !src.exists() {
            return Err(format!("Source does not exist: {}", from));
        }
        if dst.exists() {
            return Err(format!("Target already exists: {}", to));
        }
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::rename(&src, &dst).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("fs_rename_path join failed: {}", e))?
}

#[tauri::command]
pub async fn fs_delete_path(
    path: String,
    use_trash: bool,
    sandbox_root: Option<String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = scoped_write(&path, sandbox_root.as_deref())?;
        denylist_check(&p)?;
        if !p.exists() {
            return Err(format!("Path does not exist: {}", path));
        }
        if use_trash {
            trash::delete(&p).map_err(|e| e.to_string())
        } else if p.is_dir() {
            fs::remove_dir_all(&p).map_err(|e| e.to_string())
        } else {
            fs::remove_file(&p).map_err(|e| e.to_string())
        }
    })
    .await
    .map_err(|e| format!("fs_delete_path join failed: {}", e))?
}

#[tauri::command]
pub async fn fs_exists(path: String, sandbox_root: Option<String>) -> Result<bool, String> {
    // An out-of-scope path answers "does not exist" rather than leaking that it
    // does; this command has no error channel the UI can act on.
    let Ok(p) = scoped(&path, sandbox_root.as_deref()) else {
        return Ok(false);
    };
    Ok(p.exists())
}

/// Send a "run this file" command into an existing PTY session. The frontend
/// picks the session id (current focused terminal). We never spawn a fresh
/// process here — running through the user's shell preserves env, history,
/// and Ctrl+C semantics.
#[tauri::command]
pub async fn fs_run_file(
    app: AppHandle,
    session_id: String,
    file: String,
    runner_override: Option<String>,
    sandbox_root: Option<String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let p = scoped_exec(&file, sandbox_root.as_deref())?;
        if !p.exists() {
            return Err(format!("File does not exist: {}", file));
        }

        let cmd = build_runner_command(&p, runner_override.as_deref())
            .ok_or_else(|| format!("No runner configured for this file type: {}", file))?;

        let line = format!("{}\r", cmd);
        let state = app.state::<crate::sessions::AppSessionState>();
        let mut sessions = state.sessions.lock();
        if let Some(session) = sessions.get_mut(&session_id) {
            let bytes = line.as_bytes();
            let mut written = 0;
            while written < bytes.len() {
                match session.writer.write(&bytes[written..]) {
                    Ok(0) => {
                        return Err(
                            "Write to PTY returned zero bytes — session may be closed".to_string()
                        )
                    }
                    Ok(n) => written += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(format!("Write to PTY failed: {}", e)),
                }
            }
            session
                .writer
                .flush()
                .map_err(|e| format!("PTY flush failed: {}", e))?;
            Ok(())
        } else {
            Err(format!("Session {} not found", session_id))
        }
    })
    .await
    .map_err(|e| format!("fs_run_file join failed: {}", e))?
}

fn build_runner_command(file: &Path, override_cmd: Option<&str>) -> Option<String> {
    let path_str = file.to_string_lossy();
    let quoted = if path_str.contains(' ') {
        format!("\"{}\"", path_str)
    } else {
        path_str.to_string()
    };

    if let Some(custom) = override_cmd {
        if !custom.trim().is_empty() {
            return Some(format!("{} {}", custom, quoted));
        }
    }

    let ext = file
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();

    let runner = match ext.as_str() {
        "js" | "mjs" | "cjs" => "node",
        "ts" => "npx tsx",
        "tsx" | "jsx" => "npx tsx",
        "py" => "python",
        "rs" => return rust_runner(file, &quoted),
        "go" => "go run",
        "sh" | "bash" => "bash",
        "ps1" => "pwsh -File",
        "rb" => "ruby",
        "lua" => "lua",
        "php" => "php",
        _ => return None,
    };
    Some(format!("{} {}", runner, quoted))
}

fn rust_runner(file: &Path, quoted: &str) -> Option<String> {
    // If we're inside a Cargo project, prefer `cargo run` so the user's
    // dependency graph compiles. Otherwise fall back to single-file rustc.
    if file.ancestors().any(|a| a.join("Cargo.toml").exists()) {
        Some("cargo run".to_string())
    } else {
        Some(format!(
            "rustc -O {} -o {}.exe && ./{}.exe",
            quoted, quoted, quoted
        ))
    }
}

/// Read at most `buf.len()` bytes from the head of a file. One `read` call, not
/// a fill loop: this is a sniff, and a short read is a valid answer.
fn read_first_bytes(p: &Path, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::io::Read;
    let mut f = fs::File::open(p)?;
    f.read(buf)
}

fn strip_unc(p: PathBuf) -> PathBuf {
    crate::shell::strip_unc_prefix(p)
}
