//! Client for one MCP server subprocess.
//!
//! The server is spawned as a child process speaking newline-delimited
//! JSON-RPC 2.0 over stdin/stdout. Three things this module is responsible
//! for beyond the wire format:
//!
//! * **Lifetime** - every spawned server is killed and reaped exactly once,
//!   on explicit [`McpClient::shutdown`] or on drop. A reload used to
//!   `clear()` the client map and orphan the running process.
//! * **Bounded I/O** - requests time out instead of pinning a worker thread on
//!   a wedged server, and stdout/stderr are drained by pump threads so a chatty
//!   server can never fill a pipe buffer and deadlock us.
//! * **Diagnostics** - stderr is kept in a bounded ring buffer and attached to
//!   every error, because MCP servers report most failures on stderr.

use super::jsonrpc::{JsonRpcNotification, JsonRpcRequest, JsonRpcResponse};
use anyhow::{anyhow, Context, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// MCP protocol revision HARU speaks.
pub const PROTOCOL_VERSION: &str = "2024-11-05";

/// How long a single request may wait for its response before it is abandoned.
/// Without this a server that stops answering pins the calling thread forever
/// (every Tauri command runs on a blocking worker).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// stderr lines retained per server.
const STDERR_RING_LINES: usize = 200;
/// stderr lines attached to an error message.
const STDERR_ERROR_LINES: usize = 20;
/// Per-line cap so one binary-dumping server cannot eat the ring buffer.
const STDERR_MAX_LINE_CHARS: usize = 2_000;
/// Server-initiated notifications retained for diagnostics.
const NOTIFICATION_RING_LINES: usize = 50;
/// Queued stdout frames. Bounded so a flooding server cannot grow the queue
/// without limit; a full queue drops frames and logs (the requester then hits
/// its timeout rather than the process ballooning).
const READER_QUEUE_DEPTH: usize = 256;
/// Grace period after closing stdin before the tree is killed.
const GRACEFUL_EXIT_MS: u64 = 200;
/// How long to wait for the killed process to be reaped.
const REAP_TIMEOUT_MS: u64 = 2_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolSchema {
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Value,
}

/// A running MCP server connection.
pub struct McpClient {
    http: Option<Mutex<super::http::HttpConnection>>,
    /// Config name of this server (the key in `mcp.json`).
    pub server_name: String,
    /// The server process. `None` once stopped - taking the slot is what makes
    /// shutdown idempotent and keeps `Drop` from killing a recycled pid.
    child: Mutex<Option<Child>>,
    next_id: AtomicU64,
    /// Tool schemas from the last successful `tools/list`.
    pub tools: Mutex<Vec<McpToolSchema>>,
    /// Bounded stderr tail, shared with the stderr pump thread.
    stderr: Arc<Mutex<StderrRing>>,
    configured_values: Arc<Vec<String>>,
    /// Stdout frames from the reader thread. Locked so one request at a time
    /// correlates responses with ids.
    frames: Mutex<Receiver<String>>,
    /// Server-initiated notifications (`notifications/*`), skipped by the
    /// request path but kept for diagnostics.
    notifications: Mutex<VecDeque<String>>,
    stopped: AtomicBool,
}

impl McpClient {
    /// Spawn `command`, run the MCP handshake, and return a connected client.
    ///
    /// The child is always cleaned up when this returns an error, so a server
    /// that fails to initialize does not linger.
    pub fn spawn(
        server_name: &str,
        command: &str,
        args: &[String],
        env: HashMap<String, String>,
    ) -> Result<Arc<Self>> {
        let mut cmd = crate::proc::hidden_cmd(command);
        cmd.args(args);
        let mut configured_values = Vec::new();
        for (key, value) in env {
            let value = match value
                .strip_prefix("${env:")
                .and_then(|value| value.strip_suffix('}'))
            {
                Some(variable) => std::env::var(variable).map_err(|_| {
                    anyhow!(
                        "Set the environment variable {variable} before starting this MCP server."
                    )
                })?,
                None => value,
            };
            cmd.env(key, &value);
            if !value.is_empty() {
                configured_values.push(value);
            }
        }
        configured_values.sort_by_key(|value| std::cmp::Reverse(value.len()));
        let configured_values = Arc::new(configured_values);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|e| {
            anyhow!(
                "Failed to spawn MCP server '{}': {} (command: '{}')",
                server_name,
                e,
                command,
            )
        })?;

        // Take the pipes before the `Child` goes into the client: the reader
        // thread needs to own stdout for its whole life, and a `BufReader`
        // recreated per request loses whatever it buffered away.
        let stdout = child.stdout.take().ok_to_err()?;
        let stderr_pipe = child.stderr.take().ok_to_err()?;

        let stderr_ring = Arc::new(Mutex::new(StderrRing::new(STDERR_RING_LINES)));
        let (tx, rx) = sync_channel::<String>(READER_QUEUE_DEPTH);

        if let Err(e) = spawn_stderr_pump(
            server_name.to_string(),
            stderr_pipe,
            stderr_ring.clone(),
            configured_values.clone(),
        ) {
            tracing::warn!(server = %server_name, error = %e, "MCP stderr pump not started");
        }
        if let Err(e) = spawn_stdout_pump(server_name.to_string(), stdout, tx) {
            kill_child_tree(&mut child);
            wait_for_exit(&mut child, REAP_TIMEOUT_MS);
            return Err(anyhow!(
                "Failed to start the stdout reader for MCP server '{}': {}",
                server_name,
                e
            ));
        }

        let client = Arc::new(Self {
            server_name: server_name.to_string(),
            child: Mutex::new(Some(child)),
            next_id: AtomicU64::new(1),
            tools: Mutex::new(Vec::new()),
            stderr: stderr_ring,
            configured_values,
            http: None,
            frames: Mutex::new(rx),
            notifications: Mutex::new(VecDeque::new()),
            stopped: AtomicBool::new(false),
        });

        // MCP handshake: initialize -> notifications/initialized -> tools/list.
        if let Err(err) = client
            .initialize()
            .and_then(|()| client.fetch_tools().map(|_| ()))
        {
            let tail = client.stderr_summary(STDERR_ERROR_LINES);
            client.shutdown();
            return Err(if tail.is_empty() {
                err
            } else {
                anyhow!("{}\n--- MCP server stderr ---\n{}", err, tail)
            });
        }

        tracing::info!(server = %server_name, "MCP server connected");
        Ok(client)
    }

    /// OS process id of the server, or `None` once stopped.
    pub fn pid(&self) -> Option<u32> {
        self.child.lock().as_ref().map(|c| c.id())
    }

    /// True while the server process is running. A crashed server still sits
    /// in the client map, so every listing checks this instead of assuming.
    pub fn is_alive(&self) -> bool {
        if self.http.is_some() {
            return !self.is_stopped();
        }
        match self.child.lock().as_mut() {
            None => false,
            Some(child) => matches!(child.try_wait(), Ok(None)),
        }
    }

    /// True once [`McpClient::shutdown`] (or drop) has run.
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Last `n` stderr lines, oldest first.
    pub fn stderr_tail(&self, n: usize) -> Vec<String> {
        self.stderr.lock().tail(n)
    }

    /// Last `n` stderr lines joined for display in an error message.
    pub fn stderr_summary(&self, n: usize) -> String {
        self.stderr.lock().render_tail(n)
    }

    /// Last server-initiated notifications, oldest first.
    pub fn notification_tail(&self) -> Vec<String> {
        self.notifications.lock().iter().cloned().collect()
    }

    /// Stop the server: close stdin, then kill the whole process tree, then
    /// reap. Idempotent - a second call is a no-op.
    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.stop_process();
    }

    fn stop_process(&self) {
        let Some(mut child) = self.child.lock().take() else {
            return;
        };
        let pid = child.id();
        // Closing stdin is the polite stop: most MCP servers exit on EOF.
        drop(child.stdin.take());
        if !wait_for_exit(&mut child, GRACEFUL_EXIT_MS) {
            kill_child_tree(&mut child);
            wait_for_exit(&mut child, REAP_TIMEOUT_MS);
        }
        tracing::debug!(server = %self.server_name, pid, "MCP server process stopped");
    }

    fn write_frame(&self, payload: &str) -> Result<()> {
        let mut guard = self.child.lock();
        let child = guard
            .as_mut()
            .ok_or_else(|| anyhow!("MCP server '{}' is not running", self.server_name))?;
        let stdin = child.stdin.as_mut().ok_to_err()?;
        stdin
            .write_all(payload.as_bytes())
            .with_context(|| format!("Failed to write to MCP server '{}'", self.server_name))?;
        stdin
            .flush()
            .with_context(|| format!("Failed to flush MCP server '{}'", self.server_name))?;
        Ok(())
    }

    fn send_notification(&self, method: &str, params: Option<Value>) -> Result<()> {
        let note = JsonRpcNotification::new(method, params);
        let payload = serde_json::to_string(&note)? + "\n";
        if let Some(http) = &self.http {
            http.lock().exchange(&payload, None, method)?;
            return Ok(());
        }
        // Same lock as a request so a notification can never be spliced into
        // the middle of one.
        let _frames = self.frames.lock();
        self.write_frame(&payload)
    }

    fn send_request(&self, method: &str, params: Option<Value>) -> Result<Value> {
        let req_id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let req = JsonRpcRequest::new(req_id, method, params);
        let payload = serde_json::to_string(&req)? + "\n";
        if let Some(http) = &self.http {
            anyhow::ensure!(!self.is_stopped(), "MCP connection is closed.");
            let reply = http
                .lock()
                .exchange(&payload, Some(req_id), method)?
                .ok_or_else(|| anyhow!("Missing MCP reply."))?;
            if let Some(error) = reply.get("error") {
                let message = error["message"].as_str().unwrap_or("MCP request failed.");
                return Err(anyhow!(
                    "{}",
                    redact_values(message.to_owned(), &self.configured_values)
                ));
            }
            return reply
                .get("result")
                .cloned()
                .ok_or_else(|| anyhow!("Missing MCP result."));
        }
        // One exchange at a time: a concurrent caller would otherwise consume
        // this request's response while waiting for its own.
        let frames = self.frames.lock();
        self.write_frame(&payload)?;
        self.await_response(req_id, method, &frames)
    }

    /// Wait for the response carrying `req_id`, ignoring interleaved
    /// notifications and replies to abandoned requests. Bounded by
    /// [`REQUEST_TIMEOUT`].
    fn await_response(
        &self,
        req_id: u64,
        method: &str,
        frames: &Receiver<String>,
    ) -> Result<Value> {
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(self.request_error(format!(
                    "MCP server '{}' did not answer '{}' within {}s",
                    self.server_name,
                    method,
                    REQUEST_TIMEOUT.as_secs()
                )));
            }
            let line = match frames.recv_timeout(remaining) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => {
                    return Err(self.request_error(format!(
                        "MCP server '{}' did not answer '{}' within {}s",
                        self.server_name,
                        method,
                        REQUEST_TIMEOUT.as_secs()
                    )))
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.request_error(format!(
                        "MCP server '{}' closed the connection while handling '{}'",
                        self.server_name, method
                    )))
                }
            };
            if line.trim().is_empty() {
                continue;
            }
            let resp: JsonRpcResponse = match serde_json::from_str(&line) {
                Ok(resp) => resp,
                Err(e) => {
                    tracing::debug!(
                        server = %self.server_name,
                        error = %e,
                        "discarding non-JSON-RPC frame from MCP server"
                    );
                    continue;
                }
            };
            match resp.id {
                // Reply to a request we already gave up on.
                Some(id) if id != req_id => continue,
                None => {
                    self.push_notification(line);
                    continue;
                }
                _ => {}
            }
            if let Some(err) = resp.error {
                return Err(self.request_error(format!(
                    "MCP Error {}: {}",
                    err.code,
                    redact_values(err.message, &self.configured_values)
                )));
            }
            return resp
                .result
                .ok_or_else(|| self.request_error("Empty result from MCP server".to_string()));
        }
    }

    fn push_notification(&self, line: String) {
        let mut notes = self.notifications.lock();
        if notes.len() >= NOTIFICATION_RING_LINES {
            notes.pop_front();
        }
        notes.push_back(line);
    }

    /// Attach the stderr tail so a bare "timed out" is never the whole story.
    fn request_error(&self, message: String) -> anyhow::Error {
        let tail = self.stderr_summary(STDERR_ERROR_LINES);
        if tail.is_empty() {
            anyhow!(message)
        } else {
            anyhow!("{}\n--- MCP server stderr ---\n{}", message, tail)
        }
    }

    pub fn connect_http(
        server_name: &str,
        url: &str,
        headers: HashMap<String, String>,
    ) -> Result<Arc<Self>> {
        let (http, mut configured_values) = super::http::HttpConnection::new(url, headers)?;
        configured_values.sort_by_key(|value| std::cmp::Reverse(value.len()));
        let (_, frames) = sync_channel(1);
        let client = Arc::new(Self {
            http: Some(Mutex::new(http)),
            server_name: server_name.to_owned(),
            child: Mutex::new(None),
            next_id: AtomicU64::new(1),
            tools: Mutex::new(Vec::new()),
            stderr: Arc::new(Mutex::new(StderrRing::new(STDERR_RING_LINES))),
            configured_values: Arc::new(configured_values),
            frames: Mutex::new(frames),
            notifications: Mutex::new(VecDeque::new()),
            stopped: AtomicBool::new(false),
        });
        if let Err(error) = client.initialize() {
            let message = error.to_string().to_ascii_lowercase();
            if !(message.contains("400")
                || message.contains("405")
                || message.contains("unsupported")
                || message.contains("method not found")
                || message.contains("protocol version"))
            {
                return Err(error);
            }
            if let Some(http) = &client.http {
                http.lock().use_stateless();
            }
            client.send_request("server/discover", None)?;
        }
        client.fetch_tools()?;
        Ok(client)
    }

    fn initialize(&self) -> Result<()> {
        let version = if self.http.is_some() {
            super::http::HTTP_PROTOCOL
        } else {
            PROTOCOL_VERSION
        };
        let init_params = serde_json::json!({
            "protocolVersion": version,
            "capabilities": {},
            "clientInfo": {
                "name": "HARU Agent Studio",
                "version": env!("CARGO_PKG_VERSION"),
            }
        });
        let result = self.send_request("initialize", Some(init_params))?;
        if let Some(http) = &self.http {
            let version = result["protocolVersion"]
                .as_str()
                .ok_or_else(|| anyhow!("Missing MCP protocol version."))?;
            http.lock().version = version.to_owned();
        }
        // The spec requires this notification before any other request: servers
        // that gate their tool registry on it returned an empty `tools/list`
        // for as long as HARU never sent it.
        self.send_notification("notifications/initialized", None)
    }

    pub fn fetch_tools(&self) -> Result<Vec<McpToolSchema>> {
        let mut parsed_tools = Vec::new();
        let mut cursor: Option<String> = None;
        let mut cursors = std::collections::HashSet::new();
        loop {
            let params = cursor
                .as_ref()
                .map(|cursor| serde_json::json!({ "cursor": cursor }));
            let res = self.send_request("tools/list", params)?;
            let raw_tools = res
                .get("tools")
                .and_then(Value::as_array)
                .ok_or_else(|| anyhow!("MCP tools/list response is missing its tools array."))?;
            for t in raw_tools {
                let name = t
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string();
                let description = t
                    .get("description")
                    .and_then(|d| d.as_str())
                    .map(|s| s.to_string());
                let input_schema = t
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or(serde_json::json!({}));

                if !name.is_empty() {
                    parsed_tools.push(McpToolSchema {
                        name,
                        description,
                        input_schema,
                    });
                }
            }
            let Some(next) = res.get("nextCursor").and_then(Value::as_str) else {
                break;
            };
            anyhow::ensure!(
                cursors.len() < 20 && cursors.insert(next.to_owned()),
                "MCP tool list exceeded the pagination limit or repeated a cursor."
            );
            cursor = Some(next.to_owned());
        }

        *self.tools.lock() = parsed_tools.clone();
        Ok(parsed_tools)
    }

    pub fn call_tool(&self, tool_name: &str, arguments: Value) -> Result<Value> {
        let params = serde_json::json!({
            "name": tool_name,
            "arguments": arguments
        });
        self.send_request("tools/call", Some(params))
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        // Safety net for every path that forgets an explicit shutdown: a
        // reload, a `clear()`, or the manager going away at app exit.
        self.stop_process();
    }
}

/// Drain newline-delimited frames, lossy on invalid UTF-8.
fn pump_lines<R: BufRead>(mut reader: R, mut on_line: impl FnMut(String)) {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                let line = line.trim_end_matches(['\r', '\n']);
                if !line.trim().is_empty() {
                    on_line(line.to_string());
                }
            }
            Err(e) => {
                tracing::debug!(error = %e, "MCP server stream ended with an error");
                break;
            }
        }
    }
}

/// Forward stdout frames to the request path. Detached: the thread exits on
/// EOF, i.e. when the server process dies.
fn spawn_stdout_pump(
    server_name: String,
    stdout: impl Read + Send + 'static,
    tx: std::sync::mpsc::SyncSender<String>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name(format!("haru-mcp-stdout-{}", server_name))
        .spawn(move || {
            pump_lines(BufReader::new(stdout), |line| {
                if let Err(e) = tx.try_send(line) {
                    tracing::warn!(
                        server = %server_name,
                        error = %e,
                        "MCP stdout queue full - dropping frame"
                    );
                }
            });
        })
}

fn redact_values(line: String, values: &[String]) -> String {
    values
        .iter()
        .fold(line, |line, value| line.replace(value, "[redacted]"))
}

fn spawn_stderr_pump(
    server_name: String,
    stderr: impl Read + Send + 'static,
    ring: Arc<Mutex<StderrRing>>,
    configured_values: Arc<Vec<String>>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name(format!("haru-mcp-stderr-{}", server_name))
        .spawn(move || {
            pump_lines(BufReader::new(stderr), |line| {
                let redacted = redact_values(line, &configured_values);
                ring.lock().push_line(&redacted);
            });
        })
}

/// Bounded FIFO of the most recent stderr lines a server produced.
#[derive(Debug)]
pub struct StderrRing {
    lines: VecDeque<String>,
    capacity: usize,
    max_line_chars: usize,
}

impl StderrRing {
    pub fn new(capacity: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            capacity: capacity.max(1),
            max_line_chars: STDERR_MAX_LINE_CHARS,
        }
    }

    /// Append one line, dropping the oldest once the ring is full. Over-long
    /// lines are truncated so a single frame cannot evict the whole history.
    pub fn push_line(&mut self, line: &str) {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let entry = if trimmed.chars().count() > self.max_line_chars {
            format!(
                "{}...[truncated]",
                trimmed
                    .chars()
                    .take(self.max_line_chars)
                    .collect::<String>()
            )
        } else {
            trimmed.to_string()
        };
        if self.lines.len() >= self.capacity {
            self.lines.pop_front();
        }
        self.lines.push_back(entry);
    }

    /// The most recent `n` lines, oldest first. `n == 0` yields nothing.
    pub fn tail(&self, n: usize) -> Vec<String> {
        if n == 0 || self.lines.is_empty() {
            return Vec::new();
        }
        let skip = self.lines.len().saturating_sub(n);
        self.lines.iter().skip(skip).cloned().collect()
    }

    /// [`StderrRing::tail`] joined into a single displayable block.
    pub fn render_tail(&self, n: usize) -> String {
        self.tail(n).join("\n")
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// Poll for exit, up to `timeout_ms`. Reaps the child when it is gone.
fn wait_for_exit(child: &mut Child, timeout_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {}
            Err(e) => {
                tracing::debug!(error = %e, "MCP server try_wait failed");
                return false;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Kill the server and everything it spawned.
///
/// Windows needs `taskkill /T` - plain `Child::kill` leaves the `node`/`npx`
/// grandchildren running, which is how one reload leaked several processes.
/// Unix falls back to `Child::kill`: unlike
/// [`crate::background::jobs::kill_process_tree`] we must not `killpg` here,
/// because HARU never put the server in its own process group.
fn kill_child_tree(child: &mut Child) {
    #[cfg(windows)]
    kill_tree_windows(child.id());
    #[cfg(not(windows))]
    {
        let _ = child.kill();
    }
}

#[cfg(windows)]
fn kill_tree_windows(pid: u32) {
    if pid == 0 {
        return;
    }
    let _ = crate::proc::hidden_cmd("taskkill")
        .args(taskkill_tree_args(pid))
        .output();
}

/// `taskkill` arguments that kill a pid and its descendants. Split out from the
/// `#[cfg(windows)]` call site so the contract stays testable everywhere.
#[cfg_attr(not(windows), allow(dead_code))]
fn taskkill_tree_args(pid: u32) -> Vec<String> {
    vec![
        "/F".to_string(),
        "/T".to_string(),
        "/PID".to_string(),
        pid.to_string(),
    ]
}

trait OptionExt<T> {
    fn ok_to_err(self) -> Result<T>;
}

impl<T> OptionExt<T> for Option<T> {
    fn ok_to_err(self) -> Result<T> {
        self.ok_or_else(|| anyhow!("Pipe standard stream unavailable"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_only_the_newest_lines() {
        let mut ring = StderrRing::new(3);
        for i in 0..5 {
            ring.push_line(&format!("line {}", i));
        }
        assert_eq!(ring.len(), 3);
        assert_eq!(ring.tail(10), vec!["line 2", "line 3", "line 4"]);
    }

    #[test]
    fn ring_tail_returns_n_newest_in_order() {
        let mut ring = StderrRing::new(10);
        for i in 0..4 {
            ring.push_line(&format!("{}", i));
        }
        assert_eq!(ring.tail(2), vec!["2", "3"]);
        assert_eq!(ring.render_tail(2), "2\n3");
    }

    #[test]
    fn ring_tail_of_zero_is_empty() {
        let mut ring = StderrRing::new(4);
        ring.push_line("boom");
        assert!(ring.tail(0).is_empty());
        assert_eq!(ring.render_tail(0), "");
    }

    #[test]
    fn ring_strips_trailing_newlines_but_keeps_inner_text() {
        let mut ring = StderrRing::new(4);
        ring.push_line("first\r\n");
        ring.push_line("  second  ");
        assert_eq!(ring.tail(2), vec!["first", "  second  "]);
    }

    #[test]
    fn ring_truncates_a_flooding_line() {
        let mut ring = StderrRing::new(4);
        ring.push_line(&"x".repeat(STDERR_MAX_LINE_CHARS * 2));
        ring.push_line("after");
        let lines = ring.tail(2);
        assert_eq!(lines.len(), 2, "a long line must not evict the rest");
        assert!(lines[0].ends_with("...[truncated]"));
        assert!(lines[0].chars().count() < STDERR_MAX_LINE_CHARS * 2);
        assert_eq!(lines[1], "after");
    }

    #[test]
    fn empty_ring_reports_empty() {
        let ring = StderrRing::new(4);
        assert!(ring.is_empty());
        assert!(ring.tail(5).is_empty());
    }

    #[test]
    fn taskkill_walks_the_process_tree() {
        assert_eq!(taskkill_tree_args(4242), vec!["/F", "/T", "/PID", "4242"]);
    }

    #[test]
    fn request_timeout_is_bounded() {
        assert!(REQUEST_TIMEOUT > Duration::ZERO);
        assert!(REQUEST_TIMEOUT <= Duration::from_secs(120));
    }

    #[test]
    fn pump_lines_splits_on_newlines_and_skips_blanks() {
        let input = "{\"a\":1}\n\n  \n{\"b\":2}\r\n";
        let mut seen = Vec::new();
        pump_lines(BufReader::new(input.as_bytes()), |line| seen.push(line));
        assert_eq!(seen, vec!["{\"a\":1}".to_string(), "{\"b\":2}".to_string()]);
    }

    #[test]
    fn pump_lines_survives_invalid_utf8() {
        let mut input: Vec<u8> = Vec::new();
        input.extend_from_slice(&[b'o', b'k', 0xff, b'\n']);
        let mut seen = Vec::new();
        pump_lines(BufReader::new(input.as_slice()), |line| seen.push(line));
        assert_eq!(seen.len(), 1);
        assert!(seen[0].starts_with("ok"));
    }

    /// A client that failed to spawn must not have left a live process behind.
    #[test]
    fn spawn_failure_reports_the_command() {
        let err = match McpClient::spawn(
            "haru-mcp-missing-binary-test",
            "haru-mcp-no-such-binary-4f2c",
            &[],
            HashMap::new(),
        ) {
            Ok(_) => panic!("spawning a nonexistent binary must fail"),
            Err(e) => e,
        };
        let text = err.to_string();
        assert!(text.contains("haru-mcp-missing-binary-test"), "{}", text);
        assert!(text.contains("Failed to spawn MCP server"), "{}", text);
    }

    /// A client around a live but mute process - enough to exercise the
    /// process lifecycle without standing up a fake MCP server.
    #[cfg(windows)]
    fn mute_test_client(server_name: &str) -> (McpClient, u32) {
        let child = crate::proc::hidden_cmd("cmd")
            .args(["/C", "ping -n 60 127.0.0.1 >NUL"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("cmd.exe must be available on Windows");
        let pid = child.id();
        let (_tx, rx) = sync_channel::<String>(READER_QUEUE_DEPTH);
        let client = McpClient {
            http: None,
            server_name: server_name.to_string(),
            child: Mutex::new(Some(child)),
            next_id: AtomicU64::new(1),
            tools: Mutex::new(Vec::new()),
            stderr: Arc::new(Mutex::new(StderrRing::new(STDERR_RING_LINES))),
            configured_values: Arc::new(Vec::new()),
            frames: Mutex::new(rx),
            notifications: Mutex::new(VecDeque::new()),
            stopped: AtomicBool::new(false),
        };
        (client, pid)
    }

    #[cfg(windows)]
    fn wait_until_dead(pid: u32) -> bool {
        for _ in 0..150 {
            if !process_alive(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[cfg(windows)]
    fn process_alive(pid: u32) -> bool {
        crate::proc::hidden_cmd("tasklist")
            .args(["/FI", &format!("PID eq {}", pid), "/NH"])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).contains(&pid.to_string()))
            .unwrap_or(false)
    }

    /// Explicit shutdown must kill and reap, not orphan.
    #[cfg(windows)]
    #[test]
    fn shutdown_kills_the_server_process() {
        let (client, pid) = mute_test_client("haru-mcp-shutdown-test");
        assert!(client.is_alive());
        client.shutdown();
        assert!(client.is_stopped());
        assert!(!client.is_alive());
        assert!(client.pid().is_none());
        assert!(
            wait_until_dead(pid),
            "MCP server pid {} survived shutdown",
            pid
        );
        // Idempotent: a second stop must not touch the pid again.
        client.shutdown();
        assert!(!process_alive(pid));
    }

    /// Dropping the last handle is the safety net - dropping the client must
    /// kill the process too, which is what every reload used to leak.
    #[cfg(windows)]
    #[test]
    fn drop_kills_the_server_process() {
        let (client, pid) = mute_test_client("haru-mcp-drop-test");
        drop(client);
        assert!(
            wait_until_dead(pid),
            "MCP server pid {} survived the client drop",
            pid
        );
    }

    /// A stopped client refuses further traffic instead of hanging.
    #[test]
    fn stopped_client_rejects_requests() {
        let (_tx, rx) = sync_channel::<String>(READER_QUEUE_DEPTH);
        let client = McpClient {
            http: None,
            server_name: "haru-mcp-stopped-test".to_string(),
            child: Mutex::new(None),
            next_id: AtomicU64::new(1),
            tools: Mutex::new(Vec::new()),
            stderr: Arc::new(Mutex::new(StderrRing::new(STDERR_RING_LINES))),
            configured_values: Arc::new(Vec::new()),
            frames: Mutex::new(rx),
            notifications: Mutex::new(VecDeque::new()),
            stopped: AtomicBool::new(true),
        };
        assert!(!client.is_alive());
        assert!(client.pid().is_none());
        let err = client
            .call_tool("noop", serde_json::json!({}))
            .expect_err("a stopped client must not reach the wire");
        assert!(err.to_string().contains("is not running"), "{}", err);
        // Dropping an already-stopped client is a no-op, not a panic.
        drop(client);
    }
}
