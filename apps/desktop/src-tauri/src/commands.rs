use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Instant,
};
use tauri::Manager;

use crate::git::{FileState, GitStatus};
use crate::nerd_font::nf;
use crate::state::{CommandEvent, CommandStatus};

pub struct ExternalCommand {
    pub program: String,
    pub args: Vec<String>,
}

pub fn handle_builtin(
    command: &str,
    working_dir: &str,
    git_status: &GitStatus,
) -> Option<CommandEvent> {
    let started_at = Instant::now();
    let args = parse_args(command);
    let name = args.first()?.to_ascii_lowercase();

    let result = match name.as_str() {
        "help" | "/help" | "/shortcuts" => Ok(help_text()),
        "about" => Ok(String::from(
            // Version is hardcoded; keep it in sync with tauri.conf.json on release.
            "haru  v0.1 - premium terminal runtime\nfast · minimal · unix-style\n\ngithub.com/Jenithpaul/haru",
        )),
        "pwd" => Ok(working_dir.to_string()),
        "ls" | "dir" | "gci" | "get-childitem" => {
            list_directory(&args[1..], working_dir, git_status)
        }
        "gst" => git_status_view(working_dir),
        "gbr" => git_branches_view(working_dir),
        "glog" => git_log_view(&args[1..], working_dir),
        "dps" | "dstat" => docker_status_view(working_dir),
        "dimg" => docker_images_view(),
        "cat" | "type" | "gc" | "get-content" => read_files(&args[1..], working_dir),
        "echo" | "write-output" => Ok(args[1..].join(" ")),
        "mkdir" | "md" => make_directories(&args[1..], working_dir),
        "touch" | "ni" | "new-item" => touch_files(&args[1..], working_dir),
        "rm" | "del" | "erase" | "ri" | "remove-item" => remove_paths(&args[1..], working_dir),
        "rmdir" | "rd" => remove_directories(&args[1..], working_dir),
        "cp" | "copy" | "copy-item" => copy_path(&args[1..], working_dir),
        "mv" | "move" | "move-item" => move_path(&args[1..], working_dir),
        _ => return None,
    };

    Some(match result {
        Ok(stdout) => event(
            command,
            working_dir,
            CommandStatus::Completed(0),
            stdout,
            String::new(),
            started_at,
        ),
        Err(stderr) => event(
            command,
            working_dir,
            CommandStatus::Completed(1),
            String::new(),
            stderr,
            started_at,
        ),
    })
}

pub fn expand_external(command: &str, working_dir: &str) -> Option<ExternalCommand> {
    let args = parse_args(command);
    let name = args.first()?.to_ascii_lowercase();

    match name.as_str() {
        "gst" => git_alias(["status", "--short", "--branch"], &args[1..]),
        "glog" => git_log_alias(&args[1..]),
        "gdiff" => git_alias(["diff", "--stat"], &args[1..]),
        "gbr" => git_alias(["branch", "--all", "--verbose"], &args[1..]),
        "gco" => git_alias(["checkout"], &args[1..]),
        "ga" => git_alias(["add"], &args[1..]),
        "gcm" => git_commit_alias(&args[1..]),
        "gpl" => git_alias(["pull", "--ff-only"], &args[1..]),
        "gps" => git_alias(["push"], &args[1..]),
        "gstash" => git_alias(["stash"], &args[1..]),
        "gpop" => git_alias(["stash", "pop"], &args[1..]),
        "dps" => docker_alias(
            [
                "ps",
                "-a",
                "--format",
                "table {{.Names}}\t{{.Status}}\t{{.Image}}\t{{.Ports}}",
            ],
            &args[1..],
        ),
        "dimg" => docker_alias(
            [
                "images",
                "--format",
                "table {{.Repository}}\t{{.Tag}}\t{{.ID}}\t{{.Size}}",
            ],
            &args[1..],
        ),
        "dlogs" => docker_logs_alias(&args[1..]),
        "dbuild" => docker_compose_alias(["build"], &args[1..]),
        "dup" => docker_compose_alias(["up", "-d"], &args[1..]),
        "ddown" => docker_compose_alias(["down"], &args[1..]),
        "drestart" => docker_compose_alias(["restart"], &args[1..]),
        "dstart" => docker_alias(["start"], &args[1..]),
        "dstop" => docker_alias(["stop"], &args[1..]),
        "dshell" => docker_shell_alias(&args[1..]),
        "dstat" => docker_status_alias(&args[1..], working_dir),
        _ => None,
    }
}

pub fn normalize_command(command: &str) -> String {
    let trimmed = command.trim();
    if !trimmed.starts_with('/') {
        return trimmed.to_string();
    }

    let args = parse_args(trimmed);
    if args.is_empty() {
        return trimmed.to_string();
    }

    match args[0].as_str() {
        "/help" | "/shortcuts" => "help".to_string(),
        "/clear" => "clear".to_string(),
        "/git" if args.len() == 1 => "/git".to_string(),
        "/docker" if args.len() == 1 => "/docker".to_string(),
        "/git" => normalize_git_slash(trimmed, &args).unwrap_or_else(|| trimmed.to_string()),
        "/docker" => normalize_docker_slash(&args).unwrap_or_else(|| trimmed.to_string()),
        _ => trimmed.to_string(),
    }
}

fn event(
    command: &str,
    working_dir: &str,
    status: CommandStatus,
    stdout: String,
    stderr: String,
    started_at: Instant,
) -> CommandEvent {
    CommandEvent {
        command: command.to_string(),
        working_dir: working_dir.to_string(),
        next_dir: None,
        status,
        stdout: std::collections::VecDeque::from([stdout]),
        stderr: std::collections::VecDeque::from([stderr]),
        duration: started_at.elapsed(),
    }
}

fn list_directory(
    args: &[String],
    working_dir: &str,
    _git_status: &GitStatus,
) -> Result<String, String> {
    let target = args
        .iter()
        .find(|arg| !arg.starts_with('-'))
        .map(String::as_str)
        .unwrap_or(".");
    let dir = resolve_path(target, working_dir);
    let entries = fs::read_dir(&dir).map_err(|error| format!("ls: {target}: {error}"))?;

    // Per-file git status from porcelain v1
    let git_files = crate::git::get_file_statuses(&dir.display().to_string());
    let mut rows = Vec::new();

    for entry in entries {
        let entry = entry.map_err(|error| format!("ls: {error}"))?;
        let metadata = entry.metadata().map_err(|error| format!("ls: {error}"))?;
        let name = entry.file_name().to_string_lossy().to_string();

        // Nerd Font icon for this entry
        let marker = crate::nerd_font::icon_for_entry(&name, metadata.is_dir()).glyph;

        // Git indicator character
        let git_indicator = match git_files.get(&name) {
            Some(FileState::Modified) => "~",
            Some(FileState::Staged) => "+",
            Some(FileState::Untracked) => "?",
            Some(FileState::Conflicted) => "!",
            _ => " ",
        };

        let size = if metadata.is_dir() {
            String::from("dir")
        } else {
            format_size(metadata.len())
        };

        rows.push((
            metadata.is_dir(),
            name.to_ascii_lowercase(),
            format!("{marker} {git_indicator} {name:<34} {size:>9}"),
        ));
    }

    rows.sort_by(|l, r| r.0.cmp(&l.0).then(l.1.cmp(&r.1)));

    Ok(rows
        .into_iter()
        .map(|(_, _, row)| row)
        .collect::<Vec<_>>()
        .join("\n"))
}

fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut size = bytes as f64 / 1024.0;
    for unit in &UNITS {
        if size < 1024.0 {
            return format!("{size:.1} {unit}");
        }
        size /= 1024.0;
    }
    format!("{size:.1} TB")
}

fn help_text() -> String {
    String::from(
        "haru commands\n  /help                      command guide\n  /git                       git mode\n  /docker                    docker mode\n\nquick slash commands\n  /git status                repo summary\n  /git log [n]               compact commit view\n  /git branches              local + remote branches\n  /git diff [args]           diff stat or custom diff\n  /git push | /git pull      sync branch\n  /git add <path>            stage files\n  /git commit <message>      commit with message\n  /git checkout <ref>        switch branch / commit\n  /git stash | /git stash-pop\n  /docker ps                 container status\n  /docker images             local images\n  /docker up | /docker down  compose lifecycle\n  /docker build | /docker restart\n  /docker logs <id>          recent logs\n\nkeyboard\n  Alt+G   git status\n  Alt+B   git branches\n  Alt+L   git log\n  Alt+P   git push\n  Alt+O   git pull\n  Alt+D   docker status\n  Alt+U   docker compose up -d\n  Alt+X   docker compose down\n\nclassic aliases\n  gst glog gbr gdiff gco ga gcm gpl gps gstash gpop\n  dps dimg dlogs dbuild dup ddown drestart dstart dstop dshell dstat",
    )
}

fn read_files(args: &[String], working_dir: &str) -> Result<String, String> {
    if args.is_empty() {
        return Err(String::from("cat: missing file operand"));
    }

    let mut output = Vec::new();

    for arg in args {
        let path = resolve_path(arg, working_dir);
        let content = fs::read_to_string(&path).map_err(|error| format!("cat: {arg}: {error}"))?;
        output.push(content);
    }

    Ok(output.join("\n"))
}

fn make_directories(args: &[String], working_dir: &str) -> Result<String, String> {
    if args.is_empty() {
        return Err(String::from("mkdir: missing operand"));
    }

    for arg in args.iter().filter(|arg| !arg.starts_with('-')) {
        fs::create_dir_all(resolve_path(arg, working_dir))
            .map_err(|error| format!("mkdir: {arg}: {error}"))?;
    }

    Ok(String::new())
}

fn touch_files(args: &[String], working_dir: &str) -> Result<String, String> {
    if args.is_empty() {
        return Err(String::from("touch: missing file operand"));
    }

    for arg in args {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(resolve_path(arg, working_dir))
            .map_err(|error| format!("touch: {arg}: {error}"))?;
    }

    Ok(String::new())
}

fn remove_paths(args: &[String], working_dir: &str) -> Result<String, String> {
    let recursive = args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-r" | "-R" | "-rf" | "-fr"));
    let targets = args
        .iter()
        .filter(|arg| !arg.starts_with('-'))
        .collect::<Vec<_>>();

    if targets.is_empty() {
        return Err(String::from("rm: missing operand"));
    }

    for target in targets {
        let path = resolve_path(target, working_dir);
        let metadata = fs::metadata(&path).map_err(|error| format!("rm: {target}: {error}"))?;

        if metadata.is_dir() {
            if recursive {
                fs::remove_dir_all(&path).map_err(|error| format!("rm: {target}: {error}"))?;
            } else {
                return Err(format!("rm: {target}: is a directory"));
            }
        } else {
            fs::remove_file(&path).map_err(|error| format!("rm: {target}: {error}"))?;
        }
    }

    Ok(String::new())
}

fn remove_directories(args: &[String], working_dir: &str) -> Result<String, String> {
    let targets = args
        .iter()
        .filter(|arg| !arg.starts_with('-'))
        .collect::<Vec<_>>();

    if targets.is_empty() {
        return Err(String::from("rmdir: missing operand"));
    }

    for target in targets {
        fs::remove_dir(resolve_path(target, working_dir))
            .map_err(|error| format!("rmdir: {target}: {error}"))?;
    }

    Ok(String::new())
}

fn copy_path(args: &[String], working_dir: &str) -> Result<String, String> {
    if args.len() != 2 {
        return Err(String::from("cp: expected source and destination"));
    }

    let source = resolve_path(&args[0], working_dir);
    let destination = resolve_path(&args[1], working_dir);

    fs::copy(&source, &destination).map_err(|error| format!("cp: {error}"))?;
    Ok(String::new())
}

fn move_path(args: &[String], working_dir: &str) -> Result<String, String> {
    if args.len() != 2 {
        return Err(String::from("mv: expected source and destination"));
    }

    fs::rename(
        resolve_path(&args[0], working_dir),
        resolve_path(&args[1], working_dir),
    )
    .map_err(|error| format!("mv: {error}"))?;

    Ok(String::new())
}

fn resolve_path(path: &str, working_dir: &str) -> PathBuf {
    let expanded = expand_home(path);
    let path = Path::new(&expanded);

    if path.is_absolute() {
        path.to_path_buf()
    } else {
        Path::new(working_dir).join(path)
    }
}

fn expand_home(path: &str) -> String {
    if path == "~" {
        return home_directory();
    }

    if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        return Path::new(&home_directory())
            .join(rest)
            .display()
            .to_string();
    }

    path.to_string()
}

fn home_directory() -> String {
    env::var("USERPROFILE")
        .or_else(|_| env::var("HOME"))
        .unwrap_or_else(|_| String::from("."))
}

fn parse_args(command: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote = None;

    for ch in command.chars() {
        match (ch, quote) {
            ('"' | '\'', None) => quote = Some(ch),
            (c, Some(q)) if c == q => quote = None,
            (c, None) if c.is_whitespace() => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }

    if !current.is_empty() {
        args.push(current);
    }

    args
}

fn normalize_git_slash(command: &str, args: &[String]) -> Option<String> {
    let sub = args.get(1)?.to_ascii_lowercase();
    match sub.as_str() {
        "status" | "st" => Some("gst".to_string()),
        "log" => Some(
            format!("glog {}", join_shell_args(&args[2..])?)
                .trim()
                .to_string(),
        ),
        "branches" | "branch" | "br" => Some("gbr".to_string()),
        "diff" => Some(
            format!("gdiff {}", join_shell_args(&args[2..])?)
                .trim()
                .to_string(),
        ),
        "push" => Some("gps".to_string()),
        "pull" => Some("gpl".to_string()),
        "fetch" => Some("git fetch --all --prune".to_string()),
        "add" => Some(
            format!("ga {}", join_shell_args(&args[2..])?)
                .trim()
                .to_string(),
        ),
        "checkout" | "co" => Some(
            format!("gco {}", join_shell_args(&args[2..])?)
                .trim()
                .to_string(),
        ),
        "stash" if args.get(2).is_some_and(|s| s.eq_ignore_ascii_case("pop")) => {
            Some("gpop".to_string())
        }
        "stash-pop" => Some("gpop".to_string()),
        "stash" => Some("gstash".to_string()),
        "commit" | "cm" => {
            let prefix = args[0].len() + args[1].len() + 2;
            let message = command.get(prefix..)?.trim();
            if message.is_empty() {
                None
            } else {
                Some(format!("git commit -m {}", escape_quotes(message)))
            }
        }
        _ => None,
    }
}

fn normalize_docker_slash(args: &[String]) -> Option<String> {
    let sub = args.get(1)?.to_ascii_lowercase();
    match sub.as_str() {
        "ps" | "status" => Some("dstat".to_string()),
        "images" => Some("dimg".to_string()),
        "logs" => Some(
            format!("dlogs {}", join_shell_args(&args[2..])?)
                .trim()
                .to_string(),
        ),
        "build" => Some("dbuild".to_string()),
        "up" => Some("dup".to_string()),
        "down" => Some("ddown".to_string()),
        "restart" => Some("drestart".to_string()),
        "start" => Some(
            format!("dstart {}", join_shell_args(&args[2..])?)
                .trim()
                .to_string(),
        ),
        "stop" => Some(
            format!("dstop {}", join_shell_args(&args[2..])?)
                .trim()
                .to_string(),
        ),
        "shell" => Some(
            format!("dshell {}", join_shell_args(&args[2..])?)
                .trim()
                .to_string(),
        ),
        _ => None,
    }
}

/// POSIX single-quote escaping. Everything between single quotes is literal to
/// the shell, and an embedded quote is spliced back in as `'\''`, so `$()`,
/// backticks, `;`, `|`, `&` and newlines in a commit message stay data. The
/// result is a complete shell word - never wrap it in quotes again.
fn escape_quotes(input: &str) -> String {
    format!("'{}'", input.replace('\'', "'\\''"))
}

/// Join user-supplied trailing args into a shell command line. The frontend
/// routes these normalisations to a PTY, so an arg containing shell syntax
/// would be executed rather than passed on; reject it and let the caller fall
/// back to the raw command the user actually typed. Docker/git object names,
/// refs, flags and `image:tag` all fit the allowlist.
fn join_shell_args(args: &[String]) -> Option<String> {
    let safe = args.iter().all(|arg| {
        !arg.is_empty()
            && arg.chars().all(|c| {
                c.is_ascii_alphanumeric()
                    || matches!(c, '.' | '_' | '-' | '/' | ':' | '@' | '=' | '+' | ',' | '*')
            })
    });
    if !safe {
        return None;
    }
    Some(args.join(" "))
}

fn git_alias<const N: usize>(base: [&str; N], extra: &[String]) -> Option<ExternalCommand> {
    let program = crate::git::git_binary();
    let mut args = base
        .iter()
        .map(|part| (*part).to_string())
        .collect::<Vec<_>>();
    args.extend(extra.iter().cloned());
    Some(ExternalCommand { program, args })
}

fn git_status_view(working_dir: &str) -> Result<String, String> {
    let output = capture_command(
        &crate::git::git_binary(),
        &["status", "--short", "--branch"],
        working_dir,
    )?;
    Ok(format_git_status_output(&output))
}

fn git_branches_view(working_dir: &str) -> Result<String, String> {
    let output = capture_command(
        &crate::git::git_binary(),
        &["branch", "--all", "--verbose", "--no-abbrev"],
        working_dir,
    )?;
    Ok(format_git_branches_output(&output))
}

fn git_log_view(extra: &[String], working_dir: &str) -> Result<String, String> {
    let mut args = vec![
        "log".to_string(),
        "--oneline".to_string(),
        "--decorate".to_string(),
        "-n".to_string(),
        if extra
            .first()
            .is_some_and(|n| n.chars().all(|ch| ch.is_ascii_digit()))
        {
            extra[0].clone()
        } else {
            "12".to_string()
        },
    ];
    if extra
        .first()
        .is_some_and(|n| n.chars().all(|ch| ch.is_ascii_digit()))
    {
        args.extend(extra[1..].iter().cloned());
    } else {
        args.extend(extra.iter().cloned());
    }
    let refs = args.iter().map(String::as_str).collect::<Vec<_>>();
    let output = capture_command(&crate::git::git_binary(), &refs, working_dir)?;
    Ok(format_git_log_output(&output))
}

fn docker_status_view(working_dir: &str) -> Result<String, String> {
    let args = if has_compose_manifest(working_dir) {
        vec!["compose", "ps", "--format", "json"]
    } else {
        vec![
            "ps",
            "-a",
            "--format",
            "{{.Names}}\t{{.Status}}\t{{.Image}}\t{{.Ports}}",
        ]
    };
    let output = capture_command(&docker_binary(), &args, working_dir)?;
    if has_compose_manifest(working_dir) {
        Ok(format_docker_compose_ps_output(&output))
    } else {
        Ok(format_docker_ps_output(&output))
    }
}

fn docker_images_view() -> Result<String, String> {
    let output = capture_command(
        &docker_binary(),
        &[
            "images",
            "--format",
            "{{.Repository}}\t{{.Tag}}\t{{.ID}}\t{{.Size}}",
        ],
        ".",
    )?;
    Ok(format_docker_images_output(&output))
}

fn capture_command(program: &str, args: &[&str], working_dir: &str) -> Result<String, String> {
    let mut cmd = crate::proc::hidden_cmd(program);
    cmd.args(args);
    cmd.current_dir(working_dir);
    cmd.stdin(std::process::Stdio::null());

    let output = cmd.output().map_err(|error| error.to_string())?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if stderr.is_empty() {
            Err(format!("{program} exited with {}", output.status))
        } else {
            Err(stderr)
        }
    }
}

fn format_git_status_output(output: &str) -> String {
    let mut lines = Vec::new();

    for line in output.lines() {
        if let Some(branch) = line.strip_prefix("## ") {
            let (name, sync) = branch.split_once("...").unwrap_or((branch, ""));
            lines.push(format!("git.branch|{name}"));
            if !sync.is_empty() {
                lines.push(format!("git.sync|{sync}"));
            }
        } else if !line.trim().is_empty() {
            let status = line.get(..2).unwrap_or("").trim().to_string();
            let path = line.get(3..).unwrap_or("").trim();
            lines.push(format!("git.file|{status}|{path}"));
        }
    }

    if lines.len() == 1 {
        lines.push("git.clean".to_string());
    }

    lines.join("\n")
}

fn format_git_branches_output(output: &str) -> String {
    let mut lines = vec![format!("git.section|{} branches", nf::GIT_BRANCH)];
    for raw in output.lines().filter(|line| !line.trim().is_empty()) {
        let current = raw.starts_with('*');
        let body = raw.trim_start_matches(['*', ' ']).trim();
        let mut parts = body.split_whitespace();
        let name = parts.next().unwrap_or("");
        let sha = parts.next().unwrap_or("");
        let rest = parts.collect::<Vec<_>>().join(" ");
        lines.push(format!(
            "git.branch_row|{}|{}|{}|{}",
            if current { "current" } else { "other" },
            name,
            sha,
            rest
        ));
    }
    lines.join("\n")
}

fn format_git_log_output(output: &str) -> String {
    let mut lines = vec![format!("git.section|{} recent commits", nf::GIT_COMMIT)];
    for raw in output.lines().filter(|line| !line.trim().is_empty()) {
        let trimmed = raw.trim_start_matches(['*', '|', '\\', '/', ' ']).trim();
        let mut parts = trimmed.splitn(2, ' ');
        let sha = parts.next().unwrap_or("");
        let summary = parts.next().unwrap_or("");
        lines.push(format!("git.commit|{sha}|{summary}"));
    }
    lines.join("\n")
}

fn format_docker_ps_output(output: &str) -> String {
    let mut lines = vec![format!("docker.section|{} containers", nf::DOCKER)];
    for raw in output.lines().filter(|line| !line.trim().is_empty()) {
        let parts: Vec<&str> = raw.split('\t').collect();
        if parts.len() >= 4 {
            lines.push(format!(
                "docker.row|{}|{}|{}|{}",
                parts[0], parts[1], parts[2], parts[3]
            ));
        }
    }
    lines.join("\n")
}

fn format_docker_compose_ps_output(output: &str) -> String {
    let mut lines = vec![format!("docker.section|{} compose", nf::DOCKER)];
    for raw in output.lines().filter(|line| !line.trim().is_empty()) {
        let name = extract_json_value(raw, "Name")
            .or_else(|| extract_json_value(raw, "Service"))
            .unwrap_or_default();
        let state = extract_json_value(raw, "State").unwrap_or_default();
        let image = extract_json_value(raw, "Image").unwrap_or_default();
        let ports = extract_json_value(raw, "Publishers")
            .or_else(|| extract_json_value(raw, "Ports"))
            .unwrap_or_default();
        lines.push(format!("docker.row|{}|{}|{}|{}", name, state, image, ports));
    }
    lines.join("\n")
}

fn format_docker_images_output(output: &str) -> String {
    let mut lines = vec![format!("docker.section|{} images", nf::DOCKER)];
    for raw in output.lines().filter(|line| !line.trim().is_empty()) {
        let parts: Vec<&str> = raw.split('\t').collect();
        if parts.len() >= 4 {
            lines.push(format!(
                "docker.image|{}|{}|{}|{}",
                parts[0], parts[1], parts[2], parts[3]
            ));
        }
    }
    lines.join("\n")
}

fn extract_json_value(line: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":");
    let start = line.find(&needle)? + needle.len();
    let rest = line[start..].trim_start();
    if let Some(rest) = rest.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some(rest[..end].to_string());
    }
    if let Some(rest) = rest.strip_prefix('[') {
        let end = rest.find(']')?;
        return Some(rest[..end].replace('"', ""));
    }
    let end = rest.find([',', '}']).unwrap_or(rest.len());
    Some(rest[..end].trim().to_string())
}

fn git_log_alias(extra: &[String]) -> Option<ExternalCommand> {
    let program = crate::git::git_binary();
    let mut args = vec![
        "log".to_string(),
        "--oneline".to_string(),
        "--decorate".to_string(),
        "--graph".to_string(),
    ];

    if extra.is_empty() {
        args.push("-n".to_string());
        args.push("12".to_string());
    } else if extra[0].chars().all(|ch| ch.is_ascii_digit()) {
        args.push("-n".to_string());
        args.push(extra[0].clone());
        args.extend(extra[1..].iter().cloned());
    } else {
        args.extend(extra.iter().cloned());
    }

    Some(ExternalCommand { program, args })
}

fn git_commit_alias(extra: &[String]) -> Option<ExternalCommand> {
    let message = extra.first()?;
    let program = crate::git::git_binary();
    let mut args = vec!["commit".to_string(), "-m".to_string(), message.clone()];
    args.extend(extra[1..].iter().cloned());
    Some(ExternalCommand { program, args })
}

fn docker_alias<const N: usize>(base: [&str; N], extra: &[String]) -> Option<ExternalCommand> {
    let program = docker_binary();
    let mut args = base
        .iter()
        .map(|part| (*part).to_string())
        .collect::<Vec<_>>();
    args.extend(extra.iter().cloned());
    Some(ExternalCommand { program, args })
}

fn docker_compose_alias<const N: usize>(
    base: [&str; N],
    extra: &[String],
) -> Option<ExternalCommand> {
    let program = docker_binary();
    let mut args = vec!["compose".to_string()];
    args.extend(base.iter().map(|part| (*part).to_string()));
    args.extend(extra.iter().cloned());
    Some(ExternalCommand { program, args })
}

fn docker_logs_alias(extra: &[String]) -> Option<ExternalCommand> {
    let container = extra.first()?;
    let program = docker_binary();
    let mut args = vec![
        "logs".to_string(),
        "--tail".to_string(),
        "200".to_string(),
        container.clone(),
    ];
    args.extend(extra[1..].iter().cloned());
    Some(ExternalCommand { program, args })
}

fn docker_shell_alias(extra: &[String]) -> Option<ExternalCommand> {
    let container = extra.first()?;
    let program = docker_binary();
    // Default to /bin/sh if no shell is provided
    let shell = extra.get(1).map(|s| s.as_str()).unwrap_or("/bin/sh");
    let args = vec![
        "exec".to_string(),
        "-it".to_string(),
        container.clone(),
        shell.to_string(),
    ];
    Some(ExternalCommand { program, args })
}

fn docker_status_alias(extra: &[String], working_dir: &str) -> Option<ExternalCommand> {
    if has_compose_manifest(working_dir) {
        docker_compose_alias(["ps"], extra)
    } else {
        docker_alias(
            [
                "ps",
                "-a",
                "--format",
                "table {{.Names}}\t{{.Status}}\t{{.Image}}\t{{.Ports}}",
            ],
            extra,
        )
    }
}

fn has_compose_manifest(working_dir: &str) -> bool {
    [
        "docker-compose.yml",
        "docker-compose.yaml",
        "compose.yml",
        "compose.yaml",
    ]
    .iter()
    .any(|name| Path::new(working_dir).join(name).exists())
}

#[cfg(windows)]
fn docker_binary() -> String {
    find_executable("docker.exe")
        .or_else(|| find_executable("docker"))
        .unwrap_or_else(|| "docker".to_string())
}

#[cfg(not(windows))]
fn docker_binary() -> String {
    "docker".to_string()
}

#[cfg(windows)]
fn find_executable(name: &str) -> Option<String> {
    env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.exists())
            .map(|candidate| candidate.display().to_string())
    })
}

#[tauri::command]
pub async fn list_wsl_distros_cmd() -> Vec<crate::pty::WslDistro> {
    tauri::async_runtime::spawn_blocking(move || crate::pty::list_wsl_distros())
        .await
        .unwrap_or_default()
}

#[tauri::command]
pub async fn run_code_mode_script(
    language: String,
    code: String,
    cwd: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::agent_tools::code_mode::CodeModeRunner::run_script(&language, &code, &cwd)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("run_code_mode_script join failed: {}", e))?
}

#[tauri::command]
pub async fn mcp_connect_server_cmd(
    app_handle: tauri::AppHandle,
    name: String,
    command: String,
    args: Vec<String>,
    env: std::collections::HashMap<String, String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mgr = app_handle.state::<parking_lot::Mutex<crate::mcp::McpManager>>();
        let guard = mgr.lock();
        guard
            .save_and_connect(&name, &command, &args, env)
            .map(|_| format!("MCP server '{}' connected successfully", name))
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("mcp_connect_server_cmd join failed: {}", e))?
}

#[tauri::command]
pub async fn mcp_reload_all_cmd(app_handle: tauri::AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mgr = app_handle.state::<parking_lot::Mutex<crate::mcp::McpManager>>();
        let guard = mgr.lock();
        guard
            .reload_all()
            .map(|_| "All MCP servers reloaded".to_string())
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("mcp_reload_all_cmd join failed: {}", e))?
}

#[tauri::command]
pub async fn mcp_list_servers_cmd(app_handle: tauri::AppHandle) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mgr = app_handle.state::<parking_lot::Mutex<crate::mcp::McpManager>>();
        let guard = mgr.lock();
        let servers = guard.list_servers();
        serde_json::to_string(&servers).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("mcp_list_servers_cmd join failed: {}", e))?
}

#[tauri::command]
pub async fn mcp_disconnect_server_cmd(
    app_handle: tauri::AppHandle,
    name: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mgr = app_handle.state::<parking_lot::Mutex<crate::mcp::McpManager>>();
        let guard = mgr.lock();
        if guard.disconnect_server(&name) {
            Ok(format!("MCP server '{}' disconnected", name))
        } else {
            Err(format!("MCP server '{}' not found", name))
        }
    })
    .await
    .map_err(|e| format!("mcp_disconnect_server_cmd join failed: {}", e))?
}

#[tauri::command]
pub async fn mcp_test_server_cmd(
    app_handle: tauri::AppHandle,
    name: String,
) -> Result<usize, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let manager = app_handle.state::<parking_lot::Mutex<crate::mcp::McpManager>>();
        let client = {
            let manager = manager.lock();
            let existing = manager
                .clients
                .lock()
                .get(&name)
                .filter(|client| client.is_alive())
                .cloned();
            match existing {
                Some(client) => client,
                None => {
                    return manager
                        .connect_configured(&name)
                        .map(|client| client.tools.lock().len())
                        .map_err(|error| error.to_string())
                }
            }
        };
        client.fetch_tools().map(|tools| tools.len()).map_err(|_| {
            "The server did not return a valid tool list. Check its connection and logs."
                .to_string()
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn mcp_save_server_cmd(
    app_handle: tauri::AppHandle,
    name: String,
    command: String,
    args: Vec<String>,
    env: std::collections::HashMap<String, String>,
    url: Option<String>,
    headers: Option<std::collections::HashMap<String, String>>,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mgr = app_handle.state::<parking_lot::Mutex<crate::mcp::McpManager>>();
        let guard = mgr.lock();
        if let Some(url) = url {
            guard.save_configured(
                &name,
                crate::mcp::ServerConfig {
                    transport: Some("http".into()),
                    url: Some(url),
                    headers: headers.unwrap_or_default(),
                    command: String::new(),
                    args: Vec::new(),
                    env: Default::default(),
                },
            )
        } else {
            guard.save_and_connect(&name, &command, &args, env)
        }
        .map_err(|e| e.to_string())?;
        let tool_count = guard
            .clients
            .lock()
            .get(&name)
            .map(|c| c.tools.lock().len())
            .unwrap_or(0);
        Ok(serde_json::json!({
            "ok": true,
            "name": name,
            "tool_count": tool_count,
        }))
    })
    .await
    .map_err(|e| format!("mcp_save_server_cmd join failed: {}", e))?
}

#[tauri::command]
pub async fn mcp_remove_server_cmd(
    app_handle: tauri::AppHandle,
    name: String,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mgr = app_handle.state::<parking_lot::Mutex<crate::mcp::McpManager>>();
        let guard = mgr.lock();
        match guard.remove_server(&name) {
            Ok(true) => Ok(serde_json::json!({ "ok": true, "removed": name })),
            Ok(false) => Ok(serde_json::json!({ "ok": false, "error": "server not found" })),
            Err(e) => Err(e.to_string()),
        }
    })
    .await
    .map_err(|e| format!("mcp_remove_server_cmd join failed: {}", e))?
}

#[tauri::command]
pub async fn mcp_list_details_cmd(
    app_handle: tauri::AppHandle,
) -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mgr = app_handle.state::<parking_lot::Mutex<crate::mcp::McpManager>>();
        let guard = mgr.lock();
        Ok(guard.list_server_details())
    })
    .await
    .map_err(|e| format!("mcp_list_details_cmd join failed: {}", e))?
}

#[tauri::command]
pub async fn mcp_list_tools_cmd(
    app_handle: tauri::AppHandle,
) -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mgr = app_handle.state::<parking_lot::Mutex<crate::mcp::McpManager>>();
        let guard = mgr.lock();
        Ok(guard.list_all_tool_details())
    })
    .await
    .map_err(|e| format!("mcp_list_tools_cmd join failed: {}", e))?
}

#[tauri::command]
pub async fn reload_skills_cmd(sandbox_root: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let skills = crate::agent::skills::loader::load_all_skills(&sandbox_root);
        Ok(format!(
            "Skills and instructions hot-reloaded successfully ({} skills)",
            skills.len()
        ))
    })
    .await
    .map_err(|e| format!("reload_skills_cmd join failed: {}", e))?
}
