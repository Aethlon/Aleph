pub mod tauri_adapter;
pub mod types;

use crate::utf8_stream::Utf8Stream;
use parking_lot::Mutex;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};
use uuid::Uuid;

const READ_BUF_SIZE: usize = 64 * 1024;
/// Matches the xterm frontend default (10K) - see TerminalInstance scrollback.
const SCROLLBACK_DEFAULT: usize = 10000;
/// Cap on a single OSC payload. A prompt that opens an OSC and never closes it
/// would otherwise grow the buffer without bound.
const MAX_OSC_PAYLOAD: usize = 4096;

/// A decoded OSC sequence the reader cares about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OscEvent {
    /// OSC 7 - the shell reported its working directory.
    Cwd(String),
    /// OSC 133 D - the last foreground command finished with this exit code.
    CommandDone(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OscState {
    Ground,
    /// Saw ESC; only `]` continues into an OSC, anything else aborts it.
    Escape,
    Osc,
    /// Saw ESC inside a payload; a following `\` is the ST terminator.
    OscEscape,
}

/// Incremental OSC parser for the PTY output stream.
///
/// OSC sequences routinely straddle two `read()` calls, so this is a small
/// state machine fed with every decoded chunk rather than a per-chunk match.
pub struct OscScanner {
    state: OscState,
    payload: String,
    /// Set once the payload overflows: the rest of that sequence is dropped.
    truncated: bool,
}

impl Default for OscScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl OscScanner {
    pub fn new() -> Self {
        Self {
            state: OscState::Ground,
            payload: String::new(),
            truncated: false,
        }
    }

    /// Feed one chunk of decoded output; returns every OSC event it completed.
    pub fn feed(&mut self, text: &str) -> Vec<OscEvent> {
        // The overwhelming majority of reads carry no ESC at all.
        if self.state == OscState::Ground && !text.contains('\x1b') {
            return Vec::new();
        }
        let mut events = Vec::new();
        for ch in text.chars() {
            match self.state {
                OscState::Ground => {
                    if ch == '\x1b' {
                        self.state = OscState::Escape;
                    }
                }
                OscState::Escape => {
                    if ch == ']' {
                        self.state = OscState::Osc;
                        self.payload.clear();
                        self.truncated = false;
                    } else {
                        self.state = OscState::Ground;
                    }
                }
                OscState::Osc => match ch {
                    '\x07' => {
                        self.state = OscState::Ground;
                        self.complete(&mut events);
                    }
                    '\x1b' => self.state = OscState::OscEscape,
                    _ => self.push(ch),
                },
                OscState::OscEscape => match ch {
                    '\\' => {
                        self.state = OscState::Ground;
                        self.complete(&mut events);
                    }
                    // Back-to-back ESCs: the newest one may still be a ST.
                    '\x1b' => {}
                    _ => {
                        self.push('\x1b');
                        self.push(ch);
                        self.state = OscState::Osc;
                    }
                },
            }
        }
        events
    }

    fn push(&mut self, ch: char) {
        if self.truncated {
            return;
        }
        if self.payload.len() >= MAX_OSC_PAYLOAD {
            self.payload.clear();
            self.truncated = true;
            return;
        }
        self.payload.push(ch);
    }

    fn complete(&mut self, events: &mut Vec<OscEvent>) {
        if self.truncated {
            self.truncated = false;
            self.payload.clear();
            return;
        }
        if let Some(event) = parse_osc_payload(&self.payload) {
            events.push(event);
        }
        self.payload.clear();
    }
}

/// Hand completed OSC sequences to the session's cwd callback. Only OSC 7
/// changes the badge; the 133 events are decoded for completeness.
fn dispatch_osc<G>(events: Vec<OscEvent>, session_id: &str, on_cwd: &mut G)
where
    G: FnMut(&str, &str),
{
    for event in events {
        if let OscEvent::Cwd(cwd) = event {
            on_cwd(session_id, &cwd);
        }
    }
}

fn parse_osc_payload(payload: &str) -> Option<OscEvent> {
    if let Some(rest) = payload.strip_prefix("7;") {
        let uri = rest.split(';').next().unwrap_or("");
        return osc7_uri_to_path(uri).map(OscEvent::Cwd);
    }
    if let Some(rest) = payload.strip_prefix("133;D;") {
        return rest.trim().parse::<i32>().ok().map(OscEvent::CommandDone);
    }
    None
}

/// `file://host/path` ? `/path`, dropping the authority component and the
/// leading slash Windows adds before a drive letter (`file://h/C:/x` ? `C:/x`).
fn osc7_uri_to_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    // No slash means the whole remainder was the authority - no path to report.
    let path = rest.find('/').map(|idx| &rest[idx..])?;
    #[cfg(windows)]
    let path = if path.len() > 2 && path.starts_with('/') && path.as_bytes().get(2) == Some(&b':') {
        &path[1..]
    } else {
        path
    };
    let decoded = percent_decode(path);
    if decoded.is_empty() {
        None
    } else {
        Some(decoded)
    }
}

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

/// `KEY=VALUE` strings from the frontend into env overrides. Entries without a
/// `=` or with an empty key are dropped rather than poisoning the child env.
/// Split a shell selection into `(program, args)`.
///
/// The picker stores `"wsl.exe -d Ubuntu"` and `"powershell.exe"` as the same
/// kind of string, so the spawn site has to know the difference. A path that
/// already exists is kept whole — that is how an unquoted
/// `C:\Program Files\PowerShell\7\pwsh.exe` survives — otherwise whitespace,
/// single quotes and double quotes are honoured.
fn split_shell_command(raw: &str) -> (String, Vec<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (trimmed.to_string(), Vec::new());
    }
    if std::path::Path::new(trimmed).is_file() {
        return (trimmed.to_string(), Vec::new());
    }
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in trimmed.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => current.push(ch),
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        parts.push(current);
    }
    if parts.is_empty() {
        (trimmed.to_string(), Vec::new())
    } else {
        let program = parts.remove(0);
        (program, parts)
    }
}

fn parse_env_pairs(pairs: &[String]) -> Vec<(String, String)> {
    pairs
        .iter()
        .filter_map(|raw| {
            let (key, value) = raw.split_once('=')?;
            let key = key.trim();
            if key.is_empty() {
                return None;
            }
            Some((key.to_string(), value.to_string()))
        })
        .collect()
}

pub struct TerminalSession {
    pub id: String,
    pub writer: Mutex<Box<dyn Write + Send>>,
    pub pty_master: Mutex<Box<dyn MasterPty + Send>>,
    pub child: Mutex<Box<dyn portable_pty::Child + Send>>,
    pub scrollback: Arc<Mutex<ScrollbackBuffer>>,
    pub rows: u16,
    pub cols: u16,
    pub is_alive: Arc<AtomicBool>,
    pub created_at: Instant,
    pub shell: String,
    pub cwd: String,
}

pub struct ScrollbackBuffer {
    lines: Vec<String>,
    max_lines: usize,
    partial: String,
}

impl ScrollbackBuffer {
    pub fn new(max_lines: usize) -> Self {
        Self {
            lines: Vec::with_capacity(max_lines.min(1024)),
            max_lines,
            partial: String::new(),
        }
    }

    pub fn push(&mut self, text: &str) {
        self.partial.push_str(text);
        while let Some(idx) = self.partial.find('\n') {
            let line = self.partial[..idx].to_string();
            self.partial = self.partial[idx + 1..].to_string();
            self.push_line(line);
        }
        if self.partial.len() > self.max_lines * 80 {
            let line = std::mem::take(&mut self.partial);
            self.push_line(line);
        }
    }

    fn push_line(&mut self, line: String) {
        if self.lines.len() >= self.max_lines {
            self.lines.remove(0);
        }
        self.lines.push(line);
    }

    pub fn flush_partial(&mut self) {
        if !self.partial.is_empty() {
            let line = std::mem::take(&mut self.partial);
            self.push_line(line);
        }
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn get_range(&self, from: usize, count: usize) -> Vec<String> {
        self.lines.iter().skip(from).take(count).cloned().collect()
    }

    pub fn search(&self, query: &str) -> Vec<usize> {
        if query.is_empty() {
            return Vec::new();
        }
        let lower = query.to_lowercase();
        self.lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.to_lowercase().contains(&lower))
            .map(|(idx, _)| idx)
            .collect()
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.partial.clear();
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

pub struct TerminalManager {
    pub sessions: Mutex<HashMap<String, TerminalSession>>,
    pub settings: Mutex<types::TerminalSettings>,
    scrollback_max: usize,
}

impl Default for TerminalManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalManager {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            settings: Mutex::new(types::TerminalSettings::default()),
            scrollback_max: SCROLLBACK_DEFAULT,
        }
    }

    pub fn create<F>(
        &self,
        shell: Option<String>,
        cwd: Option<String>,
        rows: u16,
        cols: u16,
        on_output: F,
    ) -> Result<String, String>
    where
        F: FnMut(&str, &[u8]) + Send + 'static,
    {
        self.create_with_id(
            Uuid::new_v4().to_string(),
            shell,
            cwd,
            Vec::new(),
            rows,
            cols,
            on_output,
            |_, _| {},
        )
    }

    /// Same as [`TerminalManager::create`] but with `KEY=VALUE` env overrides
    /// and a callback for OSC-reported working directories.
    #[allow(clippy::too_many_arguments)]
    pub fn create_with_env<F, G>(
        &self,
        id: Option<String>,
        shell: Option<String>,
        cwd: Option<String>,
        env: Vec<String>,
        rows: u16,
        cols: u16,
        on_output: F,
        on_cwd: G,
    ) -> Result<String, String>
    where
        F: FnMut(&str, &[u8]) + Send + 'static,
        G: FnMut(&str, &str) + Send + 'static,
    {
        self.create_with_id(
            id.unwrap_or_else(|| Uuid::new_v4().to_string()),
            shell,
            cwd,
            env,
            rows,
            cols,
            on_output,
            on_cwd,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_with_id<F, G>(
        &self,
        id: String,
        shell: Option<String>,
        cwd: Option<String>,
        env: Vec<String>,
        rows: u16,
        cols: u16,
        mut on_output: F,
        mut on_cwd: G,
    ) -> Result<String, String>
    where
        F: FnMut(&str, &[u8]) + Send + 'static,
        G: FnMut(&str, &str) + Send + 'static,
    {
        if crate::shutdown::is_shutting_down() {
            return Err("HARU is shutting down".into());
        }
        // Ids are minted by the frontend so it can subscribe before the spawn.
        // Refuse obvious garbage and never silently replace a live session:
        // an overwrite would leak the old shell and its user-PTY slot.
        if id.trim().is_empty() || id.len() > 128 {
            return Err("Invalid terminal id".to_string());
        }
        if self.sessions.lock().contains_key(&id) {
            return Err(format!("Terminal {id} already exists"));
        }

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("Failed to open PTY: {}", e))?;

        let shell_exe = shell.unwrap_or_else(|| {
            #[cfg(windows)]
            {
                "powershell.exe".to_string()
            }
            #[cfg(not(windows))]
            {
                std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())
            }
        });

        // `detect_available_shells` returns WSL as `"wsl.exe -d Ubuntu"` — one
        // string, because that is what the picker shows. Handing the whole
        // thing to `CommandBuilder::new` makes CreateProcess look for a program
        // literally named `wsl.exe -d Ubuntu`, so WSL terminals silently failed
        // to start. Split a real executable path from its arguments first; a
        // path that exists with spaces (a quoted or unquoted Program Files
        // executable) stays one token.
        let (shell_program, shell_args) = split_shell_command(&shell_exe);
        let mut cmd = CommandBuilder::new(&shell_program);
        for arg in &shell_args {
            cmd.arg(arg);
        }
        let working_dir = cwd.clone().unwrap_or_else(|| ".".to_string());
        cmd.cwd(&working_dir);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (key, value) in parse_env_pairs(&env) {
            cmd.env(key, value);
        }

        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("Failed to get writer: {}", e))?;
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("Failed to clone reader: {}", e))?;

        // Pair the final shutdown check with registration: teardown either
        // takes this session from the map or prevents its process from starting.
        let mut sessions = self.sessions.lock();
        if crate::shutdown::is_shutting_down() {
            return Err("HARU is shutting down".into());
        }
        let std::collections::hash_map::Entry::Vacant(slot) = sessions.entry(id.clone()) else {
            return Err(format!("Terminal {id} already exists"));
        };
        let process = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("Failed to spawn shell: {}", e))?;

        let is_alive = Arc::new(AtomicBool::new(true));
        let is_alive_clone = is_alive.clone();
        let session_id = id.clone();

        let scrollback = Arc::new(Mutex::new(ScrollbackBuffer::new(self.scrollback_max)));
        let scrollback_clone = scrollback.clone();

        std::thread::spawn(move || {
            let mut buf = [0u8; READ_BUF_SIZE];
            // Raw 64 KB reads split multibyte characters, so decode through
            // Utf8Stream and only forward the valid prefix.
            let mut stream = Utf8Stream::new();
            let mut osc = OscScanner::new();
            while is_alive_clone.load(Ordering::Relaxed) {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        stream.extend(&buf[..n]);
                        if let Some(text) = stream.take_valid_prefix() {
                            dispatch_osc(osc.feed(&text), &session_id, &mut on_cwd);
                            scrollback_clone.lock().push(&text);
                            on_output(&session_id, text.as_bytes());
                        }
                    }
                    Err(_) => break,
                }
            }
            is_alive_clone.store(false, Ordering::Relaxed);
            if let Some(rest) = stream.flush_lossy() {
                dispatch_osc(osc.feed(&rest), &session_id, &mut on_cwd);
                scrollback_clone.lock().push(&rest);
                on_output(&session_id, rest.as_bytes());
            }
            scrollback_clone.lock().flush_partial();
        });

        let session = TerminalSession {
            id: id.clone(),
            writer: Mutex::new(writer),
            pty_master: Mutex::new(pair.master),
            child: Mutex::new(process),
            scrollback,
            rows,
            cols,
            is_alive,
            created_at: Instant::now(),
            shell: shell_exe,
            cwd: working_dir,
        };

        slot.insert(session);
        Ok(id)
    }

    pub fn write(&self, id: &str, data: &[u8]) -> Result<(), String> {
        let sessions = self.sessions.lock();
        let session = sessions
            .get(id)
            .ok_or_else(|| format!("Session {} not found", id))?;
        let mut writer = session.writer.lock();
        writer
            .write_all(data)
            .map_err(|e| format!("Write failed: {}", e))?;
        writer.flush().map_err(|e| format!("Flush failed: {}", e))?;
        Ok(())
    }

    pub fn resize(&self, id: &str, rows: u16, cols: u16) -> Result<(), String> {
        let sessions = self.sessions.lock();
        let session = sessions
            .get(id)
            .ok_or_else(|| format!("Session {} not found", id))?;
        session
            .pty_master
            .lock()
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("Resize failed: {}", e))?;
        Ok(())
    }

    pub fn kill(&self, id: &str) -> Result<(), String> {
        let mut sessions = self.sessions.lock();
        if let Some(session) = sessions.remove(id) {
            session.is_alive.store(false, Ordering::Relaxed);
            kill_process_tree(&session.child);
            Ok(())
        } else {
            Err(format!("Session {} not found", id))
        }
    }

    /// Kill and remove every live session. Called by the shutdown drain —
    /// without it, zed_terminal PTYs rely on the OS reaping ConPTY children
    /// and the user-PTY quota leaks until the process exits.
    pub fn drain_all(&self) -> Vec<String> {
        let sessions = std::mem::take(&mut *self.sessions.lock());
        let mut ids = Vec::with_capacity(sessions.len());
        for (id, session) in sessions {
            session.is_alive.store(false, Ordering::Relaxed);
            kill_process_tree(&session.child);
            crate::resource_limiter::unregister_user_pty();
            ids.push(id);
        }
        ids
    }

    pub fn get_lines(&self, id: &str, from: usize, count: usize) -> Result<Vec<String>, String> {
        let sessions = self.sessions.lock();
        let session = sessions
            .get(id)
            .ok_or_else(|| format!("Session {} not found", id))?;
        let scrollback = session.scrollback.lock();
        Ok(scrollback.get_range(from, count))
    }

    pub fn search(&self, id: &str, query: &str) -> Result<Vec<usize>, String> {
        let sessions = self.sessions.lock();
        let session = sessions
            .get(id)
            .ok_or_else(|| format!("Session {} not found", id))?;
        let scrollback = session.scrollback.lock();
        Ok(scrollback.search(query))
    }

    pub fn list_sessions(&self) -> Vec<String> {
        self.sessions.lock().keys().cloned().collect()
    }

    pub fn get_settings(&self) -> types::TerminalSettings {
        self.settings.lock().clone()
    }

    pub fn set_settings(&self, settings: types::TerminalSettings) {
        *self.settings.lock() = settings;
    }

    /// Remove sessions whose child process has exited. The reader thread
    /// flips `is_alive` when the PTY closes, so that flag is the primary
    /// signal; `child.try_wait()` covers the rare case where the child is
    /// gone but the reader hasn't wound down yet.
    fn session_is_dead(session: &TerminalSession) -> bool {
        if !session.is_alive.load(Ordering::Relaxed) {
            return true;
        }
        matches!(
            session.child.lock().try_wait(),
            Ok(Some(_)) | Err(_) // read error ? PTY unusable, reap it too
        )
    }

    /// Kill+remove every dead session. Returns the reaped ids so the caller
    /// can notify the frontend (`terminal-exited:{id}`) and release the user
    /// PTY slots they held.
    ///
    /// The direct kill is enough here: the child already exited, so there is
    /// no tree left to walk (and spawning `taskkill` every 30s would be waste).
    pub fn reap_exited(&self) -> Vec<String> {
        let mut sessions = self.sessions.lock();
        let dead: Vec<String> = sessions
            .iter()
            .filter(|(_, s)| Self::session_is_dead(s))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &dead {
            if let Some(session) = sessions.remove(id) {
                session.is_alive.store(false, Ordering::Relaxed);
                let _ = session.child.lock().kill();
                crate::resource_limiter::unregister_user_pty();
            }
        }
        dead
    }
}

/// Windows: `taskkill /F /T` walks the tree; `/T` is what makes grandchildren
/// (npm, cargo, python children) die with the shell.
#[cfg(windows)]
fn taskkill_tree_args(pid: u32) -> Vec<String> {
    vec![
        "/F".to_string(),
        "/T".to_string(),
        "/PID".to_string(),
        pid.to_string(),
    ]
}

/// Kill a PTY child and every process it spawned. Killing only the direct
/// child leaves grandchildren holding the ConPTY, which then leaks a slot.
/// The direct `Child::kill` always runs as a fallback for platforms (and
/// error paths) where the tree kill is unavailable.
fn kill_process_tree(child: &Mutex<Box<dyn portable_pty::Child + Send>>) {
    kill_pty_process(child.lock().as_mut());
}

pub(crate) fn kill_pty_process(child: &mut dyn portable_pty::Child) {
    if let Some(pid) = child.process_id() {
        #[cfg(windows)]
        {
            let _ = crate::proc::hidden_cmd("taskkill")
                .args(taskkill_tree_args(pid))
                .output();
        }
        #[cfg(not(windows))]
        {
            // portable-pty puts the child in its own session/process group on
            // unix, so the pid doubles as the pgid.
            unsafe { libc::killpg(pid as i32, libc::SIGKILL) };
        }
    }
    let _ = child.kill();
}

/// Periodic reaper: every 30s scans live zed_terminal sessions, kills and
/// removes entries whose child has exited, and emits `terminal-exited:{id}`
/// best-effort so the frontend can mark the tab dead (TerminalInstance
/// listens and shows the "shell exited" state). Emits nothing when nothing
/// was reaped.
pub fn start_reap_loop(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        // 5s, not 30s: a shell that died at startup must stop showing a green
        // tab long before the user gives up on the blank pane. `try_wait` on
        // at most a dozen children is cheap.
        std::thread::sleep(Duration::from_secs(5));
        if crate::shutdown::is_shutting_down() {
            break;
        }
        let reaped = app.state::<TerminalManager>().reap_exited();
        for id in reaped {
            let event_name = format!("terminal-exited:{}", id);
            let _ = app.emit(&event_name, id.as_str());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- Shell command parsing --------------------------------------------

    #[test]
    fn wsl_shell_string_is_split_into_program_and_args() {
        let (program, args) = split_shell_command("wsl.exe -d Ubuntu");
        assert_eq!(program, "wsl.exe");
        assert_eq!(args, vec!["-d", "Ubuntu"]);
    }

    #[test]
    fn quoted_shell_paths_survive_as_one_program() {
        let (program, args) =
            split_shell_command(r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo"#);
        assert_eq!(program, r#"C:\Program Files\PowerShell\7\pwsh.exe"#);
        assert_eq!(args, vec!["-NoLogo"]);
    }

    #[test]
    fn bare_shell_program_has_no_args() {
        assert_eq!(
            split_shell_command("powershell.exe"),
            ("powershell.exe".to_string(), vec![])
        );
    }

    // -- OSC scanner -------------------------------------------------------

    #[test]
    fn osc7_bell_terminated() {
        let mut s = OscScanner::new();
        let events = s.feed("before\x1b]7;file://host/home/me\x07after");
        assert_eq!(events, vec![OscEvent::Cwd("/home/me".to_string())]);
    }

    #[test]
    fn osc7_st_terminated() {
        let mut s = OscScanner::new();
        let events = s.feed("\x1b]7;file://host/tmp\x1b\\");
        assert_eq!(events, vec![OscEvent::Cwd("/tmp".to_string())]);
    }

    #[test]
    fn osc7_split_across_reads() {
        let mut s = OscScanner::new();
        assert!(s.feed("out\x1b]7;file://host/pr").is_empty());
        assert!(s.feed("oj").is_empty());
        let events = s.feed("ects\x07");
        assert_eq!(events, vec![OscEvent::Cwd("/projects".to_string())]);
    }

    #[test]
    fn osc7_st_split_across_reads() {
        let mut s = OscScanner::new();
        assert!(s.feed("\x1b]7;file://host/a").is_empty());
        assert!(s.feed("bc\x1b").is_empty());
        let events = s.feed("\\");
        assert_eq!(events, vec![OscEvent::Cwd("/abc".to_string())]);
    }

    #[test]
    fn two_osc_sequences_in_one_chunk() {
        let mut s = OscScanner::new();
        let events = s.feed("\x1b]7;file://h/a\x07\x1b]7;file://h/b\x07");
        assert_eq!(
            events,
            vec![
                OscEvent::Cwd("/a".to_string()),
                OscEvent::Cwd("/b".to_string())
            ]
        );
    }

    #[test]
    fn text_without_esc_produces_nothing() {
        let mut s = OscScanner::new();
        assert!(s.feed("just some output\n").is_empty());
        // Still in Ground: a later sequence is picked up normally.
        assert_eq!(
            s.feed("\x1b]7;file://h/x\x07"),
            vec![OscEvent::Cwd("/x".to_string())]
        );
    }

    #[test]
    fn osc_sequences_other_than_7_are_ignored() {
        let mut s = OscScanner::new();
        assert!(s.feed("\x1b]0;window title\x07").is_empty());
        assert!(s.feed("\x1b]2;another title\x1b\\").is_empty());
        assert!(s.feed("\x1b[31mred\x1b[0m").is_empty());
    }

    #[test]
    fn osc_133_command_done() {
        let mut s = OscScanner::new();
        let events = s.feed("\x1b]133;D;0\x07");
        assert_eq!(events, vec![OscEvent::CommandDone(0)]);
        let events = s.feed("\x1b]133;D;127\x07");
        assert_eq!(events, vec![OscEvent::CommandDone(127)]);
    }

    #[test]
    fn osc_133_with_non_numeric_code_is_ignored() {
        let mut s = OscScanner::new();
        assert!(s.feed("\x1b]133;D;oops\x07").is_empty());
    }

    #[test]
    fn oversize_payload_is_discarded_but_stream_survives() {
        let mut s = OscScanner::new();
        let huge = "x".repeat(MAX_OSC_PAYLOAD + 100);
        assert!(s.feed(&format!("\x1b]7;{}", huge)).is_empty());
        // The oversized sequence is dropped, and the next one still parses.
        assert!(s.feed("\x07").is_empty());
        assert_eq!(
            s.feed("\x1b]7;file://h/ok\x07"),
            vec![OscEvent::Cwd("/ok".to_string())]
        );
    }

    #[test]
    fn esc_that_is_not_osc_aborts_candidate() {
        let mut s = OscScanner::new();
        assert!(s.feed("\x1b[2J").is_empty());
        assert!(s.feed("7;file://h/nope\x07").is_empty());
    }

    #[test]
    fn dispatch_osc_forwards_only_cwd() {
        let mut seen: Vec<String> = Vec::new();
        let events = vec![OscEvent::CommandDone(0), OscEvent::Cwd("/srv".to_string())];
        dispatch_osc(events, "sess", &mut |_id, cwd| seen.push(cwd.to_string()));
        assert_eq!(seen, vec!["/srv".to_string()]);
    }

    // -- OSC 7 URI parsing -------------------------------------------------

    #[test]
    fn uri_drops_authority() {
        assert_eq!(
            osc7_uri_to_path("file://hostname/srv/app"),
            Some("/srv/app".to_string())
        );
    }

    #[test]
    fn uri_percent_decoded() {
        assert_eq!(
            osc7_uri_to_path("file://h/srv/my%20project"),
            Some("/srv/my project".to_string())
        );
    }

    #[test]
    fn uri_without_file_scheme_rejected() {
        assert_eq!(osc7_uri_to_path("/srv/app"), None);
        assert_eq!(osc7_uri_to_path("http://h/srv"), None);
    }

    #[test]
    fn uri_empty_path_rejected() {
        assert_eq!(osc7_uri_to_path("file://h"), None);
        assert_eq!(osc7_uri_to_path("file://h/"), Some("/".to_string()));
    }

    #[cfg(windows)]
    #[test]
    fn uri_strips_leading_slash_before_drive() {
        assert_eq!(
            osc7_uri_to_path("file://h/C:/Users/jenit"),
            Some("C:/Users/jenit".to_string())
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn uri_keeps_leading_slash_before_root_dirs() {
        assert_eq!(
            osc7_uri_to_path("file://h/root/dir"),
            Some("/root/dir".to_string())
        );
    }

    #[test]
    fn payload_keeps_first_osc_param_only() {
        assert_eq!(
            parse_osc_payload("7;file://h/srv/app;second=1"),
            Some(OscEvent::Cwd("/srv/app".to_string()))
        );
    }

    #[test]
    fn percent_decode_cases() {
        assert_eq!(percent_decode("hello%20world"), "hello world");
        assert_eq!(percent_decode("plain"), "plain");
        assert_eq!(percent_decode("test%"), "test%");
        assert_eq!(percent_decode("test%ZZ"), "test%ZZ");
        assert_eq!(percent_decode("%48%65%6C%6C%6F"), "Hello");
    }

    // -- env overrides -----------------------------------------------------

    #[test]
    fn env_pairs_parsed() {
        let pairs = vec![
            "FOO=bar".to_string(),
            "BAZ=qux=quux".to_string(),
            "EMPTY=".to_string(),
        ];
        assert_eq!(
            parse_env_pairs(&pairs),
            vec![
                ("FOO".to_string(), "bar".to_string()),
                ("BAZ".to_string(), "qux=quux".to_string()),
                ("EMPTY".to_string(), String::new()),
            ]
        );
    }

    #[test]
    fn env_pairs_drop_malformed_entries() {
        let pairs = vec![
            "NO_EQUALS".to_string(),
            "=novalue".to_string(),
            "  ".to_string(),
            "OK=1".to_string(),
        ];
        assert_eq!(
            parse_env_pairs(&pairs),
            vec![("OK".to_string(), "1".to_string())]
        );
    }

    #[test]
    fn env_pairs_empty_input() {
        assert!(parse_env_pairs(&[]).is_empty());
    }

    #[test]
    fn env_pairs_value_may_be_empty_or_unicode() {
        let pairs = vec![
            "A=".to_string(),
            "B=caf\u{e9}".to_string(),
            "C=a=b".to_string(),
        ];
        assert_eq!(
            parse_env_pairs(&pairs),
            vec![
                ("A".to_string(), String::new()),
                ("B".to_string(), "caf\u{e9}".to_string()),
                ("C".to_string(), "a=b".to_string()),
            ]
        );
    }

    // -- process-tree kill -------------------------------------------------

    #[cfg(windows)]
    #[test]
    fn taskkill_args_walk_the_tree() {
        let args = taskkill_tree_args(4242);
        assert_eq!(args, vec!["/F", "/T", "/PID", "4242"]);
    }

    // -- scrollback --------------------------------------------------------

    #[test]
    fn scrollback_splits_lines_and_keeps_partial() {
        let mut sb = ScrollbackBuffer::new(10);
        sb.push("one\ntw");
        assert_eq!(sb.len(), 1);
        assert_eq!(sb.lines(), ["one".to_string()]);
        sb.push("o\n");
        assert_eq!(sb.len(), 2);
        assert_eq!(
            sb.get_range(0, 10),
            vec!["one".to_string(), "two".to_string()]
        );
    }

    #[test]
    fn scrollback_drops_oldest_over_cap() {
        let mut sb = ScrollbackBuffer::new(2);
        sb.push("a\nb\nc\n");
        assert_eq!(sb.lines(), ["b".to_string(), "c".to_string()]);
    }

    #[test]
    fn scrollback_flush_partial_promotes_trailing_line() {
        let mut sb = ScrollbackBuffer::new(4);
        sb.push("done\nno-newline");
        assert_eq!(sb.len(), 1);
        sb.flush_partial();
        assert_eq!(sb.len(), 2);
        assert_eq!(sb.lines()[1], "no-newline");
    }

    #[test]
    fn scrollback_search_is_case_insensitive() {
        let mut sb = ScrollbackBuffer::new(8);
        sb.push("Error: boom\nfine\nanother ERROR\n");
        assert_eq!(sb.search("error"), vec![0, 2]);
        assert!(sb.search("").is_empty());
    }

    #[test]
    fn scrollback_clear_drops_everything() {
        let mut sb = ScrollbackBuffer::new(8);
        sb.push("a\npartial");
        sb.clear();
        assert_eq!(sb.len(), 0);
        assert!(sb.get_range(0, 4).is_empty());
    }

    #[test]
    fn manager_lists_and_reports_unknown_sessions() {
        let manager = TerminalManager::new();
        assert!(manager.list_sessions().is_empty());
        assert!(manager.kill("nope").is_err());
        assert!(manager.get_lines("nope", 0, 1).is_err());
        assert!(manager.search("nope", "x").is_err());
    }

    #[test]
    fn manager_drain_all_on_empty_registry() {
        let manager = TerminalManager::new();
        assert!(manager.drain_all().is_empty());
    }
}
