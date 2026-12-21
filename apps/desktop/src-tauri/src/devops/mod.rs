// DevOps helpers that need process or network access.
//
// GitHub Actions reuses the existing remote parser and the GITHUB_TOKEN
// environment variable (the same convention as the PR helpers). SSH commands
// shell out to the system OpenSSH client so the user's agent/known_hosts setup
// keeps working; no password is ever stored by HARU. Tunnels are child
// processes kept in a process-global registry and killed on request.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::Write,
    process::{Child, Command, Stdio},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHost {
    pub label: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub identity_file: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshEntry {
    pub name: String,
    pub is_dir: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubRun {
    pub id: u64,
    pub name: String,
    pub display_title: String,
    pub branch: String,
    pub event: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub created_at: String,
    pub html_url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubRepo {
    pub owner: String,
    pub repo: String,
    pub provider: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TunnelInfo {
    pub id: String,
    pub label: String,
    pub local_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
    pub pid: u32,
}

static TUNNELS: OnceLock<Mutex<HashMap<String, (TunnelInfo, Child)>>> = OnceLock::new();

fn tunnels() -> &'static Mutex<HashMap<String, (TunnelInfo, Child)>> {
    TUNNELS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_id(prefix: &str) -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{prefix}_{ms}")
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn ssh_base(host: &SshHost, batch: bool) -> Command {
    let mut cmd = crate::proc::hidden_cmd("ssh");
    if let Some(key) = host
        .identity_file
        .as_deref()
        .filter(|k| !k.trim().is_empty())
    {
        cmd.arg("-i").arg(key);
    }
    cmd.arg("-p").arg(host.port.to_string());
    if batch {
        cmd.arg("-o").arg("BatchMode=yes");
        cmd.arg("-o").arg("ConnectTimeout=8");
    }
    cmd
}

fn ssh_command(host: &SshHost, batch: bool) -> Command {
    let mut cmd = ssh_base(host, batch);
    cmd.arg(format!("{}@{}", host.user, host.host));
    cmd
}

fn truncate_output(mut text: String, cap: usize) -> String {
    if text.len() > cap {
        text.truncate(cap);
        text.push_str("\n… output truncated by HARU");
    }
    text
}

fn run_ssh(host: &SshHost, remote_command: &str) -> Result<String, String> {
    let output = ssh_command(host, true)
        .arg(remote_command)
        .output()
        .map_err(|e| format!("Could not start ssh: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("ssh exited with {}", output.status)
        } else {
            err
        });
    }
    Ok(truncate_output(
        String::from_utf8_lossy(&output.stdout).to_string(),
        200_000,
    ))
}

#[tauri::command]
pub async fn ssh_list_dir(host: SshHost, path: String) -> Result<Vec<SshEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let target = if path.trim().is_empty() {
            ".".to_string()
        } else {
            path
        };
        // `ls -1p` appends `/` to directories and is available on GNU and BSD
        // userlands, unlike `find -printf`.
        let out = run_ssh(&host, &format!("cd {} && ls -1p", shell_quote(&target)))?;
        let mut entries = Vec::new();
        for line in out.lines() {
            let name = line.trim();
            if name.is_empty() || name == "./" || name == "../" {
                continue;
            }
            entries.push(SshEntry {
                name: name.trim_end_matches('/').to_string(),
                is_dir: name.ends_with('/'),
            });
        }
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.cmp(&b.name)));
        Ok(entries)
    })
    .await
    .map_err(|e| format!("ssh_list_dir join failed: {e}"))?
}

#[tauri::command]
pub async fn ssh_read_file(host: SshHost, path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        run_ssh(&host, &format!("cat {}", shell_quote(&path)))
    })
    .await
    .map_err(|e| format!("ssh_read_file join failed: {e}"))?
}

#[tauri::command]
pub async fn ssh_write_file(host: SshHost, path: String, content: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut child = ssh_command(&host, true)
            .arg(format!("cat > {}", shell_quote(&path)))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Could not start ssh: {e}"))?;
        child
            .stdin
            .as_mut()
            .ok_or_else(|| "ssh stdin unavailable".to_string())?
            .write_all(content.as_bytes())
            .map_err(|e| e.to_string())?;
        let output = child.wait_with_output().map_err(|e| e.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    })
    .await
    .map_err(|e| format!("ssh_write_file join failed: {e}"))?
}

#[tauri::command]
pub async fn ssh_test(host: SshHost) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || run_ssh(&host, "echo haru-ssh-ok"))
        .await
        .map_err(|e| format!("ssh_test join failed: {e}"))?
}

#[tauri::command]
pub async fn ssh_exec(host: SshHost, command: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || run_ssh(&host, &command))
        .await
        .map_err(|e| format!("ssh_exec join failed: {e}"))?
}

#[tauri::command]
pub async fn ssh_tunnel_start(
    host: SshHost,
    local_port: u16,
    remote_host: String,
    remote_port: u16,
) -> Result<TunnelInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut cmd = ssh_base(&host, true);
        cmd.arg("-N")
            .arg("-o")
            .arg("ExitOnForwardFailure=yes")
            .arg("-L")
            .arg(format!("{}:{}:{}", local_port, remote_host, remote_port))
            .arg(format!("{}@{}", host.user, host.host))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Could not start ssh tunnel: {e}"))?;
        // Give OpenSSH a moment to fail authentication / bind the port. Without
        // this, a dead tunnel would be reported as active until the next list.
        std::thread::sleep(std::time::Duration::from_millis(350));
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!(
                "ssh tunnel exited immediately ({status}). Check the host and port."
            ));
        }
        let pid = child.id();
        let id = now_id("tunnel");
        let info = TunnelInfo {
            id: id.clone(),
            label: format!("{} → {}:{}", local_port, remote_host, remote_port),
            local_port,
            remote_host,
            remote_port,
            pid,
        };
        tunnels()
            .lock()
            .map_err(|e| e.to_string())?
            .insert(id, (info.clone(), child));
        Ok(info)
    })
    .await
    .map_err(|e| format!("ssh_tunnel_start join failed: {e}"))?
}

#[tauri::command]
pub async fn ssh_tunnel_list() -> Result<Vec<TunnelInfo>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let mut map = tunnels().lock().map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        let mut dead = Vec::new();
        for (id, (info, child)) in map.iter_mut() {
            match child.try_wait() {
                Ok(None) => out.push(info.clone()),
                _ => dead.push(id.clone()),
            }
        }
        for id in dead {
            map.remove(&id);
        }
        out.sort_by_key(|t| t.local_port);
        Ok(out)
    })
    .await
    .map_err(|e| format!("ssh_tunnel_list join failed: {e}"))?
}

#[tauri::command]
pub async fn ssh_tunnel_stop(id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut map = tunnels().lock().map_err(|e| e.to_string())?;
        if let Some((_, mut child)) = map.remove(&id) {
            let _ = child.kill();
            let _ = child.wait();
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("ssh_tunnel_stop join failed: {e}"))?
}

fn github_client() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .user_agent("haru-devops")
        .build()
        .unwrap_or_else(|_| reqwest::blocking::Client::new())
}

#[tauri::command]
pub async fn github_actions_repo(dir: String) -> Result<GithubRepo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let remotes = crate::zed_git::remote::fetch_remotes(&dir)?;
        let remote = remotes
            .iter()
            .find(|r| r.name == "origin")
            .or_else(|| remotes.first())
            .ok_or_else(|| "No git remote is configured.".to_string())?;
        let (host, owner, repo) = crate::zed_git::remote::parse_remote_url(&remote.url)
            .ok_or_else(|| format!("Could not parse remote URL: {}", remote.url))?;
        if !host.contains("github") {
            return Err(format!("This remote is not GitHub: {host}"));
        }
        Ok(GithubRepo {
            owner,
            repo,
            provider: "github".to_string(),
        })
    })
    .await
    .map_err(|e| format!("github_actions_repo join failed: {e}"))?
}

#[tauri::command]
pub async fn github_actions_runs(
    dir: String,
    limit: Option<u32>,
) -> Result<Vec<GithubRun>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let repo = {
            let remotes = crate::zed_git::remote::fetch_remotes(&dir)?;
            let remote = remotes
                .iter()
                .find(|r| r.name == "origin")
                .or_else(|| remotes.first())
                .ok_or_else(|| "No git remote is configured.".to_string())?;
            let (host, owner, repo) = crate::zed_git::remote::parse_remote_url(&remote.url)
                .ok_or_else(|| format!("Could not parse remote URL: {}", remote.url))?;
            if !host.contains("github") {
                return Err(format!("This remote is not GitHub: {host}"));
            }
            (owner, repo)
        };
        let per_page = limit.unwrap_or(20).clamp(1, 50);
        let url = format!(
            "https://api.github.com/repos/{}/{}/actions/runs?per_page={per_page}",
            repo.0, repo.1
        );
        let mut request = github_client()
            .get(&url)
            .header("Accept", "application/vnd.github+json");
        if let Ok(token) = std::env::var("GITHUB_TOKEN").or_else(|_| std::env::var("GH_TOKEN")) {
            if !token.trim().is_empty() {
                request = request.header("Authorization", format!("Bearer {token}"));
            }
        }
        let response = request
            .send()
            .map_err(|e| format!("GitHub request failed: {e}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().unwrap_or_default();
            return Err(format!(
                "GitHub returned {status}: {}",
                body.chars().take(300).collect::<String>()
            ));
        }
        let value: serde_json::Value = response.json().map_err(|e| e.to_string())?;
        let runs = value["workflow_runs"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        Ok(runs
            .into_iter()
            .map(|run| GithubRun {
                id: run["id"].as_u64().unwrap_or(0),
                name: run["name"].as_str().unwrap_or("Workflow").to_string(),
                display_title: run["display_title"]
                    .as_str()
                    .or_else(|| run["head_commit"]["message"].as_str())
                    .unwrap_or("")
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string(),
                branch: run["head_branch"].as_str().unwrap_or("").to_string(),
                event: run["event"].as_str().unwrap_or("").to_string(),
                status: run["status"].as_str().unwrap_or("unknown").to_string(),
                conclusion: run["conclusion"].as_str().map(str::to_string),
                created_at: run["created_at"].as_str().unwrap_or("").to_string(),
                html_url: run["html_url"].as_str().unwrap_or("").to_string(),
            })
            .collect())
    })
    .await
    .map_err(|e| format!("github_actions_runs join failed: {e}"))?
}
