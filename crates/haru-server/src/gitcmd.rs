//! Git command construction with a consistent safety policy.
//!
//! Checkouts bind-mounted into a container are often owned by a different uid
//! than the server (Windows bind mounts show `root`, Fly volumes are created by
//! the platform). Git then refuses with `detected dubious ownership`.
//!
//! The server is single-tenant by design: the operator mounted exactly this
//! checkout. `-c safe.directory=*` scopes the exception to the git process and
//! avoids writing a global config inside the image.

use std::path::Path;

const SAFE_DIRECTORY: &str = "safe.directory=*";

pub fn std_git(workspace: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command
        .current_dir(workspace)
        .arg("-c")
        .arg(SAFE_DIRECTORY)
        .env("GIT_TERMINAL_PROMPT", "0");
    command
}

pub fn tokio_git(workspace: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("git");
    command
        .current_dir(workspace)
        .arg("-c")
        .arg(SAFE_DIRECTORY)
        .env("GIT_TERMINAL_PROMPT", "0");
    command
}
