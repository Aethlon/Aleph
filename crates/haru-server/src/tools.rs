//! Tools the headless loop can call.
//!
//! Every path is resolved against the host workspace and rejected if it escapes
//! it (including through a symlinked ancestor). Read-only hosts cannot write or
//! run commands, and writes are checkpointed before they happen.

use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use haru_host::{Access, Checkpoint, HaruHost};
use serde_json::{json, Value};
use tokio::process::Command;

const MAX_READ: usize = 60_000;
const MAX_WRITE: usize = 2_000_000;
const MAX_TOOL_RESULT: usize = 30_000;
const MAX_COMMAND_OUTPUT: usize = 30_000;

pub struct ToolContext<'a> {
    pub host: &'a dyn HaruHost,
    pub checkpoint: Option<Checkpoint>,
    pub tool_calls: u32,
    pub writes: u32,
    pub ran_command: bool,
}

impl ToolContext<'_> {
    fn ensure_checkpoint(&mut self) -> Result<Checkpoint, String> {
        if let Some(checkpoint) = self.checkpoint.clone() {
            return Ok(checkpoint);
        }
        let checkpoint = self.host.checkpoint("auto before first edit")?;
        self.checkpoint = Some(checkpoint.clone());
        Ok(checkpoint)
    }
}

fn require_write(host: &dyn HaruHost) -> Result<(), String> {
    if host.access() == Access::ReadWrite {
        Ok(())
    } else {
        Err("this task is read-only; write tools and command execution are disabled".to_string())
    }
}

pub fn schemas(access: Access) -> Vec<Value> {
    let mut tools = vec![
        tool(
            "list_files",
            "List files under a directory in the workspace. Skips .git, node_modules, target, dist and similar build directories.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory relative to the workspace root. Defaults to '.'." },
                    "depth": { "type": "integer", "description": "Recursion depth, 1-4. Default 2." },
                    "limit": { "type": "integer", "description": "Maximum entries, default 200." }
                }
            }),
        ),
        tool(
            "read_file",
            "Read a text file from the workspace. Returns raw content (no line-number prefixes). Use start_line/end_line for large files.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path relative to the workspace root." },
                    "start_line": { "type": "integer", "description": "1-based first line." },
                    "end_line": { "type": "integer", "description": "1-based last line, inclusive." }
                },
                "required": ["path"]
            }),
        ),
        tool(
            "grep",
            "Search file contents with ripgrep (fallback: git grep). Returns file:line:text.",
            json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regular expression." },
                    "path": { "type": "string", "description": "File or directory relative to the workspace root. Default '.'." },
                    "glob": { "type": "string", "description": "Optional ripgrep glob, e.g. '*.rs'." },
                    "limit": { "type": "integer", "description": "Maximum matching lines, default 40." }
                },
                "required": ["pattern"]
            }),
        ),
        tool(
            "repo_map",
            "Compact repository map: file counts by extension and top symbols from the files matching a query. Cheaper than reading every file.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional path or name fragment to focus on." },
                    "path": { "type": "string", "description": "Optional subtree." },
                    "limit": { "type": "integer", "description": "Maximum files to scan for symbols, default 30." }
                }
            }),
        ),
        tool(
            "search_web",
            "Search the web through the configured search gateway. Returns titles, URLs and snippets with citations.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query." },
                    "limit": { "type": "integer", "description": "Maximum results, default 5, max 20." }
                },
                "required": ["query"]
            }),
        ),
        tool(
            "web_fetch",
            "Fetch a public http(s) URL and return readable text (HTML is stripped). Use it to read a page found with search_web. Private and loopback addresses are refused.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Absolute http or https URL." },
                    "max_chars": { "type": "integer", "description": "Maximum characters to return, default 12000, max 40000." }
                },
                "required": ["url"]
            }),
        ),
        tool(
            "git_status",
            "Show git status (porcelain) for the workspace, including branch and untracked files.",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "git_diff",
            "Show the working-tree diff. Use staged=true for the index only.",
            json!({
                "type": "object",
                "properties": { "staged": { "type": "boolean" } }
            }),
        ),
    ];

    if access == Access::ReadWrite {
        tools.extend([
            tool(
                "write_file",
                "Create or overwrite a file. A git checkpoint is created before the first write. Prefer apply_patch for small edits.",
                json!({
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "File path relative to the workspace root." },
                        "content": { "type": "string", "description": "Full file content." }
                    },
                    "required": ["path", "content"]
                }),
            ),
            tool(
                "apply_patch",
                "Apply one unified diff with git apply. A checkpoint is created first. Use paths relative to the workspace root.",
                json!({
                    "type": "object",
                    "properties": { "patch": { "type": "string", "description": "Unified diff, with or without a ```diff fence." } },
                    "required": ["patch"]
                }),
            ),
            tool(
                "run_command",
                "Run a shell command in the workspace and return exit code, stdout and stderr. Use it to build, test and inspect. 120 s default timeout.",
                json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string", "description": "Shell command." },
                        "cwd": { "type": "string", "description": "Working directory relative to the workspace root." },
                        "timeout_ms": { "type": "integer", "description": "Timeout in ms, default 120000, max 600000." }
                    },
                    "required": ["command"]
                }),
            ),
            tool(
                "checkpoint",
                "Create a named git checkpoint now. The first write already creates one automatically.",
                json!({
                    "type": "object",
                    "properties": { "label": { "type": "string" } }
                }),
            ),
        ]);
    }
    tools
}

fn tool(name: &str, description: &str, parameters: Value) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": parameters,
        }
    })
}

/// Execute one tool call. Errors are returned as tool text, never as a panic, so
/// the model can recover on the next turn.
pub async fn execute(ctx: &mut ToolContext<'_>, name: &str, args: &Value) -> String {
    ctx.tool_calls += 1;
    if let Err(error) = ctx.host.authorize_tool(name, args).await {
        return format!("error: {error}");
    }
    let result = match name {
        "list_files" => list_files(ctx, args),
        "read_file" => read_file(ctx, args),
        "grep" => grep(ctx, args),
        "repo_map" => repo_map(ctx, args),
        "search_web" => search_web(args).await,
        "web_fetch" => web_fetch(args).await,
        "git_status" => git_status(ctx),
        "git_diff" => git_diff(ctx, args),
        "write_file" => write_file(ctx, args),
        "apply_patch" => apply_patch(ctx, args).await,
        "run_command" => run_command(ctx, args).await,
        "checkpoint" => checkpoint(ctx, args),
        other => Err(format!("unknown tool: {other}")),
    };
    match result {
        Ok(text) => cap(&text, MAX_TOOL_RESULT),
        Err(error) => format!("error: {error}"),
    }
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|value| value.as_str())
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    arg_str(args, key)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("missing required argument: {key}"))
}

/// Like [`required_str`], but preserves leading/trailing whitespace. File
/// content and unified diffs are byte-significant; trimming a trailing newline
/// corrupts a patch and changes a written file.
fn required_raw<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    arg_str(args, key).ok_or_else(|| format!("missing required argument: {key}"))
}

fn arg_u64(args: &Value, key: &str, default: u64) -> u64 {
    args.get(key)
        .and_then(|value| value.as_u64())
        .unwrap_or(default)
}

fn list_files(ctx: &ToolContext<'_>, args: &Value) -> Result<String, String> {
    let rel = arg_str(args, "path").unwrap_or(".");
    let root = resolve(ctx.host.workspace(), rel)?;
    let depth = arg_u64(args, "depth", 2).clamp(1, 4) as usize;
    let limit = arg_u64(args, "limit", 200).clamp(1, 1000) as usize;
    if root.is_file() {
        return Ok(relative(ctx.host.workspace(), &root));
    }
    let mut out = Vec::new();
    walk(ctx.host.workspace(), &root, depth, limit, &mut out)?;
    out.sort();
    Ok(out.join("\n"))
}

fn walk(
    workspace: &Path,
    dir: &Path,
    depth: usize,
    limit: usize,
    out: &mut Vec<String>,
) -> Result<(), String> {
    if out.len() >= limit {
        return Ok(());
    }
    let entries = std::fs::read_dir(dir).map_err(|e| format!("read dir {}: {e}", dir.display()))?;
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if out.len() >= limit {
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if is_ignored(&name) {
            continue;
        }
        let path = entry.path();
        let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        let rel = relative(workspace, &path);
        if is_dir {
            out.push(format!("{rel}/"));
            if depth > 1 {
                let _ = walk(workspace, &path, depth - 1, limit, out);
            }
        } else {
            out.push(rel);
        }
    }
    Ok(())
}

fn is_ignored(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | "node_modules"
            | "target"
            | "dist"
            | "build"
            | ".next"
            | ".nuxt"
            | "vendor"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".idea"
            | ".haru"
            | "coverage"
    )
}

fn read_file(ctx: &ToolContext<'_>, args: &Value) -> Result<String, String> {
    let path = resolve(ctx.host.workspace(), required_str(args, "path")?)?;
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let lines: Vec<&str> = text.lines().collect();
    let start = arg_u64(args, "start_line", 1).max(1) as usize;
    let end = args
        .get("end_line")
        .and_then(|value| value.as_u64())
        .map(|value| value as usize)
        .unwrap_or(lines.len())
        .min(lines.len());
    if start > lines.len() {
        return Err(format!(
            "start_line {start} is past the end ({} lines)",
            lines.len()
        ));
    }
    let end = end.max(start).min(lines.len());
    let body = lines[start - 1..end].join("\n");
    Ok(format!(
        "# {} (lines {}-{} of {})\n{}",
        relative(ctx.host.workspace(), &path),
        start,
        end,
        lines.len(),
        cap(&body, MAX_READ)
    ))
}

fn write_file(ctx: &mut ToolContext<'_>, args: &Value) -> Result<String, String> {
    require_write(ctx.host)?;
    let path = resolve(ctx.host.workspace(), required_str(args, "path")?)?;
    reject_git_path(ctx.host.workspace(), &path)?;
    let content = required_raw(args, "content")?;
    if content.len() > MAX_WRITE {
        return Err(format!(
            "content is {} bytes; the limit is {MAX_WRITE}",
            content.len()
        ));
    }
    let checkpoint = ctx.ensure_checkpoint()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    std::fs::write(&path, content.as_bytes())
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    ctx.writes += 1;
    Ok(format!(
        "wrote {} bytes to {} (checkpoint {})",
        content.len(),
        relative(ctx.host.workspace(), &path),
        checkpoint.short
    ))
}

async fn apply_patch(ctx: &mut ToolContext<'_>, args: &Value) -> Result<String, String> {
    require_write(ctx.host)?;
    let patch = strip_diff_fence(required_raw(args, "patch")?);
    if patch.trim().is_empty() {
        return Err("patch is empty".to_string());
    }
    if patch.lines().any(|line| {
        (line.starts_with("diff --git ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("rename from ")
            || line.starts_with("rename to "))
            && (line.contains("/.git/") || line.contains(" .git/"))
    }) {
        return Err("refusing to patch inside .git".to_string());
    }
    let checkpoint = ctx.ensure_checkpoint()?;
    let dir = ctx.host.data_dir().join("patches");
    std::fs::create_dir_all(&dir).map_err(|e| format!("patch dir: {e}"))?;
    let file = dir.join(format!("{}.patch", uuid::Uuid::new_v4()));
    std::fs::write(&file, patch.as_bytes()).map_err(|e| format!("write patch: {e}"))?;

    let mut command = crate::gitcmd::tokio_git(ctx.host.workspace());
    let output = command
        .args(["apply", "--whitespace=nowarn"])
        .arg(&file)
        .output()
        .await
        .map_err(|e| format!("git apply spawn: {e}"))?;
    let _ = std::fs::remove_file(&file);
    if output.status.success() {
        ctx.writes += 1;
        Ok(format!(
            "patch applied (checkpoint {})\n{}",
            checkpoint.short,
            cap(String::from_utf8_lossy(&output.stdout).trim(), 2_000)
        ))
    } else {
        Err(format!(
            "git apply failed: {}",
            cap(String::from_utf8_lossy(&output.stderr).trim(), 4_000)
        ))
    }
}

fn strip_diff_fence(text: &str) -> String {
    let Some(start) = text.find("```diff") else {
        return text.to_string();
    };
    let rest = &text[start + 7..];
    let Some(end) = rest.find("```") else {
        return text.to_string();
    };
    rest[..end].trim_start_matches('\n').to_string()
}

fn checkpoint(ctx: &mut ToolContext<'_>, args: &Value) -> Result<String, String> {
    require_write(ctx.host)?;
    let label = arg_str(args, "label").unwrap_or("manual checkpoint");
    let checkpoint = ctx.host.checkpoint(label)?;
    if ctx.checkpoint.is_none() {
        ctx.checkpoint = Some(checkpoint.clone());
    }
    Ok(format!(
        "checkpoint {} ({}) at {}",
        checkpoint.short, checkpoint.id, checkpoint.commit
    ))
}

fn grep(ctx: &ToolContext<'_>, args: &Value) -> Result<String, String> {
    let pattern = required_str(args, "pattern")?;
    let path = arg_str(args, "path").unwrap_or(".");
    let resolved = resolve(ctx.host.workspace(), path)?;
    let limit = arg_u64(args, "limit", 40).clamp(1, 200) as usize;

    let mut command = std::process::Command::new("rg");
    command
        .current_dir(ctx.host.workspace())
        .args([
            "--line-number",
            "--no-heading",
            "--color",
            "never",
            "--max-columns",
            "400",
        ])
        .arg("--")
        .arg(pattern)
        .arg(relative(ctx.host.workspace(), &resolved));
    if let Some(glob) = arg_str(args, "glob") {
        command.arg("--glob").arg(glob);
    }
    let output = command.output();
    let text = match output {
        Ok(output) if output.status.code() != Some(127) => {
            if output.status.success() || output.status.code() == Some(1) {
                String::from_utf8_lossy(&output.stdout).to_string()
            } else {
                return Err(cap(String::from_utf8_lossy(&output.stderr).trim(), 2_000));
            }
        }
        _ => {
            // ripgrep is not installed: git grep is repository-aware and fast.
            let output = crate::gitcmd::std_git(ctx.host.workspace())
                .args(["grep", "-n", "-I", "-e", pattern, "--", path])
                .output()
                .map_err(|e| format!("git grep spawn: {e}"))?;
            if output.status.code() == Some(1) {
                String::new()
            } else if output.status.success() {
                String::from_utf8_lossy(&output.stdout).to_string()
            } else {
                return Err(cap(String::from_utf8_lossy(&output.stderr).trim(), 2_000));
            }
        }
    };
    if text.trim().is_empty() {
        return Ok(format!("no matches for {pattern}"));
    }
    let lines: Vec<&str> = text.lines().take(limit).collect();
    Ok(cap(&lines.join("\n"), MAX_TOOL_RESULT))
}

fn repo_map(ctx: &ToolContext<'_>, args: &Value) -> Result<String, String> {
    let query = arg_str(args, "query").unwrap_or("").to_ascii_lowercase();
    let path = arg_str(args, "path").unwrap_or("");
    let limit = arg_u64(args, "limit", 30).clamp(1, 100) as usize;
    let output = crate::gitcmd::std_git(ctx.host.workspace())
        .arg("ls-files")
        .output()
        .map_err(|e| format!("git ls-files spawn: {e}"))?;
    if !output.status.success() {
        return Err(cap(String::from_utf8_lossy(&output.stderr).trim(), 2_000));
    }
    let files: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    let mut extensions: std::collections::BTreeMap<String, u32> = Default::default();
    for file in &files {
        let ext = Path::new(file)
            .extension()
            .map(|ext| ext.to_string_lossy().to_string())
            .unwrap_or_else(|| "(none)".to_string());
        *extensions.entry(ext).or_default() += 1;
    }
    let mut summary: Vec<(&String, &u32)> = extensions.iter().collect();
    summary.sort_by(|a, b| b.1.cmp(a.1));
    let mut out = format!("{} tracked files\n", files.len());
    out.push_str(
        &summary
            .iter()
            .take(8)
            .map(|(ext, count)| format!("{ext}: {count}"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    out.push_str("\n\n");

    let candidates: Vec<&String> = files
        .iter()
        .filter(|file| path.is_empty() || file.starts_with(path))
        .filter(|file| query.is_empty() || file.to_ascii_lowercase().contains(&query))
        .take(limit)
        .collect();
    for file in candidates {
        let Ok(text) = std::fs::read_to_string(ctx.host.workspace().join(file)) else {
            continue;
        };
        if text.len() > 400_000 || text.contains('\0') {
            continue;
        }
        let mut symbols = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if is_symbol_line(trimmed) {
                symbols.push(format!("  {}: {}", index + 1, truncate_line(trimmed)));
                if symbols.len() >= 5 {
                    break;
                }
            }
        }
        if !symbols.is_empty() {
            out.push_str(file);
            out.push('\n');
            out.push_str(&symbols.join("\n"));
            out.push('\n');
        }
        if out.len() > 24_000 {
            out.push_str("... (map truncated)\n");
            break;
        }
    }
    Ok(out)
}

fn is_symbol_line(line: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "pub fn ",
        "fn ",
        "async fn ",
        "pub async fn ",
        "def ",
        "class ",
        "struct ",
        "pub struct ",
        "enum ",
        "pub enum ",
        "impl ",
        "trait ",
        "interface ",
        "function ",
        "export ",
        "export const ",
        "export function ",
        "const ",
        "type ",
        "pub type ",
        "func ",
    ];
    PREFIXES.iter().any(|prefix| line.starts_with(prefix))
}

fn truncate_line(line: &str) -> String {
    line.chars().take(140).collect()
}

fn git_status(ctx: &ToolContext<'_>) -> Result<String, String> {
    let output = crate::gitcmd::std_git(ctx.host.workspace())
        .args(["status", "--porcelain=v1", "--branch"])
        .output()
        .map_err(|e| format!("git status spawn: {e}"))?;
    if !output.status.success() {
        return Err(cap(String::from_utf8_lossy(&output.stderr).trim(), 2_000));
    }
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    if text.trim().is_empty() {
        Ok("clean".to_string())
    } else {
        Ok(cap(text.trim_end(), 20_000))
    }
}

fn git_diff(ctx: &ToolContext<'_>, args: &Value) -> Result<String, String> {
    let staged = args
        .get("staged")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let mut command = crate::gitcmd::std_git(ctx.host.workspace());
    command.args(["diff", "--no-ext-diff", "--no-color"]);
    if staged {
        command.arg("--staged");
    }
    let output = command
        .output()
        .map_err(|e| format!("git diff spawn: {e}"))?;
    if !output.status.success() {
        return Err(cap(String::from_utf8_lossy(&output.stderr).trim(), 2_000));
    }
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    if text.trim().is_empty() {
        Ok("no diff".to_string())
    } else {
        Ok(cap(&text, MAX_TOOL_RESULT))
    }
}

async fn search_web(args: &Value) -> Result<String, String> {
    let query = required_str(args, "query")?;
    let limit = arg_u64(args, "limit", 5).clamp(1, 20);
    let endpoint = std::env::var("HARU_SEARCH_ENDPOINT")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            "search_web is not configured: set HARU_SEARCH_ENDPOINT to a search gateway".to_string()
        })?;

    let mut request = reqwest::Client::new()
        .post(&endpoint)
        .json(&json!({ "query": query, "limit": limit }));
    if let Ok(key) = std::env::var("HARU_SEARCH_KEY") {
        if !key.trim().is_empty() {
            request = request.bearer_auth(key.trim());
        }
    }
    let response = request
        .send()
        .await
        .map_err(|error| format!("search request: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("search gateway returned {status}"));
    }
    let value: Value = response
        .json()
        .await
        .map_err(|error| format!("search response: {error}"))?;
    let results = value
        .get("results")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| value.as_array().cloned())
        .unwrap_or_default();
    if results.is_empty() {
        return Ok("no search results".to_string());
    }

    let mut out = String::new();
    for (index, result) in results.iter().take(limit as usize).enumerate() {
        let title = result
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("untitled");
        let url = result.get("url").and_then(Value::as_str).unwrap_or("");
        let snippet = result
            .get("snippet")
            .or_else(|| result.get("description"))
            .and_then(Value::as_str)
            .unwrap_or("");
        out.push_str(&format!("{}. {title}\n   {url}\n   {snippet}\n", index + 1));
    }
    Ok(cap(&out, MAX_TOOL_RESULT))
}

async fn web_fetch(args: &Value) -> Result<String, String> {
    let raw = required_str(args, "url")?;
    let url = reqwest::Url::parse(raw).map_err(|error| format!("invalid url: {error}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only http and https URLs are allowed".to_string());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "url has no host".to_string())?;
    if !private_fetch_allowed() {
        let port = url.port_or_known_default().unwrap_or(80);
        let mut addresses = Vec::new();
        if let Ok(ip) = host.parse::<IpAddr>() {
            addresses.push(ip);
        } else {
            let resolved = tokio::net::lookup_host((host, port))
                .await
                .map_err(|error| format!("resolve {host}: {error}"))?;
            addresses.extend(resolved.map(|address| address.ip()));
        }
        if addresses.iter().any(|ip| is_private_ip(*ip)) {
            return Err("refusing to fetch a private, loopback or link-local address".to_string());
        }
    }

    let max_chars = arg_u64(args, "max_chars", 12_000).clamp(1_000, 40_000) as usize;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|error| format!("http client: {error}"))?;
    let response = client
        .get(url.clone())
        .header(reqwest::header::USER_AGENT, "HARU/0.1")
        .send()
        .await
        .map_err(|error| format!("fetch request: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("fetch returned {status}"));
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bytes = response
        .bytes()
        .await
        .map_err(|error| format!("fetch body: {error}"))?;
    if bytes.len() > 2_000_000 {
        return Err("page is larger than 2 MB".to_string());
    }
    let raw_text = String::from_utf8_lossy(&bytes).to_string();
    let text = if content_type.contains("html") || raw_text.trim_start().starts_with('<') {
        html_to_text(&raw_text)
    } else {
        raw_text
    };
    Ok(format!(
        "URL: {url}\nStatus: {}\n\n{}",
        status.as_u16(),
        cap(&text, max_chars)
    ))
}

fn private_fetch_allowed() -> bool {
    std::env::var("HARU_ALLOW_PRIVATE_FETCH")
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_documentation()
        }
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
        }
    }
}

/// Strip tags, script and style blocks and collapse whitespace. Deliberately
/// small: the goal is readable evidence for the model, not a browser.
fn html_to_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() / 2);
    let mut i = 0usize;
    while i < html.len() {
        let rest = &html[i..];
        if rest.starts_with('<') {
            let lower_rest = &lower[i..];
            let skip_until = if lower_rest.starts_with("<script") {
                Some("</script")
            } else if lower_rest.starts_with("<style") {
                Some("</style")
            } else {
                None
            };
            if let Some(closing) = skip_until {
                if let Some(position) = lower_rest.find(closing) {
                    let after = i + position + closing.len();
                    if let Some(gt) = html[after..].find('>') {
                        i = after + gt + 1;
                        continue;
                    }
                }
                break;
            }
            if let Some(gt) = rest.find('>') {
                let tag = lower_rest[1..gt]
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_end_matches('/');
                if matches!(
                    tag,
                    "p" | "div"
                        | "br"
                        | "li"
                        | "tr"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "section"
                        | "article"
                ) {
                    out.push('\n');
                }
                i += gt + 1;
                continue;
            }
            break;
        }
        let Some(ch) = rest.chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    decoded
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn run_command(ctx: &mut ToolContext<'_>, args: &Value) -> Result<String, String> {
    require_write(ctx.host)?;
    let command = required_str(args, "command")?;
    let cwd = arg_str(args, "cwd").unwrap_or(".");
    let cwd = resolve(ctx.host.workspace(), cwd)?;
    let timeout_ms = arg_u64(args, "timeout_ms", 120_000).clamp(1_000, 600_000);

    let mut process = if cfg!(windows) {
        let mut process = Command::new("cmd");
        process.args(["/C", command]);
        process
    } else {
        let mut process = Command::new("sh");
        process.args(["-lc", command]);
        process
    };
    process
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for key in [
        "HARU_API_TOKEN",
        "HARU_PROVIDER_KEY",
        "HARU_ENCRYPTION_KEY",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "DEEPSEEK_API_KEY",
        "GEMINI_API_KEY",
        "OPENCODE_GO_API_KEY",
        "GITHUB_TOKEN",
        "GH_TOKEN",
        "GITLAB_TOKEN",
        "GL_TOKEN",
    ] {
        process.env_remove(key);
    }

    let child = process
        .spawn()
        .map_err(|e| format!("spawn command failed: {e}"))?;
    let output =
        match tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait_with_output())
            .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => return Err(format!("command failed: {error}")),
            Err(_) => return Err(format!("command timed out after {timeout_ms} ms")),
        };
    ctx.ran_command = true;
    let exit = output.status.code().unwrap_or(-1);
    let mut text = format!("exit code: {exit}\n");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stdout.trim().is_empty() {
        text.push_str("stdout:\n");
        text.push_str(stdout.trim_end());
        text.push('\n');
    }
    if !stderr.trim().is_empty() {
        text.push_str("stderr:\n");
        text.push_str(stderr.trim_end());
        text.push('\n');
    }
    Ok(cap(&text, MAX_COMMAND_OUTPUT))
}

/// Resolve a user path inside the workspace, rejecting `..` and symlink escapes.
pub fn resolve(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let root = root
        .canonicalize()
        .map_err(|e| format!("workspace {} is not readable: {e}", root.display()))?;
    let rel = rel.trim();
    if rel.is_empty() || rel == "." {
        return Ok(root);
    }
    if rel.starts_with('/') || rel.starts_with('\\') || Path::new(rel).is_absolute() {
        return Err(
            "absolute paths are not allowed; use a path relative to the workspace".to_string(),
        );
    }
    let candidate = Path::new(rel);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        root.join(candidate)
    };
    let mut existing = joined.clone();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name().map(|name| name.to_os_string()) else {
            return Err(format!("path has no existing ancestor: {rel}"));
        };
        tail.push(name);
        if !existing.pop() {
            return Err(format!("path has no existing ancestor: {rel}"));
        }
    }
    let canonical = existing
        .canonicalize()
        .map_err(|e| format!("resolve {}: {e}", existing.display()))?;
    if !canonical.starts_with(&root) {
        return Err(format!("path escapes the workspace: {rel}"));
    }
    let mut resolved = canonical;
    for name in tail.iter().rev() {
        resolved.push(name);
    }
    if !resolved.starts_with(&root) {
        return Err(format!("path escapes the workspace: {rel}"));
    }
    Ok(resolved)
}

fn reject_git_path(root: &Path, path: &Path) -> Result<(), String> {
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let Ok(rel) = path.strip_prefix(&canonical_root) else {
        return Err("path is outside the workspace".to_string());
    };
    if rel
        .components()
        .any(|component| matches!(component, Component::Normal(name) if name == ".git"))
    {
        return Err("refusing to write inside .git".to_string());
    }
    Ok(())
}

fn relative(workspace: &Path, path: &Path) -> String {
    let canonical = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    match path.strip_prefix(&canonical) {
        Ok(rel) if rel.as_os_str().is_empty() => ".".to_string(),
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

fn cap(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n... (truncated, {} bytes total)",
        &text[..end],
        text.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestHost {
        root: PathBuf,
        access: Access,
    }

    impl HaruHost for TestHost {
        fn workspace(&self) -> &Path {
            &self.root
        }
        fn data_dir(&self) -> &Path {
            &self.root
        }
        fn access(&self) -> Access {
            self.access
        }
        fn emit(&self, _kind: &str, _message: &str) {}
        fn checkpoint(&self, _label: &str) -> Result<Checkpoint, String> {
            Ok(Checkpoint {
                id: "cp-test".into(),
                commit: "0".repeat(40),
                short: "00000000".into(),
                branch: None,
            })
        }
    }

    fn host(access: Access) -> TestHost {
        let root = std::env::temp_dir().join(format!("haru-tools-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("lib.rs"), "pub fn one() {}\n").unwrap();
        std::fs::write(root.join("README.md"), "# test\n").unwrap();
        TestHost { root, access }
    }

    fn host_repo(access: Access) -> TestHost {
        let test = host(access);
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .current_dir(&test.root)
                .arg("-c")
                .arg("safe.directory=*")
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {:?}: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@haru.local"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "core.autocrlf", "false"]);
        git(&["add", "-A"]);
        git(&["commit", "-qm", "init"]);
        test
    }

    #[test]
    fn resolve_rejects_parent_escapes_and_absolute_escapes() {
        let test = host(Access::ReadOnly);
        assert!(resolve(&test.root, "../outside").is_err());
        assert!(resolve(&test.root, "/etc/passwd").is_err());
        assert!(resolve(&test.root, "src/lib.rs").is_ok());
    }

    #[test]
    fn schemas_hide_write_tools_for_read_only_hosts() {
        let read_only = schemas(Access::ReadOnly);
        let read_write = schemas(Access::ReadWrite);
        assert!(read_only
            .iter()
            .all(|tool| tool["function"]["name"] != "write_file"));
        assert!(read_write
            .iter()
            .any(|tool| tool["function"]["name"] == "write_file"));
        assert!(read_only
            .iter()
            .all(|tool| tool["function"]["name"] != "run_command"));
    }

    #[test]
    fn web_search_is_available_to_read_only_tasks() {
        let read_only = schemas(Access::ReadOnly);
        assert!(read_only
            .iter()
            .any(|tool| tool["function"]["name"] == "search_web"));
        assert!(read_only
            .iter()
            .any(|tool| tool["function"]["name"] == "web_fetch"));
    }

    #[test]
    fn html_to_text_drops_scripts_and_keeps_blocks() {
        let html = "<html><head><style>.x{}</style></head><body><h1>Title</h1><script>alert('x')</script><p>Hello &amp; world</p></body></html>";
        let text = html_to_text(html);
        assert!(text.contains("Title"));
        assert!(text.contains("Hello & world"));
        assert!(!text.contains("alert"));
        assert!(!text.contains("<h1>"));
    }

    #[test]
    fn private_addresses_are_refused_by_default() {
        assert!(is_private_ip("127.0.0.1".parse().unwrap()));
        assert!(is_private_ip("10.0.0.1".parse().unwrap()));
        assert!(is_private_ip("192.168.1.10".parse().unwrap()));
        assert!(is_private_ip("169.254.1.1".parse().unwrap()));
        assert!(is_private_ip("::1".parse().unwrap()));
        assert!(!is_private_ip("1.1.1.1".parse().unwrap()));
    }

    #[tokio::test]
    async fn web_fetch_reads_a_local_page_when_explicitly_allowed() {
        static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("HARU_ALLOW_PRIVATE_FETCH", "1");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = axum::Router::new().route(
            "/page",
            axum::routing::get(|| async {
                "<html><body><h1>Hello</h1><script>ignored()</script><p>World</p></body></html>"
            }),
        );
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let result = web_fetch(&json!({ "url": format!("http://{address}/page") }))
            .await
            .unwrap();
        std::env::remove_var("HARU_ALLOW_PRIVATE_FETCH");
        assert!(result.contains("Hello"));
        assert!(result.contains("World"));
        assert!(!result.contains("ignored"));
    }

    #[tokio::test]
    async fn write_file_is_refused_on_read_only_hosts() {
        let test = host(Access::ReadOnly);
        let mut ctx = ToolContext {
            host: &test,
            checkpoint: None,
            tool_calls: 0,
            writes: 0,
            ran_command: false,
        };
        let result = execute(
            &mut ctx,
            "write_file",
            &json!({ "path": "README.md", "content": "changed" }),
        )
        .await;
        assert!(
            result.starts_with("error: host policy: this task is read-only"),
            "{result}"
        );
        assert_eq!(
            std::fs::read_to_string(test.root.join("README.md")).unwrap(),
            "# test\n"
        );
    }

    #[tokio::test]
    async fn write_file_updates_the_tree_and_creates_a_checkpoint() {
        let test = host(Access::ReadWrite);
        let mut ctx = ToolContext {
            host: &test,
            checkpoint: None,
            tool_calls: 0,
            writes: 0,
            ran_command: false,
        };
        let result = execute(
            &mut ctx,
            "write_file",
            &json!({ "path": "src/new.rs", "content": "pub fn two() {}\n" }),
        )
        .await;
        assert!(result.contains("wrote 16 bytes"), "{result}");
        assert!(test.root.join("src/new.rs").is_file());
        assert_eq!(ctx.writes, 1);
        assert!(ctx.checkpoint.is_some());
    }

    #[test]
    fn diff_fence_is_stripped() {
        let fenced = "text\n```diff\ndiff --git a/a b/a\n```\ntail";
        assert_eq!(strip_diff_fence(fenced), "diff --git a/a b/a\n");
        assert_eq!(strip_diff_fence("no fence"), "no fence");
    }

    #[tokio::test]
    async fn apply_patch_writes_a_unified_diff() {
        let test = host_repo(Access::ReadWrite);
        let mut ctx = ToolContext {
            host: &test,
            checkpoint: None,
            tool_calls: 0,
            writes: 0,
            ran_command: false,
        };
        let patch = "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -1 +1 @@\n-# test\n+# patched\n";
        let result = execute(&mut ctx, "apply_patch", &json!({ "patch": patch })).await;
        assert!(result.contains("patch applied"), "{result}");
        assert_eq!(
            std::fs::read_to_string(test.root.join("README.md")).unwrap(),
            "# patched\n"
        );
        assert_eq!(ctx.writes, 1);
    }
}
