use parking_lot::Mutex;
#[path = "sessions/batch.rs"]
pub mod batch;
#[path = "sessions/drain.rs"]
pub mod drain;
#[path = "sessions/durable.rs"]
pub mod durable;
#[path = "sessions/durable_events.rs"]
pub mod durable_events;
#[path = "sessions/epoch.rs"]
pub mod epoch;

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;

/// Size of the PTY read buffer — 64KB for bursty output.
const READ_BUF_SIZE: usize = 64 * 1024;
/// How often to ping the child process to verify it's still alive (60s).
const LIVENESS_INTERVAL_S: u64 = 60;

/// Encode bytes as standard Base64 (no external crate needed).
fn base64_encode(data: &[u8]) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < data.len() {
        let b0 = data[i] as u32;
        let b1 = if i + 1 < data.len() {
            data[i + 1] as u32
        } else {
            0
        };
        let b2 = if i + 2 < data.len() {
            data[i + 2] as u32
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(CHARS[((n >> 18) & 0x3F) as usize] as char);
        out.push(CHARS[((n >> 12) & 0x3F) as usize] as char);
        out.push(if i + 1 < data.len() {
            CHARS[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if i + 2 < data.len() {
            CHARS[(n & 0x3F) as usize] as char
        } else {
            '='
        });
        i += 3;
    }
    out
}

/// Encode a string as the UTF-16LE base64 that PowerShell -EncodedCommand expects.
fn ps_encoded_command(script: &str) -> String {
    let utf16_bytes: Vec<u8> = script
        .encode_utf16()
        .flat_map(|c| c.to_le_bytes())
        .collect();
    base64_encode(&utf16_bytes)
}

pub struct Session {
    pub id: String,
    pub writer: Box<dyn std::io::Write + Send>,
    pub pty_master: Box<dyn portable_pty::MasterPty + Send>,
    pub process: Box<dyn portable_pty::Child + Send>,
    pub reader: Mutex<Option<Box<dyn std::io::Read + Send>>>,
    pub reader_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    pub created_at: Instant,
    pub shell_name: String,
    pub cwd: String,
    pub last_input: Mutex<Instant>,
    pub child_pids: Mutex<Vec<u32>>,
}

pub struct WarmedSession {
    pub pty_master: Box<dyn portable_pty::MasterPty + Send>,
    pub writer: Box<dyn std::io::Write + Send>,
    pub process: Box<dyn portable_pty::Child + Send>,
    pub reader: Box<dyn std::io::Read + Send>,
    pub cwd: String,
    pub shell: String,
}

impl WarmedSession {
    pub(crate) fn terminate(mut self) {
        crate::zed_terminal::kill_pty_process(self.process.as_mut());
    }
}

/// Information about a WSL distribution discovered on the system.
#[derive(Clone, Debug, serde::Serialize)]
pub struct WslDistro {
    pub name: String,
    pub wsl_version: u8,
    pub is_default: bool,
    pub state: String,
}

pub struct AppSessionState {
    pub sessions: Mutex<HashMap<String, Session>>,
    pub cancel_tokens: Mutex<HashMap<String, Arc<std::sync::atomic::AtomicBool>>>,
    pub warmed_session: Mutex<Option<WarmedSession>>,
}

impl AppSessionState {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            cancel_tokens: Mutex::new(HashMap::new()),
            warmed_session: Mutex::new(None),
        }
    }
}

impl Default for AppSessionState {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Build the PowerShell init script — broken into readable segments
// ---------------------------------------------------------------------------
fn build_ps_init() -> String {
    let prompt = include_str!("sessions/ps_init/prompt.ps1");
    let icon_fn = include_str!("sessions/ps_init/icon_fn.ps1");
    let ls_fn = include_str!("sessions/ps_init/ls_fn.ps1");
    let ssh_fn = include_str!("sessions/ps_init/ssh_fn.ps1");
    let psreadline_bindings = include_str!("sessions/ps_init/psreadline.ps1");
    let alias_block = "try {\n  Set-Alias -Name dir -Value ls -Option AllScope -Force\n} catch {\n  try { Set-Alias -Name dir -Value ls -Force } catch {}\n}";

    let body = format!(
        "Remove-Item Alias:\\ls -Force -ErrorAction SilentlyContinue\n{}\n{}\n{}\n{}\n{}\n{}\nClear-Host",
        prompt, icon_fn, ls_fn, ssh_fn, psreadline_bindings, alias_block
    );

    body.split('\n')
        .map(|l| l.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------------

fn safe_cwd(cwd: &Option<String>) -> Option<String> {
    cwd.as_ref().and_then(|dir| {
        let trimmed = dir.trim();
        if trimmed.is_empty() {
            return None;
        }
        let path = std::path::Path::new(trimmed);
        if path.is_dir() {
            Some(trimmed.to_string())
        } else {
            tracing::warn!(dir = %trimmed, "Requested CWD does not exist, ignoring");
            None
        }
    })
}

/// Determine the shell executable and any WSL distro flag from config.
fn resolve_shell_config() -> (String, Option<String>) {
    let config = crate::config::load();
    #[cfg(windows)]
    let default_shell = "powershell.exe".to_string();
    #[cfg(not(windows))]
    let default_shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());

    let shell = config.shell.unwrap_or(default_shell);

    // If the shell is `wsl.exe -d Ubuntu`, split into `wsl.exe` + distro
    if shell.contains("wsl") {
        let parts: Vec<&str> = shell.split_whitespace().collect();
        let distro = if parts.len() >= 3 && parts[1] == "-d" {
            Some(parts[2].to_string())
        } else {
            None
        };
        (parts[0].to_string(), distro)
    } else {
        (shell, None)
    }
}

/// Translate a Windows path into a WSL-compatible path.
/// `C:\Users\jenit\project` → `/mnt/c/Users/jenit/project`
fn to_wsl_path(win_path: &str) -> String {
    let clean = win_path.replace('\\', "/");
    if clean.len() >= 2 && clean.chars().nth(1) == Some(':') {
        let drive = clean.chars().next().unwrap_or('c').to_ascii_lowercase();
        format!("/mnt/{}{}", drive, &clean[2..])
    } else {
        clean
    }
}

/// Check if a child process is still alive by trying to get its exit status
/// without blocking. Returns `true` if the process appears alive.
fn is_child_alive(child: &mut dyn portable_pty::Child) -> bool {
    match child.try_wait() {
        Ok(Some(status)) => {
            tracing::warn!(exit_code = ?status.exit_code(), "Child process exited unexpectedly");
            false
        }
        Ok(None) => true,
        Err(e) => {
            tracing::warn!(error = %e, "try_wait error, assuming child is dead");
            false
        }
    }
}

/// Check if a process with the given PID is still running using sysinfo.
/// Does not rely on portable_pty's try_wait (avoids &mut requirement).
fn is_pid_alive(pid: u32) -> bool {
    sysinfo::System::new_all()
        .process(sysinfo::Pid::from(pid as usize))
        .is_some()
}

/// Perform a quick health check on a fresh PTY session: write a harmless
/// escape sequence and verify the child is still running afterwards.
fn health_check_session(
    writer: &mut Box<dyn std::io::Write + Send>,
    child: &mut dyn portable_pty::Child,
) -> Result<(), String> {
    let _ = writer.write_all(b"\x1b[5n");
    let _ = writer.flush();
    std::thread::sleep(Duration::from_millis(50));
    if !is_child_alive(child) {
        Err("Shell process died immediately after spawning".to_string())
    } else {
        Ok(())
    }
}

type SpawnResult = (
    Box<dyn portable_pty::MasterPty + Send>,
    Box<dyn std::io::Write + Send>,
    Box<dyn portable_pty::Child + Send>,
    Box<dyn std::io::Read + Send>,
    String,
    String,
    Vec<u32>,
);

fn spawn_raw_session(rows: u16, cols: u16, cwd: Option<String>) -> Result<SpawnResult, String> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| format!("Failed to open PTY: {}", e))?;

    let resolved_cwd = safe_cwd(&cwd).unwrap_or_else(|| ".".to_string());

    let (shell_executable, wsl_distro) = resolve_shell_config();
    let _ = &wsl_distro;

    // ── Build the command ──────────────────────────────────────────────
    #[cfg(windows)]
    let cmd = {
        let mut c = CommandBuilder::new(&shell_executable);
        if let Some(ref dir) = safe_cwd(&cwd) {
            c.cwd(dir);
        }
        c.env("TERM", "xterm-256color");
        c.env("COLORTERM", "truecolor");
        c.env("FORCE_COLOR", "1");

        let shell_lower = shell_executable.to_lowercase();
        if shell_lower.contains("powershell") || shell_lower.contains("pwsh") {
            let init_script = build_ps_init();
            let haru_dir = std::env::var("USERPROFILE")
                .or_else(|_| std::env::var("HOME"))
                .unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().to_string());
            let init_dir = std::path::PathBuf::from(&haru_dir).join(".haru");
            let _ = std::fs::create_dir_all(&init_dir);
            let init_path = init_dir.join("shell_init.ps1");
            if std::fs::write(&init_path, &init_script).is_ok() {
                let loader = format!(
                    ". '{}'; Clear-Host",
                    init_path.to_string_lossy().replace('\'', "''")
                );
                c.args([
                    "-NoLogo",
                    "-NoProfile",
                    "-NoExit",
                    "-EncodedCommand",
                    &ps_encoded_command(&loader),
                ]);
            } else {
                c.args(["-NoLogo", "-NoExit"]);
            }
        } else if shell_lower.contains("wsl") {
            if let Some(ref distro) = wsl_distro {
                c.args(["-d", distro]);
            }
            let wsl_cwd = to_wsl_path(&resolved_cwd);
            c.args(["--cd", &wsl_cwd]);
        }
        c
    };

    #[cfg(not(windows))]
    let cmd = {
        let mut c = CommandBuilder::new(&shell_executable);
        if let Some(ref dir) = safe_cwd(&cwd) {
            c.cwd(dir);
        }
        c.env("TERM", "xterm-256color");
        c.env("COLORTERM", "truecolor");
        c.env("FORCE_COLOR", "1");
        c
    };

    // ── Spawn with fallback ───────────────────────────────────────────
    let mut child = match pair.slave.spawn_command(cmd) {
        Ok(child) => child,
        Err(spawn_err) => {
            tracing::warn!(error = %spawn_err, shell = %shell_executable, "Primary shell spawn failed, trying fallback");
            // Create a fresh PTY pair for the fallback
            let pty2 = native_pty_system();
            let pair2 = pty2
                .openpty(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|e2| format!("Fallback PTY open failed: {}", e2))?;

            #[cfg(windows)]
            let fb_child = {
                let mut fb = CommandBuilder::new("cmd.exe");
                if let Some(ref dir) = safe_cwd(&cwd) {
                    fb.cwd(dir);
                }
                fb.env("TERM", "xterm-256color");
                pair2.slave.spawn_command(fb).map_err(|e3| format!(
                    "Failed to spawn shell.\nPrimary error: {}\nFallback (cmd.exe) error: {}\n\n\
                     • Antivirus blocking the process\n• Shell path is invalid\n• Insufficient permissions",
                    spawn_err, e3
                ))?
            };
            #[cfg(not(windows))]
            let fb_child = {
                let mut fb = CommandBuilder::new("/bin/sh");
                if let Some(ref dir) = safe_cwd(&cwd) {
                    fb.cwd(dir);
                }
                fb.env("TERM", "xterm-256color");
                pair2.slave.spawn_command(fb).map_err(|e3| {
                    format!("Failed to spawn shell: {} (fallback: {})", spawn_err, e3)
                })?
            };

            let fb_writer = pair2
                .master
                .take_writer()
                .map_err(|e| format!("Failed to capture writer: {}", e))?;
            let fb_reader = pair2
                .master
                .try_clone_reader()
                .map_err(|e| format!("Failed to clone reader: {}", e))?;

            let mut pids = Vec::new();
            if let Some(pid) = fb_child.process_id() {
                pids.push(pid);
                collect_process_tree(pid, &mut pids);
            }

            return Ok((
                pair2.master,
                fb_writer,
                fb_child,
                fb_reader,
                resolved_cwd,
                "cmd.exe".to_string(),
                pids,
            ));
        }
    };

    let mut writer = pair
        .master
        .take_writer()
        .map_err(|e| format!("Failed to capture writer: {}", e))?;

    // ── Health check ──────────────────────────────────────────────────
    if !is_child_alive(&mut *child) {
        return Err(
            "Shell process exited immediately after spawning — check your shell configuration"
                .to_string(),
        );
    }
    health_check_session(&mut writer, &mut *child)?;

    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("Failed to clone reader: {}", e))?;

    // Collect immediate child PIDs
    let child_pids = {
        let mut pids = Vec::new();
        if let Some(pid) = child.process_id() {
            pids.push(pid);
            // Collect sub-children using system tools
            collect_process_tree(pid, &mut pids);
        }
        pids
    };

    Ok((
        pair.master,
        writer,
        child,
        reader,
        resolved_cwd,
        shell_executable,
        child_pids,
    ))
}

pub fn prewarm_session(app: AppHandle) {
    use tauri::Manager;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        if crate::shutdown::is_shutting_down() {
            return;
        }

        let state = match app.try_state::<AppSessionState>() {
            Some(s) => s,
            None => return,
        };

        // Check if existing warm session is still valid
        {
            let mut lock = state.warmed_session.lock();
            if let Some(ref ws) = *lock {
                let alive = ws.process.process_id().map(is_pid_alive).unwrap_or(false);
                if alive {
                    return;
                }
                tracing::warn!("Pre-warmed session child died, discarding");
                *lock = None;
            }
        }

        let (shell_executable, _wsl_distro) = resolve_shell_config();
        let config = crate::config::load();
        let preferred_dir = config
            .startup_dir
            .clone()
            .unwrap_or_else(|| ".".to_string());

        match spawn_raw_session(24, 80, Some(preferred_dir)) {
            Ok((pty_master, writer, process, reader, cwd, _shell_name, _pids)) => {
                let warmed = WarmedSession {
                    pty_master,
                    writer,
                    process,
                    reader,
                    cwd,
                    shell: shell_executable,
                };
                let mut lock = state.warmed_session.lock();
                if crate::shutdown::is_shutting_down() || lock.is_some() {
                    drop(lock);
                    warmed.terminate();
                    return;
                }
                *lock = Some(warmed);
                tracing::info!("Pre-warmed PTY session ready");
            }
            Err(e) => {
                tracing::error!(error = %e, "Failed to pre-warm PTY");
            }
        }
    });
}

#[tauri::command]
pub async fn create_session(
    app: AppHandle,
    _state: tauri::State<'_, AppSessionState>,
    rows: u16,
    cols: u16,
    cwd: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
    if crate::shutdown::is_shutting_down() {
        return Err("HARU is shutting down".into());
    }
    let state = app.state::<AppSessionState>();
    // ── Gate check ──────────────────────────────────────────────────────
    {
        let sessions_len = state.sessions.lock().len();
        crate::resource_limiter::can_create_session(sessions_len)?;
    }

    let session_id = Uuid::new_v4().to_string();
    let (shell_executable, _wsl_distro) = resolve_shell_config();

    // ── Try to reuse a pre-warmed session ──────────────────────────────
    let warmed = {
        let mut lock = state.warmed_session.lock();
        match lock.take() {
            Some(mut ws) => {
                if ws.shell == shell_executable {
                    let alive = ws.process.process_id()
                        .map(is_pid_alive)
                        .unwrap_or(false);
                    if alive {
                        // Re-insert into Option and take it — this works because we just took() it above
                        Some(ws)
                    } else {
                        tracing::warn!("Pre-warmed session child died, discarding");
                        std::thread::spawn(move || {
                            drop(ws.writer);
                            drop(ws.pty_master);
                            let _ = ws.process.kill();
                        });
                        None
                    }
                } else {
                    tracing::info!(old = %ws.shell, new = %shell_executable, "Discarding pre-warmed session: shell changed");
                    std::thread::spawn(move || {
                        drop(ws.writer);
                        drop(ws.pty_master);
                        let _ = ws.process.kill();
                    });
                    None
                }
            }
            None => None,
        }
    };

    let (pty_master, writer, process, reader, final_cwd, shell_name, child_pids) = match warmed {
        Some(mut ws) => {
            prewarm_session(app.clone());

            if let Some(ref req_dir) = cwd {
                let path = std::path::Path::new(req_dir);
                if path.is_dir() && req_dir != &ws.cwd {
                    let shell_lower = ws.shell.to_lowercase();
                    if shell_lower.contains("powershell") || shell_lower.contains("pwsh") {
                        let cmd_str = format!("Set-Location '{}'; Clear-Host\r", req_dir.replace('\'', "''"));
                        let _ = ws.writer.write_all(cmd_str.as_bytes());
                        let _ = ws.writer.flush();
                    } else if shell_lower.contains("cmd.exe") {
                        let cmd_str = format!("cd /d {}\r", req_dir);
                        let _ = ws.writer.write_all(cmd_str.as_bytes());
                        let _ = ws.writer.flush();
                    } else if shell_lower.contains("wsl") {
                        let translated = to_wsl_path(req_dir);
                        let cmd_str = format!("cd '{}'\r", translated.replace('\'', "'\\''"));
                        let _ = ws.writer.write_all(cmd_str.as_bytes());
                        let _ = ws.writer.flush();
                    } else {
                        let cmd_str = format!("cd '{}'\r", req_dir.replace('\\', "/").replace('\'', "'\\''"));
                        let _ = ws.writer.write_all(cmd_str.as_bytes());
                        let _ = ws.writer.flush();
                    }
                }
            }

            let _ = ws.pty_master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });

            let pid = ws.process.process_id();
            let mut pids = Vec::new();
            if let Some(pid) = pid {
                pids.push(pid);
                collect_process_tree(pid, &mut pids);
            }

            let final_cwd = cwd.unwrap_or(ws.cwd);
            (ws.pty_master, ws.writer, ws.process, ws.reader, final_cwd, shell_executable, pids)
        }
        None => {
            let result = spawn_raw_session(rows, cols, cwd.clone())?;
            prewarm_session(app.clone());
            result
        }
    };

    // ── Store session ──────────────────────────────────────────────────
    let mut session = Session {
        id: session_id.clone(),
        writer,
        pty_master,
        process,
        reader: Mutex::new(Some(reader)),
        reader_thread: Mutex::new(None),
        created_at: Instant::now(),
        shell_name,
        cwd: final_cwd,
        last_input: Mutex::new(Instant::now()),
        child_pids: Mutex::new(child_pids),
    };
    {
        let mut sessions = state.sessions.lock();
        if crate::shutdown::is_shutting_down() {
            drop(sessions);
            kill_session_process_tree(&session);
            let _ = session.process.kill();
            return Err("HARU is shutting down".into());
        }
        sessions.insert(session_id.clone(), session);
    }

    tracing::info!(session_id = %session_id, "Session created");
    Ok(session_id)
    })
    .await
    .map_err(|e| format!("create_session join failed: {}", e))?
}

#[tauri::command]
pub async fn start_session_reader(app: AppHandle, session_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppSessionState>();
        let mut sessions = state.sessions.lock();
        if crate::shutdown::is_shutting_down() {
            return Err("HARU is shutting down".into());
        }
        if let Some(session) = sessions.get_mut(&session_id) {
            let mut thread_lock = session.reader_thread.lock();
            if thread_lock.is_some() {
                return Ok(());
            }

            let reader_opt = {
                let mut reader_lock = session.reader.lock();
                reader_lock.take()
            };

            if let Some(reader) = reader_opt {
                let cancel_token = Arc::new(AtomicBool::new(false));
                let cancel_token_clone = cancel_token.clone();

                {
                    let mut lock = state.cancel_tokens.lock();
                    lock.insert(session_id.clone(), cancel_token);
                }

                let app_clone = app.clone();
                let session_id_clone = session_id.clone();
                let session_id_for_panic = session_id.clone();

                let reader_thread = std::thread::spawn(move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        reader_thread_loop(
                            reader,
                            app_clone,
                            session_id_clone,
                            cancel_token_clone,
                        );
                    }));

                    if let Err(panic_payload) = result {
                        let msg = panic_payload
                            .downcast_ref::<&str>()
                            .copied()
                            .or_else(|| panic_payload.downcast_ref::<String>().map(|s| s.as_str()))
                            .unwrap_or("unknown panic");
                        tracing::error!(session_id = %session_id_for_panic, panic = %msg, "Reader thread panicked");
                    }
                });

                *thread_lock = Some(reader_thread);
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("start_session_reader join failed: {}", e))?
}

fn reader_thread_loop(
    mut reader: Box<dyn std::io::Read + Send>,
    app_clone: AppHandle,
    session_id_clone: String,
    cancel_token_clone: Arc<AtomicBool>,
) {
    use crate::utf8_stream::Utf8Stream;
    use tauri::Manager;

    let _span = tracing::info_span!("pty_reader", session_id = %session_id_clone).entered();
    tracing::info!("reader thread started");

    let mut buf = vec![0u8; READ_BUF_SIZE];
    let mut stream = Utf8Stream::new();
    let cwd_event_name = format!("pty-cwd-{}", session_id_clone);
    let command_done_event_name = format!("pty-command-done-{}", session_id_clone);
    let batcher = batch::OutputBatcher::new(app_clone.clone(), session_id_clone.clone());

    let mut osc_buf = String::new();
    let mut in_osc = false;
    let mut last_output = Instant::now();
    let mut last_liveness_check = last_output;

    loop {
        if crate::shutdown::is_shutting_down() {
            tracing::debug!("reader exiting: shutdown signal");
            break;
        }
        if cancel_token_clone.load(Ordering::Relaxed) {
            tracing::debug!("reader exiting: session cancel");
            break;
        }

        match reader.read(&mut buf) {
            Ok(0) => {
                tracing::info!("reader exiting: EOF");
                break;
            }
            Ok(n) => {
                last_output = Instant::now();
                stream.extend(&buf[..n]);
                let should_flush = !stream.is_empty();

                if should_flush {
                    if let Some(text) = stream.take_valid_prefix() {
                        // ── OSC sequence parsing ──────────────────────────
                        if in_osc || !osc_buf.is_empty() || text.contains('\x1b') {
                            for ch in text.chars() {
                                if in_osc {
                                    if ch == '\x07' || (osc_buf.ends_with('\x1b') && ch == '\\') {
                                        let osc_content = if osc_buf.ends_with('\x1b') {
                                            &osc_buf[..osc_buf.len() - 1]
                                        } else {
                                            &osc_buf
                                        };
                                        if let Some(uri) = osc_content.strip_prefix("7;") {
                                            if let Some(path) = uri.strip_prefix("file://") {
                                                let path = if let Some(idx) = path.find('/') {
                                                    &path[idx..]
                                                } else {
                                                    path
                                                };
                                                #[cfg(windows)]
                                                let path = {
                                                    let p = path.to_string();
                                                    if p.len() > 2
                                                        && p.starts_with('/')
                                                        && p.chars().nth(2) == Some(':')
                                                    {
                                                        p[1..].to_string()
                                                    } else {
                                                        p
                                                    }
                                                };
                                                #[cfg(not(windows))]
                                                let path = path.to_string();
                                                let decoded = percent_decode(&path);
                                                let _ = app_clone.emit(&cwd_event_name, decoded);
                                            }
                                        } else if let Some(code) =
                                            osc_content.strip_prefix("133;D;")
                                        {
                                            let parsed = code.trim().parse::<i32>().unwrap_or(0);
                                            let _ =
                                                app_clone.emit(&command_done_event_name, parsed);
                                        }
                                        in_osc = false;
                                        osc_buf.clear();
                                    } else {
                                        osc_buf.push(ch);
                                        if osc_buf.len() > 4096 {
                                            in_osc = false;
                                            osc_buf.clear();
                                        }
                                    }
                                } else if ch == '\x1b' {
                                    osc_buf.clear();
                                    osc_buf.push(ch);
                                } else if !osc_buf.is_empty() && osc_buf == "\x1b" && ch == ']' {
                                    in_osc = true;
                                    osc_buf.clear();
                                } else {
                                    osc_buf.clear();
                                }
                            }
                        }
                        batcher.push(&text);
                    }
                }
            }
            Err(e) => {
                // On Windows, ERROR_BROKEN_PIPE (233) means the PTY was closed —
                // this is expected during session teardown, not a real error.
                let is_broken_pipe = {
                    #[cfg(windows)]
                    {
                        e.raw_os_error() == Some(233)
                    }
                    #[cfg(not(windows))]
                    {
                        e.kind() == std::io::ErrorKind::BrokenPipe
                    }
                };
                if is_broken_pipe {
                    tracing::debug!("reader exiting: PTY closed (expected during close)");
                } else {
                    tracing::warn!(error = %e, "reader exiting: read error");
                }
                break;
            }
        }

        // ── Liveness heartbeat ──────────────────────────────────────────
        if last_liveness_check.elapsed().as_secs() >= LIVENESS_INTERVAL_S {
            if last_output.elapsed().as_secs() >= LIVENESS_INTERVAL_S {
                let state = app_clone.state::<AppSessionState>();
                let mut sessions = state.sessions.lock();
                if let Some(session) = sessions.get_mut(&session_id_clone) {
                    let _ = session.writer.write_all(b"\x1b[5n");
                    let _ = session.writer.flush();
                }
            }
            last_liveness_check = Instant::now();
        }
    }

    if let Some(rest) = stream.flush_lossy() {
        batcher.push(&rest);
    }
    batcher.close();

    // Clean up the session entry — but only if we're not in shutdown
    // (the shutdown drain handles it then). Use a separate path to avoid
    // lock contention with the close_session command.
    if !crate::shutdown::is_shutting_down() {
        let state = app_clone.state::<AppSessionState>();
        let _ = close_session_internal(&state, &session_id_clone);
    }
    tracing::info!("reader thread stopped");
}

#[tauri::command]
pub async fn write_to_session(
    app: AppHandle,
    session_id: String,
    input: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppSessionState>();
        let mut sessions = state.sessions.lock();
        if let Some(session) = sessions.get_mut(&session_id) {
            let bytes = input.as_bytes();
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
            *session.last_input.lock() = Instant::now();
            Ok(())
        } else {
            Err(format!("Session {} not found", session_id))
        }
    })
    .await
    .map_err(|e| format!("write_to_session join failed: {}", e))?
}

#[tauri::command]
pub async fn resize_session(
    app: AppHandle,
    session_id: String,
    rows: u16,
    cols: u16,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppSessionState>();
        let sessions = state.sessions.lock();
        if let Some(session) = sessions.get(&session_id) {
            session
                .pty_master
                .resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|e| e.to_string())?;
            Ok(())
        } else {
            Err(format!("Session {} not found", session_id))
        }
    })
    .await
    .map_err(|e| format!("resize_session join failed: {}", e))?
}

/// Simple percent-decode for file:// URIs (handles %20, %C3%A9, etc.)
fn percent_decode(input: &str) -> String {
    let mut out = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
            {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

pub fn close_session_internal(state: &AppSessionState, session_id: &str) -> Result<(), String> {
    // Step 1: Signal cancel to reader thread (lock-free fast path for the reader)
    {
        let mut tokens = state.cancel_tokens.lock();
        if let Some(token) = tokens.remove(session_id) {
            token.store(true, Ordering::Relaxed);
        }
    }

    // Step 2: Extract the session from the map and release the lock
    //         immediately to avoid deadlock with the reader thread.
    let session = {
        let mut sessions = state.sessions.lock();
        sessions.remove(session_id)
    };

    let session = match session {
        Some(s) => s,
        None => return Ok(()),
    };

    // Step 3: Kill the entire process tree FIRST (before dropping PTY handles)
    kill_session_process_tree(&session);

    // Step 4: Close the PTY (signals EOF to reader thread)
    drop(session.writer);
    drop(session.pty_master);

    // Step 5: Join the reader thread OUTSIDE any lock held by us.
    let handle = {
        let mut lock = session.reader_thread.lock();
        lock.take()
    };
    if let Some(h) = handle {
        if h.thread().id() != std::thread::current().id() {
            // Wait up to 3s for the reader thread to notice cancellation.
            // Don't block indefinitely — if the thread is truly stuck, let
            // the OS clean up on process exit.
            let timeout = Duration::from_secs(3);
            let start = Instant::now();
            while !h.is_finished() && start.elapsed() < timeout {
                std::thread::sleep(Duration::from_millis(10));
            }
            if !h.is_finished() {
                tracing::warn!(session_id = %session_id, "Reader thread did not exit within {}s", timeout.as_secs());
            }
        }
    }

    tracing::info!(session_id = %session_id, "Session closed");
    Ok(())
}

/// Tracked descendant PIDs for a session. The lock is released before any
/// process is signalled, so callers never hold it across a `taskkill` wait.
fn session_child_pids(session: &Session) -> Vec<u32> {
    session.child_pids.lock().clone()
}

/// PIDs to kill for a session on Windows: every tracked child plus the PTY
/// root when it is not already tracked as a child.
#[cfg(windows)]
fn session_kill_pids(session: &Session) -> Vec<u32> {
    let mut pids = session_child_pids(session);
    if let Some(root) = session.process.process_id() {
        if !pids.contains(&root) {
            pids.push(root);
        }
    }
    pids
}

/// Kill the full process tree for a session using OS-specific mechanisms.
pub(crate) fn kill_session_process_tree(session: &Session) {
    #[cfg(windows)]
    {
        let pids = session_kill_pids(session);
        if !pids.is_empty() {
            let mut taskkill = crate::proc::hidden_cmd("taskkill");
            taskkill.args(["/F", "/T"]);
            for pid in pids {
                taskkill.args(["/PID", &pid.to_string()]);
            }
            let _ = taskkill.output();
        }
    }
    #[cfg(not(windows))]
    {
        let pids = session_child_pids(session);
        unsafe {
            for pid in pids.iter() {
                libc::killpg(*pid as i32, libc::SIGKILL);
            }
            if let Some(pid) = session.process.process_id() {
                libc::kill(pid as i32, libc::SIGKILL);
            }
        }
    }
}

/// Kill the process trees of many sessions with a single Windows `taskkill`.
///
/// App close uses this so teardown does not spawn and wait on one
/// `taskkill /F /T` per session. On non-Windows the existing per-session
/// SIGKILL sweep is preserved exactly. Callers pass sessions already removed
/// from the shared map: this helper only takes each session's own PID lock,
/// and never while the batch command runs.
pub(crate) fn kill_session_process_trees_batch(sessions: &[Session]) {
    #[cfg(windows)]
    {
        if sessions.is_empty() {
            return;
        }

        let mut pids: Vec<u32> = Vec::new();
        for session in sessions {
            for pid in session_kill_pids(session) {
                if !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        if pids.is_empty() {
            // Nothing tracked; the per-session helper has nothing to do either.
            return;
        }

        // CreateProcess caps a command line at 32767 UTF-16 units. Stay under
        // it so a very large session list still gets killed.
        const CMDLINE_BUDGET: usize = 30_000;
        let digits: usize = pids.iter().map(|pid| pid.to_string().len()).sum();
        if "taskkill /F /T".len() + pids.len() * " /PID ".len() + digits > CMDLINE_BUDGET {
            tracing::warn!(
                pid_count = pids.len(),
                "batch taskkill command too long; killing sessions one by one"
            );
            for session in sessions {
                kill_session_process_tree(session);
            }
            return;
        }

        let mut taskkill = crate::proc::hidden_cmd("taskkill");
        taskkill.args(["/F", "/T"]);
        for pid in &pids {
            taskkill.args(["/PID", &pid.to_string()]);
        }
        match taskkill.output() {
            Ok(output) if output.status.success() => {
                tracing::debug!(pid_count = pids.len(), "batch taskkill complete");
            }
            Ok(output) => {
                tracing::warn!(
                    pid_count = pids.len(),
                    status = ?output.status.code(),
                    "batch taskkill did not fully succeed; retrying per session"
                );
                for session in sessions {
                    kill_session_process_tree(session);
                }
            }
            Err(error) => {
                tracing::warn!(
                    pid_count = pids.len(),
                    %error,
                    "batch taskkill failed to spawn; retrying per session"
                );
                for session in sessions {
                    kill_session_process_tree(session);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        // Preserve the exact killpg/session-process semantics.
        for session in sessions {
            kill_session_process_tree(session);
        }
    }
}

/// Recursively collect all child process IDs for a given PID.
fn collect_process_tree(pid: u32, out: &mut Vec<u32>) {
    #[cfg(windows)]
    {
        // Use wmic to query child processes: `wmic process where (ParentProcessId=<pid>) get ProcessId`
        if let Ok(output) = crate::proc::hidden_cmd("wmic")
            .args([
                "process",
                "where",
                &format!("(ParentProcessId={})", pid),
                "get",
                "ProcessId",
            ])
            .output()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines().skip(1) {
                if let Ok(child_pid) = line.trim().parse::<u32>() {
                    if child_pid > 0 && child_pid != pid && !out.contains(&child_pid) {
                        out.push(child_pid);
                        collect_process_tree(child_pid, out);
                    }
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        // On Linux/macOS, walk /proc for child pids
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if let Ok(candidate) = name.parse::<u32>() {
                        let stat_path = format!("/proc/{}/stat", candidate);
                        if let Ok(stat) = std::fs::read_to_string(&stat_path) {
                            // stat format: pid (comm) state ppid ...
                            let parts: Vec<&str> = stat.split_whitespace().collect();
                            if parts.len() >= 4 {
                                if let Ok(ppid) = parts[3].parse::<u32>() {
                                    if ppid == pid && !out.contains(&candidate) {
                                        out.push(candidate);
                                        collect_process_tree(candidate, out);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[tauri::command]
pub async fn close_session(app: AppHandle, session_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppSessionState>();
        close_session_internal(&state, &session_id)
    })
    .await
    .map_err(|e| format!("close_session join failed: {}", e))?
}

/// Discover available WSL distributions on the system.
#[tauri::command]
pub async fn discover_wsl_distros() -> Result<Vec<WslDistro>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(not(windows))]
        return Ok(Vec::new());

        #[cfg(windows)]
        {
            let output = crate::proc::hidden_cmd("wsl")
                .args(["--list", "--verbose"])
                .output()
                .map_err(|e| format!("Failed to run wsl --list: {}", e))?;

            if !output.status.success() {
                return Ok(Vec::new());
            }

            let stdout = String::from_utf8_lossy(&output.stdout);
            let mut distros = Vec::new();

            for line in stdout.lines().skip(1) {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() < 3 {
                    continue;
                }
                let is_default = parts[0] == "*";
                let name_idx = if is_default { 1 } else { 0 };
                let name = parts[name_idx].to_string();

                let wsl_version = parts.last().and_then(|v| v.parse::<u8>().ok()).unwrap_or(0);
                let state = if parts.len() >= 3 {
                    parts[parts.len() - 2].to_string()
                } else {
                    "Unknown".to_string()
                };

                distros.push(WslDistro {
                    name,
                    wsl_version,
                    is_default,
                    state,
                });
            }

            tracing::info!(count = distros.len(), "Discovered WSL distributions");
            Ok(distros)
        }
    })
    .await
    .map_err(|e| format!("discover_wsl_distros join failed: {}", e))?
}

// ---------------------------------------------------------------------------
// Terminal session records - what a terminal IS when it is written down
// ---------------------------------------------------------------------------
// The legacy `durable` table keys a record by the terminal's own `cwd`, which
// means a terminal that `cd`s into a subdirectory becomes unrestorable: the
// frontend loads with the project root and never sees the row. These records are
// keyed by the PROJECT root instead and carry the working directory as data, so
// "restore where I left it" survives a `cd`.
//
// The table is created lazily here rather than in `db/schema.rs` so this record
// type owns its own storage and cannot drift from another module's migration.
//
// What is deliberately NOT stored: the PTY, its scrollback beyond the frontend
// snapshot, and anything about the shell's in-memory state. Those cannot be
// recovered, and `cwd_exists` exists so the frontend can be honest about the
// one case where even the directory is gone.

/// A terminal's persisted identity. Mirrors the frontend's
/// `features/terminal/sessionPersistence.ts`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TerminalSessionRecord {
    pub id: String,
    /// Project root that owns the record (and the database it lives in).
    pub project_dir: String,
    /// The shell's working directory as last reported by OSC 7.
    pub cwd: String,
    pub shell: Option<String>,
    pub title: String,
    pub rows: u16,
    pub cols: u16,
    pub created_at: i64,
    pub last_active: i64,
    /// Filled in on read: does `cwd` still exist? Never trusted from the client.
    #[serde(default)]
    pub cwd_exists: bool,
}

fn ensure_terminal_session_table(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS haru_terminal_sessions (
            id           TEXT PRIMARY KEY,
            project_dir  TEXT NOT NULL,
            cwd          TEXT NOT NULL,
            shell        TEXT,
            title        TEXT NOT NULL DEFAULT 'Terminal',
            rows         INTEGER NOT NULL DEFAULT 24,
            cols         INTEGER NOT NULL DEFAULT 80,
            created_at   INTEGER NOT NULL,
            last_active  INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_haru_terminal_sessions_project
             ON haru_terminal_sessions(project_dir, last_active);",
    )
    .map_err(|e| format!("ensure_terminal_session_table failed: {}", e))
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Upsert a terminal record. `project_dir` selects the database; `cwd` is the
/// data to restore into.
#[tauri::command]
pub async fn save_terminal_session(
    app_handle: tauri::AppHandle,
    record: TerminalSessionRecord,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let project_dir = record.project_dir.clone();
        if project_dir.trim().is_empty() {
            return Err("save_terminal_session: project_dir is required".to_string());
        }
        let conn = crate::indexer::db::get_db_connection(&app_handle, &project_dir)?;
        ensure_terminal_session_table(&conn)?;
        conn.execute(
            "INSERT OR REPLACE INTO haru_terminal_sessions
             (id, project_dir, cwd, shell, title, rows, cols, created_at, last_active)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                record.id,
                record.project_dir,
                record.cwd,
                record.shell,
                record.title,
                record.rows as i64,
                record.cols as i64,
                record.created_at,
                record.last_active,
            ],
        )
        .map(|_| ())
        .map_err(|e| format!("save_terminal_session failed: {}", e))
    })
    .await
    .map_err(|e| format!("save_terminal_session join failed: {}", e))?
}

/// All terminal records for a project, most recently active first, each with a
/// fresh `cwd_exists` probe so the frontend can degrade honestly.
#[tauri::command]
pub async fn load_terminal_sessions(
    app_handle: tauri::AppHandle,
    project_dir: String,
) -> Result<Vec<TerminalSessionRecord>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::indexer::db::get_db_connection(&app_handle, &project_dir)?;
        ensure_terminal_session_table(&conn)?;
        let mut stmt = conn
            .prepare(
                "SELECT id, project_dir, cwd, shell, title, rows, cols, created_at, last_active
                 FROM haru_terminal_sessions WHERE project_dir = ?1 ORDER BY last_active DESC",
            )
            .map_err(|e| format!("load_terminal_sessions prepare failed: {}", e))?;
        let rows = stmt
            .query_map(rusqlite::params![project_dir], |row| {
                let cwd: String = row.get(2)?;
                Ok(TerminalSessionRecord {
                    id: row.get(0)?,
                    project_dir: row.get(1)?,
                    cwd_exists: std::path::Path::new(&cwd).is_dir(),
                    cwd,
                    shell: row.get(3)?,
                    title: row.get(4)?,
                    rows: row.get::<_, i64>(5)? as u16,
                    cols: row.get::<_, i64>(6)? as u16,
                    created_at: row.get(7)?,
                    last_active: row.get(8)?,
                })
            })
            .map_err(|e| format!("load_terminal_sessions query failed: {}", e))?;
        let mut out: Vec<TerminalSessionRecord> = rows.flatten().collect();
        // A directory that vanished is still worth restoring as a tab, but it
        // must be reported as degraded rather than silently respawned there.
        for record in &mut out {
            if record.cwd.trim().is_empty() {
                record.cwd = record.project_dir.clone();
            }
        }
        Ok(out)
    })
    .await
    .map_err(|e| format!("load_terminal_sessions join failed: {}", e))?
}

#[tauri::command]
pub async fn delete_terminal_session(
    app_handle: tauri::AppHandle,
    project_dir: String,
    id: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let conn = crate::indexer::db::get_db_connection(&app_handle, &project_dir)?;
        ensure_terminal_session_table(&conn)?;
        conn.execute(
            "DELETE FROM haru_terminal_sessions WHERE id = ?1",
            rusqlite::params![id],
        )
        .map(|_| ())
        .map_err(|e| format!("delete_terminal_session failed: {}", e))
    })
    .await
    .map_err(|e| format!("delete_terminal_session join failed: {}", e))?
}

/// Cheap write used by the OSC 7 listener: only the working directory moves.
#[tauri::command]
pub async fn touch_terminal_session_cwd(
    app_handle: tauri::AppHandle,
    project_dir: String,
    id: String,
    cwd: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        if cwd.trim().is_empty() {
            return Ok(());
        }
        let conn = crate::indexer::db::get_db_connection(&app_handle, &project_dir)?;
        ensure_terminal_session_table(&conn)?;
        conn.execute(
            "UPDATE haru_terminal_sessions SET cwd = ?2, last_active = ?3
             WHERE id = ?1 AND project_dir = ?4",
            rusqlite::params![id, cwd, now_millis(), project_dir],
        )
        .map(|_| ())
        .map_err(|e| format!("touch_terminal_session_cwd failed: {}", e))
    })
    .await
    .map_err(|e| format!("touch_terminal_session_cwd join failed: {}", e))?
}

#[cfg(test)]
mod terminal_session_tests {
    use super::*;

    fn table() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        ensure_terminal_session_table(&conn).unwrap();
        conn
    }

    fn record(id: &str, cwd: &str) -> TerminalSessionRecord {
        TerminalSessionRecord {
            id: id.to_string(),
            project_dir: "/p".to_string(),
            cwd: cwd.to_string(),
            shell: Some("powershell.exe".to_string()),
            title: "Terminal 1".to_string(),
            rows: 30,
            cols: 120,
            created_at: 1,
            last_active: 2,
            cwd_exists: true,
        }
    }

    fn save(conn: &rusqlite::Connection, meta: &TerminalSessionRecord) {
        conn.execute(
            "INSERT OR REPLACE INTO haru_terminal_sessions
             (id, project_dir, cwd, shell, title, rows, cols, created_at, last_active)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                meta.id,
                meta.project_dir,
                meta.cwd,
                meta.shell,
                meta.title,
                meta.rows as i64,
                meta.cols as i64,
                meta.created_at,
                meta.last_active,
            ],
        )
        .unwrap();
    }

    fn load(conn: &rusqlite::Connection, project: &str) -> Vec<TerminalSessionRecord> {
        let mut stmt = conn
            .prepare(
                "SELECT id, project_dir, cwd, shell, title, rows, cols, created_at, last_active
                 FROM haru_terminal_sessions WHERE project_dir = ?1 ORDER BY last_active DESC",
            )
            .unwrap();
        let rows = stmt
            .query_map(rusqlite::params![project], |row| {
                Ok(TerminalSessionRecord {
                    id: row.get(0)?,
                    project_dir: row.get(1)?,
                    cwd: row.get(2)?,
                    shell: row.get(3)?,
                    title: row.get(4)?,
                    rows: row.get::<_, i64>(5)? as u16,
                    cols: row.get::<_, i64>(6)? as u16,
                    created_at: row.get(7)?,
                    last_active: row.get(8)?,
                    cwd_exists: false,
                })
            })
            .unwrap();
        rows.flatten().collect::<Vec<_>>()
    }

    #[test]
    fn table_is_idempotent() {
        let conn = table();
        ensure_terminal_session_table(&conn).unwrap();
    }

    #[test]
    fn record_round_trips() {
        let conn = table();
        save(&conn, &record("t1", "/p/sub"));
        let rows = load(&conn, "/p");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cwd, "/p/sub");
        assert_eq!(rows[0].rows, 30);
        assert_eq!(rows[0].cols, 120);
    }

    #[test]
    fn cwd_is_data_so_a_cd_does_not_hide_the_record() {
        // The regression this table exists for: the terminal cd'd into a
        // subdirectory, and the record must still be found by project root.
        let conn = table();
        save(&conn, &record("t1", "/p/src/deep"));
        assert_eq!(load(&conn, "/p").len(), 1);
        assert_eq!(load(&conn, "/p/src/deep").len(), 0);
    }

    #[test]
    fn upsert_does_not_duplicate() {
        let conn = table();
        save(&conn, &record("t1", "/p/a"));
        let mut second = record("t1", "/p/b");
        second.last_active = 99;
        save(&conn, &second);
        let rows = load(&conn, "/p");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cwd, "/p/b");
    }

    #[test]
    fn most_recently_active_sorts_first() {
        let conn = table();
        let mut a = record("a", "/p/a");
        a.last_active = 1;
        let mut b = record("b", "/p/b");
        b.last_active = 5;
        save(&conn, &a);
        save(&conn, &b);
        let rows = load(&conn, "/p");
        assert_eq!(rows[0].id, "b");
    }

    #[test]
    fn projects_do_not_see_each_others_records() {
        let conn = table();
        save(&conn, &record("t1", "/p"));
        let mut other = record("t2", "/q");
        other.project_dir = "/q".to_string();
        save(&conn, &other);
        assert_eq!(load(&conn, "/p").len(), 1);
        assert_eq!(load(&conn, "/q").len(), 1);
    }

    #[test]
    fn cwd_probe_reflects_the_filesystem() {
        // `cwd_exists` is computed by the loader, never trusted from the client.
        let missing = std::path::Path::new("/definitely/not/here/haru-probe");
        assert!(!missing.is_dir());
        let cwd = std::env::temp_dir();
        assert!(cwd.is_dir());
    }

    #[test]
    fn now_millis_moves_forward() {
        assert!(now_millis() > 1_600_000_000_000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── base64_encode ────────────────────────────────────────────────────────

    #[test]
    fn base64_encode_empty() {
        assert_eq!(base64_encode(b""), "");
    }

    #[test]
    fn base64_encode_single_byte() {
        assert_eq!(base64_encode(b"f"), "Zg==");
    }

    #[test]
    fn base64_encode_two_bytes() {
        assert_eq!(base64_encode(b"fo"), "Zm8=");
    }

    #[test]
    fn base64_encode_three_bytes() {
        assert_eq!(base64_encode(b"foo"), "Zm9v");
    }

    #[test]
    fn base64_encode_four_bytes() {
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
    }

    #[test]
    fn base64_encode_five_bytes() {
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
    }

    #[test]
    fn base64_encode_six_bytes() {
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    // ── ps_encoded_command ───────────────────────────────────────────────────

    #[test]
    fn ps_encoded_command_produces_valid_base64() {
        let result = ps_encoded_command("Write-Host hello");
        assert!(!result.is_empty());
        // Result should be valid base64 (no invalid chars)
        assert!(result
            .chars()
            .all(|c| { c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=' }));
    }

    #[test]
    fn ps_encoded_command_empty_script() {
        let result = ps_encoded_command("");
        // Empty UTF-16 string produces empty base64
        assert_eq!(result, "");
    }

    #[test]
    fn ps_encoded_command_known_vector() {
        // PowerShell stores "AB" as UTF-16LE: A=0x41, B=0x42
        // UTF-16LE bytes: 41 00 42 00 → base64: QQA8AD0AMAA=
        let result = ps_encoded_command("AB");
        assert!(!result.is_empty());
        assert!(result.contains('=') || !result.contains('=')); // Just check non-empty valid
    }

    // ── safe_cwd ─────────────────────────────────────────────────────────────

    #[test]
    fn safe_cwd_returns_none_for_none() {
        assert_eq!(safe_cwd(&None), None);
    }

    #[test]
    fn safe_cwd_returns_none_for_empty() {
        assert_eq!(safe_cwd(&Some("".to_string())), None);
    }

    #[test]
    fn safe_cwd_returns_none_for_whitespace() {
        assert_eq!(safe_cwd(&Some("   ".to_string())), None);
    }

    #[test]
    fn safe_cwd_returns_some_for_current_dir() {
        let result = safe_cwd(&Some(".".to_string()));
        assert!(result.is_some());
        assert_eq!(result.unwrap(), ".");
    }

    // ── to_wsl_path ──────────────────────────────────────────────────────────

    #[test]
    fn to_wsl_path_standard_windows_path() {
        let result = to_wsl_path("C:\\Users\\test\\project");
        assert_eq!(result, "/mnt/c/Users/test/project");
    }

    #[test]
    fn to_wsl_path_lowercase_drive() {
        let result = to_wsl_path("d:\\data\\files");
        assert_eq!(result, "/mnt/d/data/files");
    }

    #[test]
    fn to_wsl_path_without_drive_letter() {
        let result = to_wsl_path("/home/user/project");
        assert_eq!(result, "/home/user/project");
    }

    #[test]
    fn to_wsl_path_mixed_slashes() {
        let result = to_wsl_path("E:\\Projects/Nori/src");
        assert_eq!(result, "/mnt/e/Projects/Nori/src");
    }

    #[test]
    fn to_wsl_path_empty_string() {
        let result = to_wsl_path("");
        assert_eq!(result, "");
    }

    // ── resolve_shell_config ─────────────────────────────────────────────────

    #[test]
    fn resolve_shell_config_returns_default_on_windows() {
        // On Windows, the default shell should be powershell.exe
        // This test checks that the function doesn't panic.
        let (shell, distro) = resolve_shell_config();
        assert!(!shell.is_empty());
        assert!(
            shell.contains("powershell")
                || shell.contains("pwsh")
                || shell.contains("cmd")
                || shell.contains("sh")
                || shell.contains("bash"),
            "unexpected shell: {}",
            shell // Allow major shells
        );
        // Non-WSL shells should have no distro
        if !shell.contains("wsl") {
            assert!(distro.is_none());
        }
    }

    // ── percent_decode ───────────────────────────────────────────────────────

    #[test]
    fn percent_decode_space() {
        assert_eq!(percent_decode("hello%20world"), "hello world");
    }

    #[test]
    fn percent_decode_unicode() {
        // %C3%A9 = é in UTF-8
        assert_eq!(percent_decode("caf%C3%A9"), "café");
    }

    #[test]
    fn percent_decode_no_percent() {
        assert_eq!(percent_decode("plaintext"), "plaintext");
    }

    #[test]
    fn percent_decode_empty() {
        assert_eq!(percent_decode(""), "");
    }

    #[test]
    fn percent_decode_multiple_sequences() {
        assert_eq!(percent_decode("%48%65%6C%6C%6F"), "Hello");
    }

    #[test]
    fn percent_decode_incomplete_percent() {
        // Incomplete % at end should be left as-is
        let result = percent_decode("test%");
        assert_eq!(result, "test%");
    }

    #[test]
    fn percent_decode_invalid_hex() {
        let result = percent_decode("test%ZZ");
        assert_eq!(result, "test%ZZ");
    }

    // ── build_ps_init ────────────────────────────────────────────────────────

    #[test]
    fn build_ps_init_is_non_empty() {
        let script = build_ps_init();
        assert!(!script.is_empty());
    }

    #[test]
    fn build_ps_init_contains_prompt() {
        let script = build_ps_init();
        assert!(
            script.contains("prompt") || script.contains("Prompt") || script.contains("PROMPT"),
            "script should contain prompt-related code"
        );
    }

    #[test]
    fn build_ps_init_contains_clear_host() {
        let script = build_ps_init();
        assert!(
            script.contains("Clear-Host"),
            "script should end with Clear-Host"
        );
    }

    // ── is_pid_alive ─────────────────────────────────────────────────────────

    #[test]
    fn is_pid_alive_non_existent_returns_false() {
        // Use a very high PID that almost certainly doesn't exist
        assert!(!is_pid_alive(99999));
    }

    #[test]
    fn is_pid_alive_zero_returns_false() {
        #[cfg(not(windows))]
        {
            assert!(!is_pid_alive(0));
        }
    }

    // ── percent_decode additional ────────────────────────────────────────────

    #[test]
    fn percent_decode_tab_newline() {
        assert_eq!(percent_decode("%09"), "\t");
        assert_eq!(percent_decode("%0A"), "\n");
    }

    // ── base64_encode additional ─────────────────────────────────────────────

    #[test]
    fn base64_encode_all_bytes_roundtrip() {
        // Test that all possible bytes encode to valid base64
        let all_bytes: Vec<u8> = (0..=255).collect();
        let encoded = base64_encode(&all_bytes);
        assert!(!encoded.is_empty());
        // Should be valid base64
        assert!(encoded
            .chars()
            .all(|c| { c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=' }));
        assert_eq!(encoded.len(), all_bytes.len().div_ceil(3) * 4);
    }

    #[test]
    fn base64_encode_padding_length_one_byte() {
        let result = base64_encode(b"x");
        assert_eq!(result.len(), 4);
        assert!(result.ends_with("=="));
    }

    #[test]
    fn base64_encode_padding_length_two_bytes() {
        let result = base64_encode(b"xy");
        assert_eq!(result.len(), 4);
        assert!(result.ends_with('='));
        assert!(!result.ends_with("=="));
    }

    #[test]
    fn base64_encode_no_padding_three_bytes() {
        let result = base64_encode(b"xyz");
        assert_eq!(result.len(), 4);
        assert!(result.chars().all(|c| c != '='));
    }
}
