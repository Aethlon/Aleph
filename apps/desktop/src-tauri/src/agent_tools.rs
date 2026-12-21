//! Fast file-inspection tools for the Haru agent.
//!
//! These bypass the 2 MB `read_file` limit and are designed to work with
//! large codebases. Each command is scoped to the project sandbox — paths
//! outside the working directory are rejected.
//!
//! Commands:
//!   • `agent_read_file`   — read a whole file or a line range, up to 10 MB
//!   • `agent_read_lines`  — read a specific line range from a large file
//!   • `agent_grep`        — fast regex grep returning matching lines + numbers
//!   • `agent_list_dir`    — list directory contents with size/type metadata

#[path = "agent_tools/code_mode.rs"]
pub mod code_mode;
#[path = "agent_tools/managed_output.rs"]
pub mod managed_output;
#[path = "agent_tools/registry.rs"]
pub mod registry;

use serde::Serialize;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

const MAX_FILE_BYTES: u64 = 512 * 1024; // 512 KB per file read (down from 10MB)
const MAX_GREP_MATCHES: usize = 200; // cap grep results (down from 500)
const MAX_LINES_PER_READ: usize = 500; // max lines per agent_read_lines call (down from 2000)

pub fn clean(path: &str) -> PathBuf {
    crate::shell::strip_unc_prefix(PathBuf::from(path))
}

/// Reject paths that escape the sandbox root (the project dir) unless a
/// user-granted workspace root allows read access.
pub fn check_scope(path: &Path, sandbox_root: &str) -> Result<(), String> {
    check_scope_access(path, sandbox_root, haru_host::RootAccess::Read)
}

/// Like [`check_scope`] but requires a specific access level: a `read` grant
/// cannot authorize a write.
pub fn check_scope_access(
    path: &Path,
    sandbox_root: &str,
    need: haru_host::RootAccess,
) -> Result<(), String> {
    let root = clean(sandbox_root);
    let abs_path = if path.is_relative() {
        root.join(path)
    } else {
        path.to_path_buf()
    };
    let target = match abs_path.canonicalize() {
        Ok(p) => p,
        Err(_) => {
            let mut normalized = PathBuf::new();
            for comp in abs_path.components() {
                match comp {
                    std::path::Component::ParentDir => {
                        normalized.pop();
                    }
                    std::path::Component::CurDir => {}
                    c => {
                        normalized.push(c);
                    }
                }
            }
            normalized
        }
    };
    let root_c = root.canonicalize().unwrap_or(root.clone());
    let target_clean = crate::shell::strip_unc_prefix(target);
    let root_c_clean = crate::shell::strip_unc_prefix(root_c);
    let within = if cfg!(windows) {
        // Windows paths are case-insensitive; compare component-wise in
        // lowercase to avoid false "outside the project sandbox" rejections
        // when the model passes a differently-cased absolute path.
        let t: Vec<String> = target_clean
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect();
        let r: Vec<String> = root_c_clean
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect();
        t.len() >= r.len() && t.iter().zip(r.iter()).all(|(a, b)| a == b)
    } else {
        target_clean.starts_with(&root_c_clean)
    };
    if within {
        return Ok(());
    }
    match crate::agent::workspace_roots::access_at(&target_clean, sandbox_root) {
        Some(access) if access.allows(need) => Ok(()),
        Some(access) => Err(format!(
            "Path '{}' is outside the project sandbox: the workspace grant at that root allows only {} access ({} required)",
            target_clean.display(),
            access.as_str(),
            need.as_str()
        )),
        None => Err(format!(
            "Path '{}' is outside the project sandbox",
            target_clean.display()
        )),
    }
}

// ── agent_read_file ──────────────────────────────────────────────────────────

#[derive(Serialize)]
pub struct FileReadResult {
    pub path: String,
    pub content: String,
    pub total_lines: usize,
    pub truncated: bool,
    pub size_bytes: u64,
}

/// Read an entire text file (up to 10 MB). Returns line count and whether it
/// was truncated. If `max_lines` is set, stops after that many lines.
#[tauri::command]
pub async fn agent_read_file(
    sandbox_root: String,
    path: String,
    max_lines: Option<usize>,
) -> Result<FileReadResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path_buf = clean(&path);
        let p = if path_buf.is_relative() {
            clean(&sandbox_root).join(&path_buf)
        } else {
            path_buf
        };
        check_scope(&p, &sandbox_root)?;

        if !p.exists() {
            return Err(format!("File not found: {}", path));
        }
        if p.is_dir() {
            return Err(format!("'{}' is a directory, not a file", path));
        }

        let meta = fs::metadata(&p).map_err(|e| e.to_string())?;
        let size = meta.len();

        if size > MAX_FILE_BYTES {
            return Err(format!(
                "File is {:.1} MB — too large for a full read. Use agent_read_lines with a range instead.",
                size as f64 / 1024.0 / 1024.0
            ));
        }

        let file = fs::File::open(&p).map_err(|e| e.to_string())?;
        let reader = BufReader::new(file);
        let cap = max_lines.unwrap_or(usize::MAX);
        let mut lines_vec: Vec<String> = Vec::new();
        let mut total = 0usize;

        for line_result in reader.lines() {
            total += 1;
            if lines_vec.len() < cap {
                lines_vec.push(line_result.map_err(|e| e.to_string())?);
            } else {
                // drain the rest just to count
                let _ = line_result;
            }
        }

        let truncated = lines_vec.len() < total;
        Ok(FileReadResult {
            path,
            content: lines_vec.join("\n"),
            total_lines: total,
            truncated,
            size_bytes: size,
        })
    })
    .await
    .map_err(|e| format!("agent_read_file join failed: {}", e))?
}

// ── agent_read_lines ─────────────────────────────────────────────────────────

#[derive(Serialize)]
pub struct LinesReadResult {
    pub path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub content: String,
    pub total_lines: usize,
}

/// Read a specific line range from a file (1-indexed, inclusive).
/// Perfect for large files — only reads what's needed.
#[tauri::command]
pub async fn agent_read_lines(
    sandbox_root: String,
    path: String,
    start_line: usize,
    end_line: usize,
) -> Result<LinesReadResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path_buf = clean(&path);
        let p = if path_buf.is_relative() {
            clean(&sandbox_root).join(&path_buf)
        } else {
            path_buf
        };
        check_scope(&p, &sandbox_root)?;

        if !p.exists() {
            return Err(format!("File not found: {}", path));
        }

        let start = start_line.max(1);
        let end = end_line.min(start + MAX_LINES_PER_READ - 1);

        let file = fs::File::open(&p).map_err(|e| e.to_string())?;
        let reader = BufReader::new(file);

        let mut selected: Vec<String> = Vec::new();
        let mut total = 0usize;

        for (i, line_result) in reader.lines().enumerate() {
            let line_num = i + 1;
            total = line_num;
            if line_num >= start && line_num <= end {
                selected.push(line_result.map_err(|e| e.to_string())?);
            }
        }

        Ok(LinesReadResult {
            path,
            start_line: start,
            end_line: end.min(total),
            content: selected.join("\n"),
            total_lines: total,
        })
    })
    .await
    .map_err(|e| format!("agent_read_lines join failed: {}", e))?
}

// ── agent_grep ───────────────────────────────────────────────────────────────

#[derive(Serialize)]
pub struct GrepMatch {
    pub line_number: usize,
    pub line: String,
    pub path: String,
}

#[derive(Serialize)]
pub struct GrepResult {
    pub matches: Vec<GrepMatch>,
    pub total_matches: usize,
    pub truncated: bool,
    pub files_searched: usize,
}

fn run_ripgrep(target: &Path, pattern: &str, cs: bool, cap: usize) -> Result<GrepResult, String> {
    let mut cmd = crate::proc::hidden_cmd("rg");
    cmd.arg("--json");
    cmd.arg("-F"); // Search pattern as literal string, matching haystack.contains behavior
    if !cs {
        cmd.arg("-i");
    }
    // Exclude noise directories
    cmd.arg("-g").arg("!.git");
    cmd.arg("-g").arg("!node_modules");
    cmd.arg("-g").arg("!target");
    cmd.arg("-g").arg("!dist");
    cmd.arg("-g").arg("!.next");
    cmd.arg("-g").arg("!__pycache__");
    cmd.arg("-g").arg("!.cargo");

    // `--` prevents patterns like `--accent` or `-foo` from being parsed as rg flags.
    cmd.arg("--");
    cmd.arg(pattern);
    cmd.arg(target);

    let output = cmd.output().map_err(|e| e.to_string())?;

    // Exit code 1 means zero matches; any other non-zero status must fall back to
    // the built-in line walker instead of silently returning empty results.
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.code() == Some(1) {
            return Ok(GrepResult {
                matches: Vec::new(),
                total_matches: 0,
                truncated: false,
                files_searched: 0,
            });
        }
        return Err(format!(
            "ripgrep exited with {:?}: {}",
            output.status.code(),
            stderr.trim()
        ));
    }

    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let mut matches = Vec::new();
    let mut total_matches = 0;
    let mut files = std::collections::HashSet::new();

    #[derive(serde::Deserialize)]
    struct RgMessage {
        #[serde(rename = "type")]
        msg_type: String,
        data: Option<RgData>,
    }

    #[derive(serde::Deserialize)]
    struct RgData {
        path: Option<RgText>,
        lines: Option<RgText>,
        line_number: Option<usize>,
    }

    #[derive(serde::Deserialize)]
    struct RgText {
        text: Option<String>,
    }

    for line in stdout_str.lines() {
        if let Ok(msg) = serde_json::from_str::<RgMessage>(line) {
            if msg.msg_type == "match" {
                total_matches += 1;
                if let Some(data) = msg.data {
                    let path_str = data.path.and_then(|p| p.text).unwrap_or_default();
                    if !path_str.is_empty() {
                        files.insert(path_str.clone());
                    }
                    if matches.len() < cap {
                        let matched_line = data.lines.and_then(|l| l.text).unwrap_or_default();
                        let trimmed_line = if matched_line.ends_with("\r\n") {
                            &matched_line[..matched_line.len() - 2]
                        } else if matched_line.ends_with('\n') {
                            &matched_line[..matched_line.len() - 1]
                        } else {
                            &matched_line
                        }
                        .to_string();

                        matches.push(GrepMatch {
                            line_number: data.line_number.unwrap_or(0),
                            line: trimmed_line,
                            path: path_str,
                        });
                    }
                }
            }
        }
    }

    let truncated = total_matches > matches.len();
    Ok(GrepResult {
        matches,
        total_matches,
        truncated,
        files_searched: files.len(),
    })
}

/// Fast grep — searches one file or all text files in a directory recursively.
/// Pattern is a plain string (case-insensitive by default).
#[tauri::command]
pub async fn agent_grep(
    sandbox_root: String,
    pattern: String,
    path: String,
    case_sensitive: Option<bool>,
    max_matches: Option<usize>,
) -> Result<GrepResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path_buf = clean(&path);
        let target = if path_buf.is_relative() {
            clean(&sandbox_root).join(&path_buf)
        } else {
            path_buf
        };
        check_scope(&target, &sandbox_root)?;

        let cap = max_matches
            .unwrap_or(MAX_GREP_MATCHES)
            .min(MAX_GREP_MATCHES);
        let cs = case_sensitive.unwrap_or(false);

        // Try running ripgrep first
        if let Ok(res) = run_ripgrep(&target, &pattern, cs, cap) {
            return Ok(res);
        }

        // Fallback to manual line-by-line directory grep
        let needle = if cs {
            pattern.clone()
        } else {
            pattern.to_ascii_lowercase()
        };
        let mut all_matches: Vec<GrepMatch> = Vec::new();
        let mut total = 0usize;
        let mut files_searched = 0usize;

        if target.is_file() {
            grep_file(
                &target,
                &needle,
                cs,
                cap,
                &mut all_matches,
                &mut total,
                &mut files_searched,
            );
        } else if target.is_dir() {
            grep_dir(
                &target,
                &needle,
                cs,
                cap,
                &mut all_matches,
                &mut total,
                &mut files_searched,
            );
        } else {
            return Err(format!("Path '{}' not found", path));
        }

        let truncated = total > all_matches.len();
        Ok(GrepResult {
            matches: all_matches,
            total_matches: total,
            truncated,
            files_searched,
        })
    })
    .await
    .map_err(|e| format!("agent_grep join failed: {}", e))?
}

fn grep_file(
    path: &Path,
    needle: &str,
    case_sensitive: bool,
    cap: usize,
    out: &mut Vec<GrepMatch>,
    total: &mut usize,
    files_searched: &mut usize,
) {
    let Ok(file) = fs::File::open(path) else {
        return;
    };
    *files_searched += 1;
    let reader = BufReader::new(file);
    let path_str = path.to_string_lossy().to_string();

    for (i, line_result) in reader.lines().enumerate() {
        let Ok(line) = line_result else { break };
        let haystack = if case_sensitive {
            line.clone()
        } else {
            line.to_ascii_lowercase()
        };
        if haystack.contains(needle) {
            *total += 1;
            if out.len() < cap {
                out.push(GrepMatch {
                    line_number: i + 1,
                    line,
                    path: path_str.clone(),
                });
            }
        }
    }
}

fn grep_dir(
    dir: &Path,
    needle: &str,
    case_sensitive: bool,
    cap: usize,
    out: &mut Vec<GrepMatch>,
    total: &mut usize,
    files_searched: &mut usize,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    // Skip common noise dirs
    let skip = [
        "node_modules",
        ".git",
        "target",
        "dist",
        ".next",
        "__pycache__",
        ".cargo",
    ];

    for entry in entries.flatten() {
        let ep = entry.path();

        if ep.is_dir() {
            let name = ep.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if skip.contains(&name) {
                continue;
            }
            grep_dir(&ep, needle, case_sensitive, cap, out, total, files_searched);
        } else if ep.is_file() && is_text_file(&ep) {
            grep_file(&ep, needle, case_sensitive, cap, out, total, files_searched);
        }

        if out.len() >= cap {
            break;
        }
    }
}

fn is_text_file(p: &Path) -> bool {
    let text_exts = [
        "rs",
        "ts",
        "tsx",
        "js",
        "jsx",
        "json",
        "md",
        "txt",
        "toml",
        "yaml",
        "yml",
        "css",
        "scss",
        "html",
        "htm",
        "go",
        "py",
        "rb",
        "java",
        "c",
        "cpp",
        "h",
        "sh",
        "bash",
        "ps1",
        "sql",
        "graphql",
        "gql",
        "svelte",
        "vue",
        "astro",
        "env",
        "conf",
        "config",
        "ini",
        "lock",
        "xml",
        "svg",
        "csv",
        "mjs",
        "cjs",
        "mts",
        "cts",
        "mdx",
        "prisma",
        "proto",
        "rst",
        "gitignore",
        "dockerfile",
    ];
    match p.extension().and_then(|e| e.to_str()) {
        Some(ext) => text_exts.contains(&ext.to_ascii_lowercase().as_str()),
        None => {
            // extensionless — quick binary sniff
            let mut buf = [0u8; 32];
            if let Ok(mut f) = fs::File::open(p) {
                use std::io::Read;
                let n = f.read(&mut buf).unwrap_or(0);
                buf[..n].iter().filter(|b| **b == 0).count() == 0
            } else {
                false
            }
        }
    }
}

// ── agent_list_dir ───────────────────────────────────────────────────────────

#[derive(Serialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: Option<u64>,
    pub extension: Option<String>,
}

/// List directory contents with metadata. Non-recursive by default.
#[tauri::command]
pub async fn agent_list_dir(sandbox_root: String, path: String) -> Result<Vec<DirEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // A relative path (especially the default ".") must be resolved against
        // the sandbox before read_dir. Reading "." directly resolves against the
        // process CWD, which is the app checkout, so a harness task in a temp
        // repo could list the wrong tree.
        let path_buf = clean(&path);
        let target = if path_buf.is_relative() {
            clean(&sandbox_root).join(&path_buf)
        } else {
            path_buf
        };
        check_scope(&target, &sandbox_root)?;

        if !target.is_dir() {
            return Err(format!("'{}' is not a directory", path));
        }

        let entries = fs::read_dir(&target).map_err(|e| e.to_string())?;
        let mut result: Vec<DirEntry> = Vec::new();

        for entry in entries.flatten() {
            let ep = entry.path();
            let name = ep
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let is_dir = ep.is_dir();
            let size_bytes = if is_dir {
                None
            } else {
                ep.metadata().ok().map(|m| m.len())
            };
            let extension = ep
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_lowercase());

            result.push(DirEntry {
                name,
                path: ep.to_string_lossy().to_string(),
                is_dir,
                size_bytes,
                extension,
            });
        }

        // dirs first, then files, both sorted by name
        result.sort_by(|a, b| match (a.is_dir, b.is_dir) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.name.cmp(&b.name),
        });

        Ok(result)
    })
    .await
    .map_err(|e| format!("agent_list_dir join failed: {}", e))?
}

#[derive(Serialize)]
pub struct FindFilesResult {
    pub files: Vec<String>,
    pub total: usize,
    pub truncated: bool,
}

fn glob_match_segment(pat: &[u8], txt: &[u8]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None::<usize>, 0usize);
    while ti < txt.len() {
        if pi < pat.len() && (pat[pi] == b'?' || pat[pi] == txt[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == b'*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1;
    }
    pi == pat.len()
}

fn glob_match_path(pattern: &str, rel_slash: &str, file_name: &str) -> bool {
    let p = pattern.trim().replace('\\', "/").to_ascii_lowercase();
    if p.is_empty() || p == "*" || p == "**/*" || p == "." {
        return true;
    }
    let clean_p = p.trim_start_matches("./");
    let fname = file_name.to_ascii_lowercase();
    let rel = rel_slash.to_ascii_lowercase();
    if !clean_p.contains('*') && !clean_p.contains('?') {
        return fname.contains(clean_p) || rel.contains(clean_p);
    }
    if !clean_p.contains('/') {
        return glob_match_segment(clean_p.as_bytes(), fname.as_bytes());
    }
    // Expand `**/` simply via recursive segment matcher or wildcard pass
    let p_segs: Vec<&str> = clean_p.split('/').collect();
    let r_segs: Vec<&str> = rel.split('/').collect();
    fn match_segs(ps: &[&str], rs: &[&str]) -> bool {
        if ps.is_empty() {
            return rs.is_empty();
        }
        if ps[0] == "**" {
            if match_segs(&ps[1..], rs) {
                return true;
            }
            return !rs.is_empty() && match_segs(ps, &rs[1..]);
        }
        if rs.is_empty() {
            return false;
        }
        glob_match_segment(ps[0].as_bytes(), rs[0].as_bytes()) && match_segs(&ps[1..], &rs[1..])
    }
    match_segs(&p_segs, &r_segs)
}

/// Fast file finder recursively looking up file names matching a glob or substring query.
#[tauri::command]
pub async fn agent_find_files(
    sandbox_root: String,
    pattern: String,
    max_results: Option<usize>,
) -> Result<FindFilesResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = clean(&sandbox_root);
        let cap = max_results.unwrap_or(100);

        let mut files = Vec::new();
        let mut total = 0;

        fn search_dir(
            root: &Path,
            dir: &Path,
            pattern: &str,
            cap: usize,
            out: &mut Vec<String>,
            total: &mut usize,
        ) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            let skip = [
                "node_modules",
                ".git",
                "target",
                "dist",
                ".next",
                "__pycache__",
                ".cargo",
            ];

            for entry in entries.flatten() {
                let ep = entry.path();
                let name = ep.file_name().and_then(|n| n.to_str()).unwrap_or("");

                if ep.is_dir() {
                    if skip.contains(&name) {
                        continue;
                    }
                    search_dir(root, &ep, pattern, cap, out, total);
                } else if ep.is_file() {
                    let rel = ep
                        .strip_prefix(root)
                        .unwrap_or(&ep)
                        .to_string_lossy()
                        .replace('\\', "/");
                    if glob_match_path(pattern, &rel, name) {
                        *total += 1;
                        if out.len() < cap {
                            out.push(ep.to_string_lossy().to_string());
                        }
                    }
                }
            }
        }

        search_dir(&root, &root, &pattern, cap, &mut files, &mut total);

        let truncated = total > files.len();
        Ok(FindFilesResult {
            files,
            total,
            truncated,
        })
    })
    .await
    .map_err(|e| format!("agent_find_files join failed: {}", e))?
}

/// Sandbox-scoped file write for the agent (creates parent directories).
#[tauri::command]
pub async fn agent_write_file(
    sandbox_root: String,
    path: String,
    content: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let path_buf = clean(&path);
        let p = if path_buf.is_relative() {
            clean(&sandbox_root).join(&path_buf)
        } else {
            path_buf
        };
        check_scope(&p, &sandbox_root)?;
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create dirs: {}", e))?;
        }
        fs::write(&p, content).map_err(|e| format!("Failed to write {}: {}", path, e))
    })
    .await
    .map_err(|e| format!("agent_write_file join failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_match_path_supports_wildcards_globs_and_substrings() {
        assert!(glob_match_path("*", "src/foo/Bar.tsx", "Bar.tsx"));
        assert!(glob_match_path("*.tsx", "src/foo/Bar.tsx", "Bar.tsx"));
        assert!(!glob_match_path("*.rs", "src/foo/Bar.tsx", "Bar.tsx"));
        assert!(glob_match_path(
            "src/**/*.tsx",
            "src/foo/Bar.tsx",
            "Bar.tsx"
        ));
        assert!(glob_match_path("**/*bar*", "src/foo/Bar.tsx", "Bar.tsx"));
        assert!(glob_match_path("foo/bar", "src/foo/Bar.tsx", "Bar.tsx"));
    }

    #[tokio::test]
    async fn find_files_matches_wildcards_and_grep_handles_leading_dash_patterns() {
        let root = std::env::temp_dir().join(format!("haru-tools-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/App.tsx"),
            "export const x = 'var(--haw-accent)';\n",
        )
        .unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();

        let all = agent_find_files(root.to_string_lossy().to_string(), "*".into(), None)
            .await
            .unwrap();
        assert_eq!(all.total, 2);

        let tsx = agent_find_files(root.to_string_lossy().to_string(), "*.tsx".into(), None)
            .await
            .unwrap();
        assert_eq!(tsx.total, 1);
        assert!(tsx.files[0].ends_with("App.tsx"));

        let grep_dash = agent_grep(
            root.to_string_lossy().to_string(),
            "--haw-accent".into(),
            ".".into(),
            Some(false),
            None,
        )
        .await
        .unwrap();
        assert_eq!(grep_dash.total_matches, 1);
        let _ = std::fs::remove_dir_all(&root);
    }
}
