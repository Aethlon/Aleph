//! Detached background task runner (`haru background ...`).
//!
//! `haru background start` launches a `haru-server serve` daemon detached from
//! the terminal and remembers it in `~/.haru/background.json`. The CLI's local
//! fallback backend reuses this worker instead of spawning a child that dies
//! with the CLI, so runs keep executing after the CLI or the desktop exits.
//!
//! The worker is loopback-only (`127.0.0.1`), authenticated with a per-start
//! token stored beside its pid, and keeps its data in `~/.haru/background/`
//! (`data/`, `out/`, `server.log`). `haru background stop` terminates it.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use haru_config::{DaemonFile, GlobalConfig};
use serde_json::json;

/// How the worker is described in output.
pub fn label() -> &'static str {
    "background runner"
}

fn work_dir() -> Result<PathBuf, String> {
    let dir = haru_config::ensure_dir()?.join("background");
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    Ok(dir)
}

pub fn log_path() -> Result<PathBuf, String> {
    Ok(work_dir()?.join("server.log"))
}

fn blocking_client(timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("http: {e}"))
}

/// Is the worker at `file` alive and accepting its token?
pub fn probe(file: &DaemonFile) -> bool {
    let Ok(client) = blocking_client(Duration::from_millis(1200)) else {
        return false;
    };
    match client
        .get(format!("{}/v1/models", file.base_url.trim_end_matches('/')))
        .bearer_auth(&file.token)
        .send()
    {
        Ok(response) => response.status().is_success(),
        Err(_) => false,
    }
}

/// The running background worker, if `background.json` points at a live one.
pub fn running() -> Option<DaemonFile> {
    let file = DaemonFile::load_from(&haru_config::background_path())?;
    probe(&file).then_some(file)
}

/// Reuse the running background worker, or start a detached `haru-server serve`.
///
/// Blocking (used from `spawn_blocking` in the async client, and directly by
/// `haru background start`).
pub fn ensure_started(config: &GlobalConfig) -> Result<DaemonFile, String> {
    if let Some(file) = running() {
        return Ok(file);
    }
    if !config.is_connected() {
        return Err("no provider for the background runner. Run `haru connect` first.".to_string());
    }
    if config.provider.id.eq_ignore_ascii_case("anthropic") {
        return Err("the background runner speaks the OpenAI chat protocol; use opencode-go, deepseek, openai, openrouter or a custom OpenAI-compatible endpoint.".to_string());
    }
    let Some(key) = config.resolved_api_key() else {
        return Err("no provider key for the background runner.".to_string());
    };
    let server = crate::client::find_server().ok_or_else(|| {
        "haru-server was not found next to haru-cli. Run scripts/install-cli.ps1 (it copies both), or build it with `cargo build -p haru-server`.".to_string()
    })?;
    let port = {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| format!("pick a local port: {e}"))?;
        listener
            .local_addr()
            .map_err(|e| format!("pick a local port: {e}"))?
            .port()
    };
    let base = work_dir()?;
    let data = base.join("data");
    let out = base.join("out");
    std::fs::create_dir_all(&data).map_err(|e| format!("create {}: {e}", data.display()))?;
    std::fs::create_dir_all(&out).map_err(|e| format!("create {}: {e}", out.display()))?;
    let token = format!("haru_bg_{}", uuid::Uuid::new_v4().simple());
    let log_path = base.join("server.log");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok();
    let mut command = std::process::Command::new(&server);
    command
        .env("HARU_API_TOKEN", &token)
        .env("HARU_BIND_ADDR", "127.0.0.1")
        .env("HARU_PORT", port.to_string())
        .env("HARU_PROVIDER_ENDPOINT", &config.provider.endpoint)
        .env("HARU_PROVIDER_KEY", key)
        .env("HARU_PROVIDER_MODEL", &config.provider.model)
        .env("HARU_DATA_DIR", &data)
        .env("HARU_OUT_DIR", &out)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(
            log.map(std::process::Stdio::from)
                .unwrap_or_else(std::process::Stdio::null),
        );
    // Detach from the terminal: the worker must outlive the CLI that started
    // it. Windows: a new process group with no console; Unix: its own session
    // group.
    #[cfg(windows)]
    let restore_stdio = {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
        // A detached child must not keep the parent's stdout/stderr pipe open
        // (scripts and CI would wait forever for EOF). Clear the inherit flag
        // on our stdio handles for the spawn, then restore it.
        win_detach::disable_stdio_inheritance()
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let spawned = command.spawn();
    #[cfg(windows)]
    win_detach::restore_stdio_inheritance(restore_stdio);
    let child = spawned.map_err(|e| format!("start {}: {e}", server.display()))?;
    let file = DaemonFile {
        base_url: format!("http://127.0.0.1:{port}"),
        token,
        version: env!("CARGO_PKG_VERSION").to_string(),
        pid: child.id(),
        started_ms: haru_telemetry::now_ms(),
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if probe(&file) {
            file.save_to(&haru_config::background_path())?;
            return Ok(file);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(format!(
        "the background runner did not become healthy at {}; see {}",
        file.base_url,
        log_path.display()
    ))
}

/// Stop the background worker (kills the pid from `background.json`).
pub fn stop() -> Result<bool, String> {
    let path = haru_config::background_path();
    let Some(file) = DaemonFile::load_from(&path) else {
        return Ok(false);
    };
    if file.pid > 0 {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &file.pid.to_string(), "/T", "/F"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        #[cfg(unix)]
        {
            let _ = std::process::Command::new("kill")
                .args(["-TERM", &file.pid.to_string()])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
    let _ = std::fs::remove_file(&path);
    Ok(true)
}

/// Last `lines` lines of the worker log.
pub fn log_tail(lines: usize) -> String {
    let Ok(path) = log_path() else {
        return String::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    all[start..].join("\n")
}

/// `haru background <start|stop|status|logs> [--json]`.
pub fn command(config: &GlobalConfig, positional: &[String], as_json: bool) -> i32 {
    let action = positional.first().map(String::as_str).unwrap_or("status");
    match action {
        "start" => match ensure_started(config) {
            Ok(file) => {
                if as_json {
                    println!(
                        "{}",
                        json!({
                            "ok": true,
                            "running": true,
                            "base_url": file.base_url,
                            "pid": file.pid,
                            "version": file.version,
                        })
                    );
                } else {
                    println!("  ✓ {} running at {}", label(), file.base_url);
                    println!(
                        "    pid {} · runs keep going after the CLI or desktop exits",
                        file.pid
                    );
                    println!("    tasks and logs live in ~/.haru/background/ · stop with `haru background stop`");
                }
                0
            }
            Err(error) => {
                if as_json {
                    println!("{}", json!({ "ok": false, "error": error }));
                } else {
                    crate::ui::error(&error);
                }
                1
            }
        },
        "stop" => match stop() {
            Ok(stopped) => {
                if as_json {
                    println!("{}", json!({ "ok": true, "stopped": stopped }));
                } else if stopped {
                    println!("  ✓ {} stopped", label());
                } else {
                    println!("  {} is not running", label());
                }
                0
            }
            Err(error) => {
                crate::ui::error(&error);
                1
            }
        },
        "logs" => {
            let lines = positional
                .get(1)
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(60);
            let tail = log_tail(lines);
            if as_json {
                println!("{}", json!({ "ok": true, "log": tail }));
            } else if tail.is_empty() {
                println!(
                    "  no log output yet · {}",
                    log_path()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default()
                );
            } else {
                println!("{tail}");
            }
            0
        }
        "status" => {
            let file = running();
            let log = log_path()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            if as_json {
                println!(
                    "{}",
                    json!({
                        "ok": true,
                        "running": file.is_some(),
                        "base_url": file.as_ref().map(|f| f.base_url.clone()),
                        "pid": file.as_ref().map(|f| f.pid),
                        "version": file.as_ref().map(|f| f.version.clone()),
                        "log": log,
                    })
                );
            } else if let Some(file) = file {
                println!("  ✓ {} running", label());
                println!(
                    "    url {} · pid {} · v{}",
                    file.base_url, file.pid, file.version
                );
                println!("    log {log}");
            } else {
                println!("  {} is not running", label());
                println!("    start it with `haru background start` (or it starts when the desktop is closed and a provider is connected)");
            }
            0
        }
        other => {
            let message =
                format!("unknown background command '{other}' · start | stop | status | logs");
            if as_json {
                println!("{}", json!({ "ok": false, "error": message }));
            } else {
                crate::ui::error(&message);
            }
            1
        }
    }
}

/// Minimal Win32 calls to stop a detached child from inheriting the parent's
/// stdout/stderr pipes. No extra crate: three kernel32 functions via FFI.
#[cfg(windows)]
mod win_detach {
    use std::ffi::c_void;

    type Handle = *mut c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> Handle;
        fn GetHandleInformation(h_object: Handle, lpdw_flags: *mut u32) -> i32;
        fn SetHandleInformation(h_object: Handle, dw_mask: u32, dw_flags: u32) -> i32;
    }

    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

    pub type Saved = [(Handle, u32); 3];

    pub fn disable_stdio_inheritance() -> Saved {
        let mut saved: Saved = [(std::ptr::null_mut(), 0); 3];
        for (slot, id) in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .into_iter()
            .enumerate()
        {
            let handle = unsafe { GetStdHandle(id) };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                continue;
            }
            let mut flags = 0u32;
            if unsafe { GetHandleInformation(handle, &mut flags) } != 0 {
                if flags & HANDLE_FLAG_INHERIT != 0 {
                    unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
                }
                saved[slot] = (handle, flags);
            }
        }
        saved
    }

    pub fn restore_stdio_inheritance(saved: Saved) {
        for (handle, flags) in saved {
            if !handle.is_null() && flags & HANDLE_FLAG_INHERIT != 0 {
                unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, flags) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_or_missing_file_is_not_running() {
        // Point HARU_HOME at a temp dir with no background.json.
        let dir =
            std::env::temp_dir().join(format!("haru-bg-test-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("background.json");
        assert!(DaemonFile::load_from(&path).is_none());
        let stale = DaemonFile {
            base_url: "http://127.0.0.1:9".to_string(),
            token: "haru_bg_stale".to_string(),
            version: "0.1.0".to_string(),
            pid: 0,
            started_ms: 0,
        };
        stale.save_to(&path).unwrap();
        let loaded = DaemonFile::load_from(&path).unwrap();
        assert!(!probe(&loaded), "a dead port must not probe healthy");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
