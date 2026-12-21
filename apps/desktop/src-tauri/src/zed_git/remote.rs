use url::Url;

use crate::zed_git::types::GitRemote;

pub fn parse_remote_url(url_str: &str) -> Option<(String, String, String)> {
    // Handle SCP-style URLs: git@github.com:user/repo.git
    if let Some(at_pos) = url_str.find('@') {
        if at_pos > 0 {
            if let Some(colon_pos) = url_str[at_pos..].find(':') {
                let colon_pos = at_pos + colon_pos;
                // Only treat as SCP if there's no '://' before the colon
                if !url_str.contains("://") {
                    let host = url_str[at_pos + 1..colon_pos].to_string();
                    let path = url_str[colon_pos + 1..].to_string();
                    let path_clean = path.strip_suffix(".git").unwrap_or(&path);
                    let mut parts = path_clean.splitn(2, '/');
                    let owner = parts.next()?.to_string();
                    let repo = parts.next()?.to_string();
                    return Some((host, owner, repo));
                }
            }
        }
    }

    // Handle standard URLs: https://github.com/user/repo.git
    if let Ok(parsed) = Url::parse(url_str) {
        let host = parsed.host_str()?.to_string();
        let path = parsed.path().to_string();
        let path_clean = path.strip_suffix(".git").unwrap_or(&path);
        let path_clean = path_clean.strip_prefix('/').unwrap_or(path_clean);
        let mut parts = path_clean.splitn(2, '/');
        let owner = parts.next()?.to_string();
        let repo = parts.next()?.to_string();
        return Some((host, owner, repo));
    }

    None
}

pub fn fetch_remotes(dir: &str) -> Result<Vec<GitRemote>, String> {
    // Get remote names
    let output = crate::zed_git::git_command(dir)
        .args(["remote"])
        .output()
        .map_err(|e| format!("Failed to list git remotes: {}", e))?;

    if !output.status.success() {
        return Ok(Vec::new());
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut remotes = Vec::new();

    for line in text.lines() {
        let name = line.trim().to_string();
        if name.is_empty() {
            continue;
        }

        // Get fetch URL for this remote
        let url_output = crate::zed_git::git_command(dir)
            .args(["remote", "get-url", &name])
            .output()
            .map_err(|e| format!("Failed to get URL for remote '{}': {}", name, e))?;

        let fetch_url = String::from_utf8_lossy(&url_output.stdout)
            .trim()
            .to_string();

        // Get push URL (may differ from fetch)
        let push_url_output = crate::zed_git::git_command(dir)
            .args(["remote", "get-url", "--push", &name])
            .output();

        let push_url = if let Ok(ref out) = push_url_output {
            if out.status.success() {
                String::from_utf8_lossy(&out.stdout).trim().to_string()
            } else {
                fetch_url.clone()
            }
        } else {
            fetch_url.clone()
        };

        remotes.push(GitRemote {
            name,
            url: push_url,
            fetch_url,
        });
    }

    Ok(remotes)
}

/// Detect the hosting provider from a remote URL and extract owner/repo.
/// Returns (host, owner, repo).
pub fn detect_hosting_provider(url: &str) -> Option<(String, String, String)> {
    let (host, owner, repo) = parse_remote_url(url)?;

    let provider = if host.contains("github.com") {
        "github".to_string()
    } else if host.contains("gitlab.com") || host.contains("gitlab") {
        "gitlab".to_string()
    } else {
        host
    };

    Some((provider, owner, repo))
}
