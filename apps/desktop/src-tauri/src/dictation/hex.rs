//! Hex embedded-service engine for dictation.
//!
//! Hex (<https://github.com/anomalyco/hex>, MIT) is an external local speech
//! engine. HARU does not vendor or link its source: it spawns
//! `hex service --embedded` as a child process and talks to the authenticated
//! loopback HTTP API the service announces on its first stdout line. The
//! child's stdin is the lifetime lease; closing it asks Hex to shut down.
//!
//! The embedded service speaks API 2:
//!
//! ```text
//! {"type":"ready","url":"http://127.0.0.1:<port>","token":"…","apiVersion":"2","pid":…}
//! GET  /health
//! GET  /models
//! POST /models/{id}/prepare?language=en      SSE progress, ends with {"type":"ok"}
//! POST /transcriptions?model=<id>&language=en   audio/wav body
//! ```
//!
//! The embedded helper has no dictation engine of its own, so it does not
//! serve `/streams` (see Hex's `docs/streams.md`). HARU keeps capture in the
//! webview and sends 16 kHz mono PCM16 WAV windows: partials are overlapping
//! VAD windows re-transcribed, the final pass is the complete utterance.
//!
//! Audio lives in memory only, model preparation is explicit (a transcription
//! never starts a download), and the bearer token from the handshake is kept
//! in memory and never logged or serialized.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Mutex as AsyncMutex};

/// Model used when the user has not picked another installed Hex model.
pub const DEFAULT_MODEL: &str = "parakeet_unified_en";
/// Hex's language hint for the English models HARU ships around.
pub const LANGUAGE: &str = "en";

const SETTINGS_FILE: &str = "hex.json";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
const LOCK_TIMEOUT: Duration = Duration::from_secs(30);
const WARM_LOCK_TIMEOUT: Duration = Duration::from_secs(60);
const PREPARE_TIMEOUT: Duration = Duration::from_secs(180);
const MODELS_TIMEOUT: Duration = Duration::from_secs(10);
const CLI_TIMEOUT: Duration = Duration::from_secs(15);
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HANDSHAKE_BYTES: usize = 16 * 1024;
const MAX_CLI_BYTES: usize = 4 * 1024 * 1024;

#[cfg(windows)]
const HEX_BIN: &str = "hex.com";
#[cfg(not(windows))]
const HEX_BIN: &str = "hex";
#[cfg(windows)]
const HEX_EXE: &str = "hex.exe";
#[cfg(not(windows))]
const HEX_EXE: &str = "hex";

// ---------------------------------------------------------------------------
// Settings (HARU-owned; no audio or transcript is ever written here)
// ---------------------------------------------------------------------------

/// HARU's Hex preferences, stored next to the dictation install. `engine`
/// absent means automatic: Hex when its executable is found, built-in
/// Parakeet otherwise.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HexSettings {
    pub engine: Option<String>,
    pub path: Option<String>,
    pub model: Option<String>,
}

impl HexSettings {
    /// Keep only values the engine understands. Unknown engine names fall
    /// back to automatic instead of disabling voice input.
    pub fn normalized(self) -> Self {
        let engine = self.engine.and_then(|value| {
            let value = value.trim().to_ascii_lowercase();
            matches!(value.as_str(), "hex" | "builtin").then_some(value)
        });
        let path = self
            .path
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty() && value.len() <= 1024);
        let model = self
            .model
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty() && value.len() <= 256);
        Self {
            engine,
            path,
            model,
        }
    }
}

pub fn settings_path(root: &Path) -> PathBuf {
    root.join(SETTINGS_FILE)
}

pub fn load_settings(root: &Path) -> HexSettings {
    std::fs::read(settings_path(root))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<HexSettings>(&bytes).ok())
        .unwrap_or_default()
        .normalized()
}

pub fn save_settings(root: &Path, settings: &HexSettings) -> Result<(), String> {
    std::fs::create_dir_all(root)
        .map_err(|error| format!("Could not create {}: {error}", root.display()))?;
    let path = settings_path(root);
    let temporary = path.with_extension("json.part");
    let payload = serde_json::to_vec_pretty(settings)
        .map_err(|error| format!("Could not encode voice settings: {error}"))?;
    std::fs::write(&temporary, payload)
        .map_err(|error| format!("Could not write {}: {error}", temporary.display()))?;
    // Windows rename does not replace an existing file.
    let _ = std::fs::remove_file(&path);
    std::fs::rename(&temporary, &path)
        .map_err(|error| format!("Could not finish {}: {error}", path.display()))
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

/// Hex's per-user data directory. The executable, versions and (on Windows)
/// the local API discovery file live below it.
pub fn data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA").map(|value| PathBuf::from(value).join("hex"))
    }
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir().map(|home| home.join("Library").join("Application Support").join("hex"))
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|home| home.join(".local").join("share")))
            .map(|value| value.join("hex"))
    }
}

/// configured path -> `%APPDATA%\hex\bin\hex.com` -> newest
/// `versions\<v>\hex.exe` -> PATH.
pub fn locate_hex(configured: Option<&str>) -> Option<PathBuf> {
    let roaming = data_dir();
    let path_var = std::env::var_os("PATH");
    locate_hex_in(
        configured.map(Path::new),
        roaming.as_deref(),
        path_var.as_deref(),
    )
}

/// Pure lookup used by [`locate_hex`] and tested with temporary trees.
pub fn locate_hex_in(
    configured: Option<&Path>,
    roaming_hex: Option<&Path>,
    path_var: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(path) = configured {
        if path.is_file() {
            return Some(path.to_path_buf());
        }
    }
    if let Some(base) = roaming_hex {
        let shim = base.join("bin").join(HEX_BIN);
        if shim.is_file() {
            return Some(shim);
        }
        if let Some(executable) = newest_version_exe(base) {
            return Some(executable);
        }
    }
    if let Some(path_var) = path_var {
        for directory in std::env::split_paths(path_var) {
            for name in [HEX_BIN, HEX_EXE, "hex"] {
                let candidate = directory.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn version_dirs(base: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(base.join("versions")) else {
        return Vec::new();
    };
    let mut versions: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            Some((name, entry.path()))
        })
        .collect();
    versions.sort_by(|left, right| compare_versions(&right.0, &left.0));
    versions
}

fn newest_version_exe(base: &Path) -> Option<PathBuf> {
    version_dirs(base).into_iter().find_map(|(_, directory)| {
        let executable = directory.join(HEX_EXE);
        executable.is_file().then_some(executable)
    })
}

fn newest_version_name(base: &Path) -> Option<String> {
    version_dirs(base).into_iter().next().map(|(name, _)| name)
}

/// Numeric-aware comparison so `3.10.0` sorts above `3.9.1`.
pub fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    let left: Vec<&str> = left.split(['.', '-', '+']).collect();
    let right: Vec<&str> = right.split(['.', '-', '+']).collect();
    for index in 0..left.len().max(right.len()) {
        let a = left.get(index).copied().unwrap_or("0");
        let b = right.get(index).copied().unwrap_or("0");
        let ordering = match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(a), Ok(b)) => a.cmp(&b),
            _ => a.cmp(b),
        };
        if ordering != std::cmp::Ordering::Equal {
            return ordering;
        }
    }
    std::cmp::Ordering::Equal
}

fn version_from_path(path: &Path) -> Option<String> {
    let parent = path.parent()?;
    let grandparent = parent.parent()?;
    if grandparent.file_name()? != "versions" {
        return None;
    }
    Some(parent.file_name()?.to_string_lossy().into_owned())
}

/// Cheap version for the status payload (never starts a process): the version
/// directory the executable lives in, or the newest installed version when the
/// path is the console shim under Hex's own data directory.
pub fn version_hint(path: Option<&Path>) -> Option<String> {
    let path = path?;
    if let Some(version) = version_from_path(path) {
        return Some(version);
    }
    let base = data_dir()?;
    path.starts_with(&base)
        .then(|| newest_version_name(&base))
        .flatten()
}

fn parse_version_output(output: &str) -> Option<String> {
    output
        .split_whitespace()
        .find(|part| part.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(|part| part.trim_end_matches(['.', ',']).to_string())
}

// ---------------------------------------------------------------------------
// CLI helpers (`hex model list`, `hex --version`, `hex window show models`)
// ---------------------------------------------------------------------------

struct CliOutput {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn read_bounded(mut reader: impl Read, max: usize) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 16 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if kept.len() < max {
                    let room = max - kept.len();
                    kept.extend_from_slice(&buffer[..read.min(room)]);
                }
            }
        }
    }
    kept
}

fn run_cli(hex: &Path, args: &[&str], timeout: Duration) -> Result<CliOutput, String> {
    let mut command = crate::proc::hidden_cmd_os(hex.as_os_str());
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start Hex: {error}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Hex did not open its output.".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Hex did not open its error output.".to_string())?;
    let stdout_reader = std::thread::spawn(move || read_bounded(stdout, MAX_CLI_BYTES));
    let stderr_reader = std::thread::spawn(move || read_bounded(stderr, MAX_CLI_BYTES));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    match status {
        Some(status) => Ok(CliOutput {
            status,
            stdout,
            stderr,
        }),
        None => Err("Hex did not answer in time.".to_string()),
    }
}

fn first_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(200)
        .collect()
}

fn cli_failure(what: &str, output: &CliOutput) -> String {
    let detail = first_line(&output.stderr);
    if detail.is_empty() {
        format!(
            "{what} failed (exit {}).",
            output.status.code().unwrap_or(-1)
        )
    } else {
        format!("{what} failed: {detail}")
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HexModelInfo {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub selected: bool,
    pub size: String,
    pub languages: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct HexModelCatalog {
    pub path: Option<String>,
    pub version: Option<String>,
    pub models: Vec<HexModelInfo>,
    pub error: Option<String>,
}

/// Parse `hex model list --json` (`{version, status:"models", models:[…]}`).
pub fn parse_model_list(json: &str) -> Result<Vec<HexModelInfo>, String> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|_| "Hex returned an unreadable model list.".to_string())?;
    let models = value
        .get("models")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "Hex returned an unreadable model list.".to_string())?;
    Ok(models
        .iter()
        .filter_map(|model| {
            Some(HexModelInfo {
                id: model.get("id")?.as_str()?.to_string(),
                name: model
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                installed: model
                    .get("installed")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                selected: model
                    .get("selected")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                size: model
                    .get("size")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                languages: model
                    .get("languages")
                    .and_then(serde_json::Value::as_array)
                    .map(|languages| {
                        languages
                            .iter()
                            .filter_map(|language| language.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
            })
        })
        .collect())
}

/// Installed model list and CLI version for the settings card. Spawns the Hex
/// CLI, so the UI calls it only while the card is visible.
pub fn model_catalog(hex: &Path) -> HexModelCatalog {
    let mut catalog = HexModelCatalog {
        path: Some(hex.display().to_string()),
        ..HexModelCatalog::default()
    };
    match run_cli(hex, &["--version"], VERSION_TIMEOUT) {
        Ok(output) if output.status.success() => {
            catalog.version = parse_version_output(&String::from_utf8_lossy(&output.stdout));
        }
        Ok(_) => {}
        Err(error) => {
            catalog.error = Some(error);
            return catalog;
        }
    }
    match run_cli(hex, &["model", "list", "--json"], CLI_TIMEOUT) {
        Ok(output) if output.status.success() || !output.stdout.is_empty() => {
            match parse_model_list(&String::from_utf8_lossy(&output.stdout)) {
                Ok(models) => catalog.models = models,
                Err(error) => catalog.error = Some(error),
            }
        }
        Ok(output) => catalog.error = Some(cli_failure("Listing Hex models", &output)),
        Err(error) => catalog.error = Some(error),
    }
    catalog
}

/// Open Hex's own model manager. This is the one action that may launch Hex:
/// `window show` refuses when it is not running (exit 3), so `start` runs
/// first and then the models pane is shown.
pub fn open_model_manager(hex: &Path) -> Result<(), String> {
    let shown = run_cli(hex, &["window", "show", "models"], CLI_TIMEOUT)?;
    if shown.status.success() {
        return Ok(());
    }
    if shown.status.code() != Some(3) {
        return Err(cli_failure("Opening Hex", &shown));
    }
    let started = run_cli(hex, &["start"], Duration::from_secs(30))?;
    if !started.status.success() {
        return Err(cli_failure("Starting Hex", &started));
    }
    let shown = run_cli(hex, &["window", "show", "models"], CLI_TIMEOUT)?;
    if shown.status.success() {
        Ok(())
    } else {
        Err(cli_failure("Opening Hex", &shown))
    }
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum HexError {
    Cancelled,
    Busy,
    Timeout,
    NotReady(String),
    // Details stay out of the UI; they exist for logs and debugging.
    #[allow(dead_code)]
    Transport(String),
    #[allow(dead_code)]
    Protocol(String),
    Http {
        code: String,
    },
}

impl HexError {
    pub fn is_transport(&self) -> bool {
        matches!(self, Self::Transport(_))
    }

    /// Text safe for the composer: never includes the token, a path or a
    /// transcript. The empty string means "no speech".
    pub fn user_message(&self) -> String {
        match self {
            Self::Cancelled => "Transcription was cancelled.".to_string(),
            Self::Busy => "Dictation is already transcribing.".to_string(),
            Self::Timeout => "The Hex voice engine did not answer in time.".to_string(),
            Self::NotReady(message) => message.clone(),
            Self::Transport(_) => "The Hex voice engine stopped responding. Try again.".to_string(),
            Self::Protocol(_) => "The Hex voice engine sent an unexpected reply.".to_string(),
            Self::Http { code, .. } => match code.as_str() {
                "model-not-ready" | "model-unavailable" | "unknown-model" => {
                    "The Hex speech model is not ready. Open voice settings to install it."
                        .to_string()
                }
                "queue-full" | "stream-busy" => "Dictation is already transcribing.".to_string(),
                "no-speech" => String::new(),
                "unsupported-audio" | "invalid-audio" => {
                    "The recording could not be read by Hex.".to_string()
                }
                "resource-exhausted" | "audio-too-large" | "request-too-large" => {
                    "That recording is too long for the Hex engine.".to_string()
                }
                other => format!("Hex could not transcribe that recording ({other})."),
            },
        }
    }
}

impl std::fmt::Display for HexError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.user_message())
    }
}

impl std::error::Error for HexError {}

fn transport_error(error: reqwest::Error) -> HexError {
    if error.is_timeout() {
        HexError::Timeout
    } else {
        HexError::Transport(error.to_string())
    }
}

// ---------------------------------------------------------------------------
// Embedded service
// ---------------------------------------------------------------------------

struct HexService {
    child: Child,
    stdin: Option<ChildStdin>,
    base_url: String,
    token: String,
    client: reqwest::Client,
}

impl HexService {
    fn spawn(hex: &Path) -> Result<Self, HexError> {
        let mut command = crate::proc::hidden_cmd_os(hex.as_os_str());
        command
            .args(["service", "--embedded"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|error| HexError::Transport(format!("could not start Hex: {error}")))?;
        let stdout = child.stdout.take().ok_or_else(|| {
            HexError::Protocol("Hex did not open its handshake pipe.".to_string())
        })?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| HexError::Protocol("Hex did not open its error pipe.".to_string()))?;
        // Drain stderr so the child can never block on a full pipe. Nothing
        // there is shown to the user or written to HARU's logs.
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut BufReader::new(stderr), &mut std::io::sink());
        });

        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let result = reader
                .by_ref()
                .take(MAX_HANDSHAKE_BYTES as u64)
                .read_line(&mut line)
                .map_err(|error| error.to_string())
                .and_then(|read| {
                    if read == 0 {
                        Err("Hex closed its output before the handshake.".to_string())
                    } else {
                        Ok(line)
                    }
                });
            let _ = sender.send(result);
            // The host never reads stdout after the handshake; drain it so the
            // child can never block on a full pipe.
            let _ = std::io::copy(&mut reader, &mut std::io::sink());
        });

        let handshake = match receiver.recv_timeout(STARTUP_TIMEOUT) {
            Ok(Ok(line)) => line,
            Ok(Err(error)) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(HexError::Transport(format!(
                    "Hex did not announce its service: {error}"
                )));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(HexError::Timeout);
            }
        };

        let endpoint = match decode_handshake(&handshake) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        // The Windows console shim (`hex.com`) forwards to `hex.exe`, so the
        // handshake pid can differ from the shim we spawned. The line still
        // arrives only over our own child's stdout pipe.
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(PREPARE_TIMEOUT)
            .build()
            .map_err(|error| HexError::Transport(error.to_string()))?;
        Ok(Self {
            stdin: child.stdin.take(),
            child,
            base_url: endpoint.0,
            token: endpoint.1,
            client,
        })
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
    async fn decode_response(
        &self,
        response: reqwest::Response,
    ) -> Result<serde_json::Value, HexError> {
        let status = response.status();
        let text = response.text().await.map_err(transport_error)?;
        if status.is_success() {
            if text.trim().is_empty() {
                return Ok(serde_json::Value::Null);
            }
            serde_json::from_str(&text).map_err(|_| HexError::Protocol("invalid JSON".to_string()))
        } else {
            let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            let code = value
                .get("code")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("request-failed")
                .to_string();
            Err(HexError::Http { code })
        }
    }

    async fn models(&self) -> Result<serde_json::Value, HexError> {
        let response = self
            .client
            .get(format!("{}/models", self.base_url))
            .bearer_auth(&self.token)
            .timeout(MODELS_TIMEOUT)
            .send()
            .await
            .map_err(transport_error)?;
        self.decode_response(response).await
    }

    /// Prepare (load or reuse) one installed model. A missing model is
    /// reported, never downloaded: HARU sends the user to Hex for that.
    async fn prepare(&self, model: &str, timeout: Duration) -> Result<(), HexError> {
        let models = self.models().await?;
        let entry = models
            .as_array()
            .and_then(|models| {
                models.iter().find(|entry| {
                    entry.get("id").and_then(serde_json::Value::as_str) == Some(model)
                })
            })
            .ok_or_else(|| {
                HexError::NotReady(format!("Hex does not offer the speech model {model}."))
            })?;
        if entry.get("installed").and_then(serde_json::Value::as_bool) != Some(true) {
            return Err(HexError::NotReady(format!(
                "The Hex speech model {model} is not installed. Open Hex to download it."
            )));
        }

        let response = self
            .client
            .post(format!("{}/models/{model}/prepare", self.base_url))
            .query(&[("language", LANGUAGE)])
            .bearer_auth(&self.token)
            .timeout(timeout)
            .send()
            .await
            .map_err(transport_error)?;
        let status = response.status();
        if !status.is_success() {
            let value: serde_json::Value = response.json().await.unwrap_or_default();
            let code = value
                .get("code")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("request-failed")
                .to_string();
            return Err(HexError::Http { code });
        }
        let mut stream = response.bytes_stream();
        let mut pending = String::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(transport_error)?;
            pending.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(index) = pending.find('\n') {
                let line: String = pending.drain(..=index).collect();
                let Some(data) = line.trim_end().strip_prefix("data:") else {
                    continue;
                };
                let data = data.trim();
                if data.is_empty() {
                    continue;
                }
                let value: serde_json::Value = serde_json::from_str(data)
                    .map_err(|_| HexError::Protocol("invalid preparation event".to_string()))?;
                match value.get("type").and_then(serde_json::Value::as_str) {
                    Some("ok") => return Ok(()),
                    Some("error") => {
                        let code = value
                            .get("error")
                            .and_then(|error| error.get("code"))
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("model-prepare-failed")
                            .to_string();
                        return Err(HexError::Http { code });
                    }
                    _ => {}
                }
            }
        }
        Err(HexError::Protocol(
            "Hex model preparation ended without a result.".to_string(),
        ))
    }

    async fn transcribe(
        &self,
        wav: &[u8],
        model: &str,
        timeout: Duration,
    ) -> Result<String, HexError> {
        let response = self
            .client
            .post(format!("{}/transcriptions", self.base_url))
            .query(&[("model", model), ("language", LANGUAGE)])
            .header(reqwest::header::CONTENT_TYPE, "audio/wav")
            .bearer_auth(&self.token)
            .body(wav.to_vec())
            .timeout(timeout)
            .send()
            .await
            .map_err(transport_error)?;
        let value = self.decode_response(response).await?;
        Ok(value
            .get("transcript")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string())
    }

    /// Close stdin (the lease), give Hex a grace period, then terminate.
    fn shutdown(mut self) {
        self.stdin.take();
        let deadline = Instant::now() + SHUTDOWN_GRACE;
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for HexService {
    fn drop(&mut self) {
        self.stdin.take();
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

/// Validate the one-line handshake. Returns `(base_url, token)`.
fn decode_handshake(line: &str) -> Result<(String, String), HexError> {
    let value: serde_json::Value = serde_json::from_str(line.trim())
        .map_err(|_| HexError::Protocol("Hex sent a malformed startup line.".to_string()))?;
    if value.get("type").and_then(serde_json::Value::as_str) != Some("ready") {
        return Err(HexError::Protocol(
            "Hex sent an unexpected startup line.".to_string(),
        ));
    }
    if value.get("apiVersion").and_then(serde_json::Value::as_str) != Some("2") {
        return Err(HexError::Protocol(
            "This Hex version speaks an unsupported local API.".to_string(),
        ));
    }
    let url = value
        .get("url")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| HexError::Protocol("Hex did not announce a service URL.".to_string()))?;
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| HexError::Protocol("Hex announced an invalid service URL.".to_string()))?;
    if parsed.scheme() != "http"
        || parsed.host_str() != Some("127.0.0.1")
        || parsed.port().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(HexError::Protocol(
            "Hex announced a non-loopback service URL.".to_string(),
        ));
    }
    let token = value
        .get("token")
        .and_then(serde_json::Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| HexError::Protocol("Hex did not announce a service token.".to_string()))?;
    Ok((url.trim_end_matches('/').to_string(), token.to_string()))
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

struct Running {
    path: PathBuf,
    service: HexService,
    prepared: Option<String>,
}

static RUNNING: OnceLock<AsyncMutex<Option<Running>>> = OnceLock::new();
static CANCEL: OnceLock<watch::Sender<u64>> = OnceLock::new();

fn running() -> &'static AsyncMutex<Option<Running>> {
    RUNNING.get_or_init(|| AsyncMutex::new(None))
}

fn cancel_sender() -> &'static watch::Sender<u64> {
    CANCEL.get_or_init(|| watch::channel(0).0)
}

fn cancel_receiver() -> watch::Receiver<u64> {
    cancel_sender().subscribe()
}

/// The process-wide Hex engine: one embedded service, kept warm, one request
/// at a time. It implements the same contract as the in-process Parakeet
/// engine: warm, transcribe/partial, cancel, shutdown.
pub struct HexEngine;

impl HexEngine {
    /// Abort the request currently inside the engine. The HTTP connection is
    /// dropped; Hex may finish native inference internally, but its result is
    /// never delivered.
    pub fn cancel() {
        cancel_sender().send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    /// Load (or reuse) a model. Returns the elapsed milliseconds, 0 when the
    /// service and model were already warm.
    pub async fn warm(path: &Path, model: &str) -> Result<u64, HexError> {
        let started = Instant::now();
        cancellable(async {
            let mut guard = tokio::time::timeout(WARM_LOCK_TIMEOUT, running().lock())
                .await
                .map_err(|_| HexError::Timeout)?;
            ensure_service(&mut guard, path).await?;
            let running = guard
                .as_mut()
                .ok_or_else(|| HexError::Transport("Hex was not started.".to_string()))?;
            if running.prepared.as_deref() == Some(model) {
                return Ok(());
            }
            running.service.prepare(model, PREPARE_TIMEOUT).await?;
            running.prepared = Some(model.to_string());
            Ok::<(), HexError>(())
        })
        .await?;
        Ok(started.elapsed().as_millis() as u64)
    }

    /// Transcribe one 16 kHz mono PCM16 window. Partials never wait: a busy
    /// engine answers [`HexError::Busy`] and the frontend keeps the newest
    /// window only. The final pass waits for the engine and prepares the model
    /// if warmup has not run yet.
    pub async fn transcribe(
        pcm: &[u8],
        path: &Path,
        model: &str,
        partial: bool,
        timeout: Duration,
    ) -> Result<String, HexError> {
        let mut wav = pcm16_wav(pcm);
        let result = cancellable(transcribe_with_retry(&wav, path, model, partial, timeout)).await;
        wav.fill(0);
        result
    }

    /// Close the service and wait for it to exit. Safe to call when nothing is
    /// running.
    pub async fn shutdown() {
        let mut guard = running().lock().await;
        if let Some(running) = guard.take() {
            let _ = tokio::task::spawn_blocking(move || running.service.shutdown()).await;
        }
    }
}

async fn cancellable<F, T>(future: F) -> Result<T, HexError>
where
    F: std::future::Future<Output = Result<T, HexError>>,
{
    let mut receiver = cancel_receiver();
    tokio::select! {
        biased;
        _ = receiver.changed() => Err(HexError::Cancelled),
        result = future => result,
    }
}

async fn ensure_service(guard: &mut Option<Running>, path: &Path) -> Result<(), HexError> {
    let reusable = guard
        .as_mut()
        .map(|running| running.path == path && running.service.alive())
        .unwrap_or(false);
    if reusable {
        return Ok(());
    }
    if let Some(previous) = guard.take() {
        let _ = tokio::task::spawn_blocking(move || previous.service.shutdown()).await;
    }
    let owned = path.to_path_buf();
    let service = tokio::task::spawn_blocking(move || HexService::spawn(&owned))
        .await
        .map_err(|error| HexError::Transport(error.to_string()))??;
    *guard = Some(Running {
        path: path.to_path_buf(),
        service,
        prepared: None,
    });
    Ok(())
}

async fn transcribe_with_retry(
    wav: &[u8],
    path: &Path,
    model: &str,
    partial: bool,
    timeout: Duration,
) -> Result<String, HexError> {
    let mut attempt = 0;
    loop {
        match transcribe_once(wav, path, model, partial, timeout).await {
            // A crashed or restarted helper is replaced once; the audio never
            // reached a reply, so the retry cannot duplicate an insert.
            Err(error) if error.is_transport() && attempt == 0 => {
                attempt += 1;
                invalidate().await;
            }
            result => return result,
        }
    }
}

async fn invalidate() {
    let mut guard = running().lock().await;
    if let Some(running) = guard.take() {
        // A wedged or crashed helper does not deserve the graceful path.
        let _ = tokio::task::spawn_blocking(move || drop(running.service)).await;
    }
}

async fn transcribe_once(
    wav: &[u8],
    path: &Path,
    model: &str,
    partial: bool,
    timeout: Duration,
) -> Result<String, HexError> {
    let mut guard = if partial {
        match running().try_lock() {
            Ok(guard) => guard,
            Err(_) => return Err(HexError::Busy),
        }
    } else {
        tokio::time::timeout(LOCK_TIMEOUT, running().lock())
            .await
            .map_err(|_| HexError::Timeout)?
    };
    ensure_service(&mut guard, path).await?;
    let running = guard
        .as_mut()
        .ok_or_else(|| HexError::Transport("Hex was not started.".to_string()))?;
    if running.prepared.as_deref() != Some(model) {
        if partial {
            return Err(HexError::NotReady(
                "The Hex speech model is still loading.".to_string(),
            ));
        }
        running.service.prepare(model, PREPARE_TIMEOUT).await?;
        running.prepared = Some(model.to_string());
    }
    running.service.transcribe(wav, model, timeout).await
}

/// Wrap PCM16 mono 16 kHz bytes in the smallest valid RIFF/WAVE header. Hex
/// accepts completed WAV uploads only; the header is built here so the
/// webview keeps sending raw PCM.
pub fn pcm16_wav(pcm: &[u8]) -> Vec<u8> {
    let pcm = &pcm[..pcm.len() & !1];
    let data_len = pcm.len() as u32;
    let sample_rate = 16_000u32;
    let channels = 1u16;
    let bits = 16u16;
    let block_align = channels * bits / 8;
    let byte_rate = sample_rate * block_align as u32;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(pcm);
    wav
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock as TestOnceLock;

    static TEST_LOCK: TestOnceLock<std::sync::Mutex<()>> = TestOnceLock::new();

    fn test_guard() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK
            .get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn temp_root(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("haru-hex-test-{name}-{}", uuid::Uuid::new_v4()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn fake_source() -> &'static str {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/fake_hex.rs"
        ))
    }

    fn compiled_fake() -> PathBuf {
        static COMPILED: TestOnceLock<Result<PathBuf, String>> = TestOnceLock::new();
        COMPILED
            .get_or_init(|| {
                let directory = std::env::temp_dir().join("haru-fake-hex-build");
                std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
                let source = directory.join("fake_hex.rs");
                std::fs::write(&source, fake_source()).map_err(|error| error.to_string())?;
                let executable = directory.join(if cfg!(windows) {
                    "fake_hex.exe"
                } else {
                    "fake_hex"
                });
                let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
                let output = crate::proc::hidden_cmd(&rustc)
                    .args(["--edition", "2021", "-o"])
                    .arg(&executable)
                    .arg(&source)
                    .output()
                    .map_err(|error| format!("could not run rustc: {error}"))?;
                if !output.status.success() {
                    return Err(String::from_utf8_lossy(&output.stderr).into_owned());
                }
                Ok(executable)
            })
            .clone()
            .expect("the fake Hex fixture must compile")
    }

    /// Copy the shared fake into a per-test directory with its own scenario.
    fn fake_hex(name: &str, scenario: &[(&str, &str)]) -> PathBuf {
        let directory = temp_root(name);
        let executable = directory.join(if cfg!(windows) { "hex.exe" } else { "hex" });
        std::fs::copy(compiled_fake(), &executable).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let scenario_text = scenario
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(directory.join("scenario.txt"), scenario_text).unwrap();
        executable
    }

    fn speech_pcm() -> Vec<u8> {
        let mut pcm = Vec::new();
        for index in 0..3200 {
            let value = ((index as f64 * 0.2).sin() * 4000.0) as i16;
            pcm.extend_from_slice(&value.to_le_bytes());
        }
        pcm
    }

    async fn transcribe(path: &Path, partial: bool, timeout: Duration) -> Result<String, HexError> {
        HexEngine::transcribe(&speech_pcm(), path, DEFAULT_MODEL, partial, timeout).await
    }

    #[test]
    fn wav_header_describes_16khz_mono_pcm16() {
        let pcm = vec![0u8; 640];
        let wav = pcm16_wav(&pcm);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 640);
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 32_000);
        assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 640);
        assert_eq!(wav.len(), 44 + 640);
        // An odd tail byte is not a whole sample and is dropped.
        assert_eq!(pcm16_wav(&[0u8; 641]).len(), 44 + 640);
    }

    #[test]
    fn settings_round_trip_and_normalize() {
        let root = temp_root("settings");
        assert_eq!(load_settings(&root).engine, None);
        let settings = HexSettings {
            engine: Some(" HEX ".to_string()),
            path: Some("  C:/hex/hex.com  ".to_string()),
            model: Some(" parakeet_unified_en ".to_string()),
        };
        save_settings(&root, &settings.normalized()).unwrap();
        let loaded = load_settings(&root);
        assert_eq!(loaded.engine.as_deref(), Some("hex"));
        assert_eq!(loaded.path.as_deref(), Some("C:/hex/hex.com"));
        assert_eq!(loaded.model.as_deref(), Some("parakeet_unified_en"));

        let bogus = HexSettings {
            engine: Some("cloud".to_string()),
            path: Some("   ".to_string()),
            model: None,
        };
        save_settings(&root, &bogus.normalized()).unwrap();
        let loaded = load_settings(&root);
        assert_eq!(loaded.engine, None);
        assert_eq!(loaded.path, None);
        // A corrupt file falls back to defaults, never to an error that
        // disables voice input.
        std::fs::write(settings_path(&root), b"{not json").unwrap();
        assert_eq!(load_settings(&root).engine, None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn discovery_prefers_configured_then_installed_then_path() {
        let root = temp_root("discovery");
        let configured = root.join("custom").join(HEX_EXE);
        std::fs::create_dir_all(configured.parent().unwrap()).unwrap();
        std::fs::write(&configured, b"x").unwrap();
        let roaming = root.join("roaming");
        let shim = roaming.join("bin").join(HEX_BIN);
        std::fs::create_dir_all(shim.parent().unwrap()).unwrap();
        std::fs::write(&shim, b"x").unwrap();
        let path_dir = root.join("path");
        std::fs::create_dir_all(&path_dir).unwrap();
        let on_path = path_dir.join(HEX_BIN);
        std::fs::write(&on_path, b"x").unwrap();
        let path_var = std::env::join_paths([path_dir.as_path()]).unwrap();

        assert_eq!(
            locate_hex_in(Some(&configured), Some(&roaming), Some(&path_var)),
            Some(configured.clone())
        );
        assert_eq!(
            locate_hex_in(None, Some(&roaming), Some(&path_var)),
            Some(shim)
        );
        assert_eq!(
            locate_hex_in(Some(Path::new("Z:/missing/hex.exe")), None, Some(&path_var)),
            Some(on_path)
        );
        assert_eq!(locate_hex_in(None, None, None), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn newest_version_directory_wins() {
        let root = temp_root("versions");
        for version in ["3.9.1", "3.10.0", "3.8.1"] {
            let directory = root.join("versions").join(version);
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join(HEX_EXE), b"x").unwrap();
        }
        assert_eq!(newest_version_name(&root).as_deref(), Some("3.10.0"));
        assert_eq!(
            version_from_path(&root.join("versions").join("3.9.1").join(HEX_EXE)).as_deref(),
            Some("3.9.1")
        );
        assert_eq!(
            compare_versions("3.10.0", "3.9.9"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            compare_versions("3.8.1", "3.8.1"),
            std::cmp::Ordering::Equal
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn model_list_json_is_parsed() {
        let json = r#"{
          "version": 6,
          "status": "models",
          "models": [
            {"id":"parakeet_unified_en","name":"Parakeet Unified English","languages":["en"],
             "size":"731 MB","installed":true,"selected":true},
            {"id":"parakeet_v3","name":"Parakeet v3","languages":["en","de"],
             "size":"739 MB","installed":false,"selected":false}
          ]
        }"#;
        let models = parse_model_list(json).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "parakeet_unified_en");
        assert!(models[0].installed);
        assert_eq!(models[1].languages, ["en", "de"]);
        assert!(parse_model_list("nonsense").is_err());
    }

    #[test]
    fn handshake_is_validated() {
        let ready = r#"{"type":"ready","url":"http://127.0.0.1:5555","token":"t","apiVersion":"2","pid":7}"#;
        assert_eq!(
            decode_handshake(ready).unwrap(),
            ("http://127.0.0.1:5555".to_string(), "t".to_string())
        );
        assert!(decode_handshake(
            r#"{"type":"ready","url":"http://10.0.0.1:5555","token":"t","apiVersion":"2"}"#
        )
        .is_err());
        assert!(decode_handshake(
            r#"{"type":"ready","url":"http://127.0.0.1:5555","token":"t","apiVersion":"1"}"#
        )
        .is_err());
        assert!(decode_handshake("not json").is_err());
    }

    #[tokio::test]
    async fn service_warms_and_transcribes_windows() {
        let _guard = test_guard();
        let path = fake_hex(
            "warm",
            &[
                ("prepare", "ok"),
                ("transcripts", "hello world|hello world again"),
            ],
        );
        HexEngine::shutdown().await;
        let warm = HexEngine::warm(&path, DEFAULT_MODEL).await.unwrap();
        assert!(warm < 5_000);
        // A second warm reuses the loaded model.
        assert_eq!(HexEngine::warm(&path, DEFAULT_MODEL).await.unwrap(), 0);
        let partial = transcribe(&path, true, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(partial, "hello world");
        let final_text = transcribe(&path, false, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(final_text, "hello world again");
        HexEngine::shutdown().await;
    }

    #[tokio::test]
    async fn missing_model_is_reported_not_downloaded() {
        let _guard = test_guard();
        let path = fake_hex("missing", &[("model_present", "false")]);
        HexEngine::shutdown().await;
        let error = HexEngine::warm(&path, DEFAULT_MODEL).await.unwrap_err();
        assert!(matches!(error, HexError::NotReady(_)));
        assert!(error.user_message().contains("not installed"));
        HexEngine::shutdown().await;
    }

    #[tokio::test]
    async fn cancel_abandons_the_in_flight_window_and_keeps_the_service() {
        let _guard = test_guard();
        let path = fake_hex(
            "cancel",
            &[
                ("prepare", "ok"),
                ("hang_first_ms", "5000"),
                ("transcripts", "slow|fast"),
            ],
        );
        HexEngine::shutdown().await;
        HexEngine::warm(&path, DEFAULT_MODEL).await.unwrap();
        let task = {
            let path = path.clone();
            tokio::spawn(async move { transcribe(&path, false, Duration::from_secs(10)).await })
        };
        tokio::time::sleep(Duration::from_millis(250)).await;
        HexEngine::cancel();
        let result = tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .expect("cancel must resolve the request")
            .unwrap();
        assert!(matches!(result, Err(HexError::Cancelled)), "{result:?}");
        // The next request is a new cancellation scope and succeeds.
        let next = transcribe(&path, false, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(next, "fast");
        HexEngine::shutdown().await;
    }

    #[tokio::test]
    async fn a_hung_request_times_out_without_killing_the_service() {
        let _guard = test_guard();
        let path = fake_hex(
            "timeout",
            &[
                ("prepare", "ok"),
                ("hang_first_ms", "3000"),
                ("transcripts", "slow|fast"),
            ],
        );
        HexEngine::shutdown().await;
        HexEngine::warm(&path, DEFAULT_MODEL).await.unwrap();
        let error = transcribe(&path, false, Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(matches!(error, HexError::Timeout), "{error:?}");
        let next = transcribe(&path, false, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(next, "fast");
        HexEngine::shutdown().await;
    }

    #[tokio::test]
    async fn a_crashed_service_is_restarted_once() {
        let _guard = test_guard();
        let path = fake_hex(
            "crash",
            &[
                ("prepare", "ok"),
                ("crash_after", "1"),
                ("crash_once", "true"),
                ("transcripts", "after restart"),
            ],
        );
        HexEngine::shutdown().await;
        // The first request hits the crash; the retry restarts the helper and
        // succeeds because the crash marker persists in the scenario folder.
        HexEngine::warm(&path, DEFAULT_MODEL).await.unwrap();
        let text = transcribe(&path, false, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(text, "after restart");
        HexEngine::shutdown().await;
    }

    #[tokio::test]
    async fn a_bad_engine_path_fails_cleanly() {
        let _guard = test_guard();
        HexEngine::shutdown().await;
        let error = HexEngine::warm(Path::new("Z:/does/not/exist/hex.exe"), DEFAULT_MODEL)
            .await
            .unwrap_err();
        assert!(matches!(error, HexError::Transport(_)), "{error:?}");
    }

    #[test]
    fn model_catalog_reads_the_fake_cli() {
        let _guard = test_guard();
        let path = fake_hex("catalog", &[("model_present", "true")]);
        let catalog = model_catalog(&path);
        assert!(catalog.error.is_none(), "{:?}", catalog.error);
        assert_eq!(catalog.version.as_deref(), Some("3.8.1"));
        assert_eq!(catalog.models.len(), 1);
        assert_eq!(catalog.models[0].id, "parakeet_unified_en");
        assert!(catalog.models[0].installed);
    }
}
