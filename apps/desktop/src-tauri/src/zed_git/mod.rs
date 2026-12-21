pub mod blame;
pub mod fast;
pub mod hosting_provider;
pub mod remote;
pub mod stash;
pub mod tauri_adapter;
pub mod types;
pub mod workspace;

pub use types::*;

use std::path::Path;
use std::process::Command;

pub fn git_command(dir: &str) -> Command {
    let mut cmd = crate::proc::hidden_cmd(&git_binary());
    cmd.current_dir(dir);
    cmd.stdin(std::process::Stdio::null());
    cmd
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

pub fn repo_root(dir: &str) -> Option<String> {
    let output = git_command(dir)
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
        Some(root)
    }
}
