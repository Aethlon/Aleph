pub mod conflicts;
pub mod fast;
pub mod workspace;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
};

pub fn git_command(dir: &str) -> Command {
    let mut cmd = crate::proc::hidden_cmd(&git_binary());
    cmd.current_dir(dir);
    cmd.stdin(std::process::Stdio::null());
    cmd
}

use serde::{Deserialize, Serialize};

/// Cached git context for a working directory.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct GitStatus {
    pub head: Option<String>,
    pub branch: Option<String>,
    pub changed: usize,
    pub staged: usize,
    pub modified: usize,
    pub untracked: usize,
    pub conflicted: usize,
    pub ahead: i32,
    pub behind: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileState {
    Clean,
    Staged,
    Modified,
    Untracked,
    Conflicted,
}

/// Project/stack type detected from the working directory.
#[derive(Clone, PartialEq)]
pub enum ProjectKind {
    Rust,
    Node,
    Python,
    Go,
    Java,
    Ruby,
    Docker,
    Unknown,
}

impl ProjectKind {
    pub fn label(&self) -> &'static str {
        match self {
            ProjectKind::Rust => " rust",
            ProjectKind::Node => " node",
            ProjectKind::Python => " python",
            ProjectKind::Go => " go",
            ProjectKind::Java => " java",
            ProjectKind::Ruby => " ruby",
            ProjectKind::Docker => " docker",
            ProjectKind::Unknown => "",
        }
    }
}

impl GitStatus {
    pub fn is_clean(&self) -> bool {
        self.staged == 0 && self.modified == 0 && self.untracked == 0 && self.conflicted == 0
    }

    pub fn is_in_repo(&self) -> bool {
        self.branch.is_some()
    }
}

pub fn is_git_repo_fast(dir: &str) -> bool {
    let mut current = Path::new(dir);
    loop {
        if current.join(".git").exists() {
            return true;
        }
        match current.parent() {
            Some(parent) => current = parent,
            None => break,
        }
    }
    false
}

/// Fetch full git status. v1.0 hits libgit2 first (in-process, ~5-15ms),
/// falling back to the subprocess porcelain v2 parser if libgit2 can't
/// open the repo for any reason. Subprocess path retained as a safety net
/// for exotic worktree configs.
pub fn fetch(dir: &str) -> Option<GitStatus> {
    if !is_git_repo_fast(dir) {
        return None;
    }

    if let Some(status) = fast::fast_status(dir) {
        return Some(status);
    }

    // Fallback: legacy subprocess path. Runs `git status --porcelain=v2`.
    let output = git_command(dir)
        .args(["status", "--porcelain=v2", "--branch"])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let text = String::from_utf8_lossy(&output.stdout);
    Some(parse_status(&text))
}

fn parse_status(text: &str) -> GitStatus {
    let mut s = GitStatus::default();

    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# branch.oid ") {
            if rest != "(initial)" {
                s.head = Some(rest.chars().take(7).collect());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.head ") {
            s.branch = if rest == "(detached)" {
                Some("HEAD".to_string())
            } else {
                Some(rest.to_string())
            };
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            let mut parts = rest.split_whitespace();
            s.ahead = parts
                .next()
                .and_then(|p| p.trim_start_matches('+').parse().ok())
                .unwrap_or(0);
            s.behind = parts
                .next()
                .and_then(|p| p.trim_start_matches('-').parse().ok())
                .unwrap_or(0);
        } else if line.starts_with("1 ") || line.starts_with("2 ") {
            s.changed += 1;
            let xy: Vec<char> = line[2..4].chars().collect();
            let x = xy.first().copied().unwrap_or('.');
            let y = xy.get(1).copied().unwrap_or('.');
            if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
                s.conflicted += 1;
            } else {
                if x != '.' {
                    s.staged += 1;
                }
                if y != '.' {
                    s.modified += 1;
                }
            }
        } else if line.starts_with("u ") {
            s.changed += 1;
            s.conflicted += 1;
        } else if line.starts_with("? ") {
            s.changed += 1;
            s.untracked += 1;
        }
    }

    s
}

/// Detect project stack from files in the directory.
pub fn detect_project_kind(dir: &str) -> ProjectKind {
    let Some(p) = nearest_project_dir(Path::new(dir)) else {
        return ProjectKind::Unknown;
    };

    if p.join("Cargo.toml").exists() {
        return ProjectKind::Rust;
    }
    if p.join("package.json").exists() {
        return ProjectKind::Node;
    }
    if p.join("pyproject.toml").exists()
        || p.join("requirements.txt").exists()
        || p.join("setup.py").exists()
    {
        return ProjectKind::Python;
    }
    if p.join("go.mod").exists() {
        return ProjectKind::Go;
    }
    if p.join("pom.xml").exists() || p.join("build.gradle").exists() {
        return ProjectKind::Java;
    }
    if p.join("Gemfile").exists() {
        return ProjectKind::Ruby;
    }
    if has_docker_markers(p) {
        return ProjectKind::Docker;
    }

    ProjectKind::Unknown
}

fn nearest_project_dir(start: &Path) -> Option<&Path> {
    start.ancestors().find(|dir| {
        dir.join("Cargo.toml").exists()
            || dir.join("package.json").exists()
            || dir.join("pyproject.toml").exists()
            || dir.join("requirements.txt").exists()
            || dir.join("setup.py").exists()
            || dir.join("go.mod").exists()
            || dir.join("pom.xml").exists()
            || dir.join("build.gradle").exists()
            || dir.join("Gemfile").exists()
            || has_docker_markers(dir)
    })
}

fn has_docker_markers(dir: &Path) -> bool {
    [
        "Dockerfile",
        "dockerfile",
        "docker-compose.yml",
        "docker-compose.yaml",
        "compose.yml",
        "compose.yaml",
    ]
    .iter()
    .any(|name| dir.join(name).exists())
}

#[cfg(windows)]
pub fn git_binary() -> String {
    let default_cmd = std::path::Path::new(r"C:\Program Files\Git\cmd\git.exe");
    if default_cmd.exists() {
        return default_cmd.to_string_lossy().to_string();
    }
    let default_x86 = std::path::Path::new(r"C:\Program Files (x86)\Git\cmd\git.exe");
    if default_x86.exists() {
        return default_x86.to_string_lossy().to_string();
    }
    "git".to_string()
}

#[cfg(not(windows))]
pub fn git_binary() -> String {
    "git".to_string()
}

pub fn get_file_statuses(dir: &str) -> HashMap<String, FileState> {
    if !is_git_repo_fast(dir) {
        return HashMap::new();
    }
    let dir = Path::new(dir);
    let Some(repo_root) = repo_root(dir) else {
        return HashMap::new();
    };

    let relative = dir.strip_prefix(&repo_root).ok();
    let pathspec = relative
        .map(|path| {
            if path.as_os_str().is_empty() {
                ".".to_string()
            } else {
                path.display().to_string().replace('\\', "/")
            }
        })
        .unwrap_or_else(|| ".".to_string());

    let mut map = HashMap::new();
    let output = git_command(&dir.to_string_lossy())
        .args([
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignored=no",
            "--",
            &pathspec,
        ])
        .output();

    if let Ok(output) = output {
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            if let Some((name, state)) = parse_file_status_line(line) {
                map.entry(name)
                    .and_modify(|current| *current = combine_file_states(*current, state))
                    .or_insert(state);
            }
        }
    }

    map
}

pub fn repo_root(dir: &Path) -> Option<PathBuf> {
    let output = git_command(&dir.to_string_lossy())
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let root = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if root.is_empty() {
        None
    } else {
        Some(PathBuf::from(root))
    }
}

fn parse_file_status_line(line: &str) -> Option<(String, FileState)> {
    if let Some(rest) = line.strip_prefix("?? ") {
        return Some((top_level_name(rest), FileState::Untracked));
    }
    if line.len() < 4 {
        return None;
    }
    let status = &line[..2];
    let path = line[3..].trim();
    if path.is_empty() {
        return None;
    }
    Some((top_level_name(path), status_to_file_state(status)))
}

fn top_level_name(path: &str) -> String {
    path.split(" -> ")
        .last()
        .unwrap_or(path)
        .trim_matches('"')
        .replace('\\', "/")
        .split('/')
        .next()
        .unwrap_or(path)
        .to_string()
}

fn status_to_file_state(status: &str) -> FileState {
    let mut chars = status.chars();
    let x = chars.next().unwrap_or(' ');
    let y = chars.next().unwrap_or(' ');

    if x == 'U' || y == 'U' || (x == 'A' && y == 'A') || (x == 'D' && y == 'D') {
        FileState::Conflicted
    } else if x != ' ' {
        FileState::Staged
    } else if y != ' ' {
        FileState::Modified
    } else {
        FileState::Clean
    }
}

fn combine_file_states(left: FileState, right: FileState) -> FileState {
    use FileState::*;
    match (left, right) {
        (Conflicted, _) | (_, Conflicted) => Conflicted,
        (Untracked, _) | (_, Untracked) => Untracked,
        (Modified, _) | (_, Modified) => Modified,
        (Staged, _) | (_, Staged) => Staged,
        _ => Clean,
    }
}
