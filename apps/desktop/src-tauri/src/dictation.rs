//! Local, focused-app dictation.
//!
//! The webview captures 16 kHz mono PCM. Live partials run on VAD-gated
//! windows while the user speaks; the final pass runs on the complete
//! utterance. Two local engines implement the same contract:
//!
//! - **Hex** (preferred when installed): the embedded Hex service, an
//!   external MIT-licensed local engine spoken to over an authenticated
//!   loopback HTTP API (see [`hex`]).
//! - **Built-in Parakeet**: the int8 NeMo transducer export of
//!   `nvidia/parakeet-unified-en-0.6b` (encoder/decoder/joiner ONNX + tokens)
//!   driven by the pinned sherpa-onnx runtime loaded in-process (see
//!   [`sherpa`]).
//!
//! Both exports are offline-only, so neither pass is true streaming
//! inference: windows are what make partials possible. There is no cloud
//! fallback and no Web Speech path. Engine paths come from HARU's own settings
//! (never a renderer-supplied path at request time), and every built-in
//! artifact is an explicit, SHA-256-pinned, user-initiated download. Audio
//! lives in memory and is never written to disk.

mod hex;
mod sherpa;

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use bzip2_rs::DecoderReader;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::Emitter;
use tokio::sync::Mutex;

const ENGINE_NAME: &str = "sherpa-onnx";
const ENGINE_VERSION: &str = "2.0.3";
const MODEL_NAME: &str = "Parakeet Unified EN 0.6B";
const MODEL_QUANTIZATION: &str = "int8";

const RUNTIME_ARCHIVE_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.3/sherpa-onnx-v2.0.3-win-x64-shared-MT-Release-no-tts.tar.bz2";
const RUNTIME_ARCHIVE_BYTES: u64 = 30_850_705;
const RUNTIME_ARCHIVE_SHA256: &str =
    "e1536db1fcd1dde829f3cf26dfdbf60909aee6984983f6cd16b03b1352ac43fc";

const MODEL_ARCHIVE_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-unified-en-0.6b-int8-non-streaming.tar.bz2";
const MODEL_ARCHIVE_BYTES: u64 = 501_350_460;
const MODEL_ARCHIVE_SHA256: &str =
    "99f63605b3a85a54c250c0869670a687b7d6598a47bf2421515e1f839a76e150";
const MODEL_DIR: &str = "parakeet";
const RUNTIME_DIR: &str = "sherpa";

struct ModelArtifact {
    file: &'static str,
    bytes: u64,
    sha256: &'static str,
}

const MODEL_ARTIFACTS: &[ModelArtifact] = &[
    ModelArtifact {
        file: "encoder.int8.onnx",
        bytes: 654_040_552,
        sha256: "6716910b7a0833997fec7a410494c995d70124001a0e9b66d6370d6aced577e0",
    },
    ModelArtifact {
        file: "decoder.int8.onnx",
        bytes: 7_257_753,
        sha256: "a5e223392c90e75f8144cdb5eb95af7625db389e39edef2bd1a9c872b3298fe6",
    },
    ModelArtifact {
        file: "joiner.int8.onnx",
        bytes: 1_735_860,
        sha256: "869f43f7d24595c55581ad3bf249a935fb8a71389fbdaa7504b9f46f93140f8a",
    },
    ModelArtifact {
        file: "tokens.txt",
        bytes: 8_952,
        sha256: "dc0b4584ab2e4ddbf888425c076c61b736e7356a015250db7d307e6f1a8188ff",
    },
];

/// Runtime files installed from the pinned archive: (suffix inside the
/// archive, installed name). Everything lands in one directory because the
/// Windows loader resolves the DLLs next to the loaded C API.
const RUNTIME_FILES: &[(&str, &str)] = &[
    ("bin/onnxruntime.dll", "onnxruntime.dll"),
    (
        "bin/onnxruntime_providers_shared.dll",
        "onnxruntime_providers_shared.dll",
    ),
    ("lib/sherpa-onnx-c-api.dll", "sherpa-onnx-c-api.dll"),
    ("lib/sherpa-onnx-cxx-api.dll", "sherpa-onnx-cxx-api.dll"),
];

const SAMPLE_RATE: u32 = 16_000;
const MAX_UTTERANCE_BYTES: usize = (SAMPLE_RATE as usize) * 2 * 60;
const MIN_UTTERANCE_BYTES: usize = (SAMPLE_RATE as usize) * 2 * 350 / 1000;
// A live window is one VAD-gated slice from the frontend, not a whole take.
const MIN_PARTIAL_BYTES: usize = (SAMPLE_RATE as usize) * 2 * 200 / 1000;
const MAX_PARTIAL_BYTES: usize = (SAMPLE_RATE as usize) * 2 * 5;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(3600);
const PARTIAL_TIMEOUT: Duration = Duration::from_secs(30);
const FINAL_TIMEOUT: Duration = Duration::from_secs(120);

static TRANSCRIBE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static SETUP_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static CANCELLED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Serialize)]
pub struct DictationStatus {
    pub engine: &'static str,
    pub engine_version: String,
    pub model_name: String,
    pub quantization: &'static str,
    pub ready: bool,
    pub runtime_present: bool,
    pub model_present: bool,
    pub setup_supported: bool,
    pub capture_supported: bool,
    pub privacy: &'static str,
    pub install_dir: String,
    pub engine_path: Option<String>,
    pub model_path: String,
    pub model_download_bytes: u64,
    pub reason: Option<&'static str>,
    pub partial_enabled: bool,
    pub ghost_text_enabled: bool,
    pub mic_device: Option<String>,
    pub shortcut: String,
    pub legacy_whisper_bytes: u64,
    /// Persisted engine choice: `auto`, `hex` or `builtin`.
    pub engine_choice: &'static str,
    /// What `auto` resolved to right now.
    pub active_engine: &'static str,
    /// The built-in Parakeet runtime and model are both usable.
    pub builtin_ready: bool,
    pub hex_available: bool,
    pub hex_path: Option<String>,
    pub hex_version: Option<String>,
    pub hex_model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictationSettings {
    pub partial_enabled: bool,
    pub ghost_text_enabled: bool,
    pub mic_device: Option<String>,
    pub shortcut: String,
    /// `auto` (default), `hex` or `builtin`.
    pub engine: String,
    /// Optional Hex executable override; empty means auto-detect.
    pub hex_path: Option<String>,
    /// Hex model id used for windows and the final pass.
    pub hex_model: String,
}

impl Default for DictationSettings {
    fn default() -> Self {
        Self {
            // Live partials are the point of this feature; the toggle exists
            // so a slow machine can fall back to one final pass.
            partial_enabled: true,
            ghost_text_enabled: true,
            mic_device: None,
            shortcut: "Ctrl+Shift+Space".to_string(),
            engine: "auto".to_string(),
            hex_path: None,
            hex_model: hex::DEFAULT_MODEL.to_string(),
        }
    }
}

/// The renderer may only change these values; anything else is ignored and the
/// stored settings are returned.
#[derive(Debug, Clone, Deserialize)]
pub struct DictationSettingsPatch {
    pub partial_enabled: Option<bool>,
    pub ghost_text_enabled: Option<bool>,
    pub mic_device: Option<Option<String>>,
    pub shortcut: Option<String>,
    pub engine: Option<String>,
    /// Empty string clears an override.
    pub hex_path: Option<String>,
    /// Empty string returns to the default model.
    pub hex_model: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DictationTranscript {
    pub text: String,
    pub duration_ms: u64,
    pub no_speech: bool,
    pub engine: &'static str,
    pub latency_ms: u64,
}

/// One live partial. `take` scopes it to a single recording so a late event
/// from a cancelled take can never overwrite the next one.
#[derive(Debug, Clone, Serialize)]
pub struct DictationPartial {
    pub take: u64,
    pub seq: u64,
    pub text: String,
    pub latency_ms: u64,
    pub dropped: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DictationWarmup {
    pub warmed: bool,
    pub warmup_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
struct SetupProgress {
    stage: &'static str,
    received: u64,
    total: u64,
}

pub fn dictation_root() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".haru")
        .join("dictation")
}

fn runtime_bin_dir_at(root: &Path) -> PathBuf {
    root.join(RUNTIME_DIR).join("bin")
}

fn engine_library_at(root: &Path) -> PathBuf {
    runtime_bin_dir_at(root).join("sherpa-onnx-c-api.dll")
}

fn model_dir_at(root: &Path) -> PathBuf {
    root.join(MODEL_DIR)
}

fn model_file_at(root: &Path, file: &str) -> PathBuf {
    model_dir_at(root).join(file)
}

fn runtime_ready_at(root: &Path) -> bool {
    RUNTIME_FILES
        .iter()
        .all(|(_, name)| runtime_bin_dir_at(root).join(name).is_file())
}

fn model_present_at(root: &Path) -> bool {
    MODEL_ARTIFACTS
        .iter()
        .all(|artifact| model_file_at(root, artifact.file).is_file())
}

/// Cheap status check: sizes only. SHA-256 is verified when a file is
/// installed, never on every render.
fn model_valid_at(root: &Path) -> bool {
    MODEL_ARTIFACTS.iter().all(|artifact| {
        std::fs::metadata(model_file_at(root, artifact.file))
            .map(|meta| meta.len() == artifact.bytes)
            .unwrap_or(false)
    })
}

fn setup_supported() -> bool {
    cfg!(all(target_os = "windows", target_arch = "x86_64"))
}

/// Capture is wired for WebView2 (Windows) and WKWebView (macOS). WebKitGTK
/// needs a separate media-stream permission handler that this build does not
/// install, so it is gated instead of pretending the mic works there.
fn capture_supported() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

fn settings_from_config(config: &crate::config::AppConfig) -> DictationSettings {
    let defaults = DictationSettings::default();
    DictationSettings {
        partial_enabled: config
            .dictation_partial_enabled
            .unwrap_or(defaults.partial_enabled),
        ghost_text_enabled: config
            .dictation_ghost_text
            .unwrap_or(defaults.ghost_text_enabled),
        mic_device: config.dictation_mic_device.clone(),
        shortcut: config
            .dictation_shortcut
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(defaults.shortcut),
        engine: defaults.engine,
        hex_path: defaults.hex_path,
        hex_model: defaults.hex_model,
    }
}

/// Config-backed live settings merged with HARU's Hex preferences.
pub fn settings() -> DictationSettings {
    let mut settings = settings_from_config(&crate::config::load());
    let hex = hex::load_settings(&dictation_root());
    settings.engine = hex.engine.unwrap_or_else(|| "auto".to_string());
    settings.hex_path = hex.path;
    settings.hex_model = hex.model.unwrap_or_else(|| hex::DEFAULT_MODEL.to_string());
    settings
}

fn resolve_engine(choice: &str, hex_available: bool) -> &'static str {
    match choice {
        "hex" => "hex",
        "builtin" => "builtin",
        // Automatic: Hex when installed, otherwise the built-in engine.
        _ => {
            if hex_available {
                "hex"
            } else {
                "builtin"
            }
        }
    }
}

/// Size of the pre-Parakeet whisper.cpp install, if any. It is never deleted
/// automatically: the Settings card offers an explicit cleanup action.
fn legacy_whisper_bytes_at(root: &Path) -> u64 {
    let mut total = 0u64;
    let bin = root.join("bin");
    if let Ok(entries) = std::fs::read_dir(&bin) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name == "whisper-cli.exe" || name == "whisper.dll" || name.starts_with("ggml") {
                total = total.saturating_add(entry.metadata().map(|meta| meta.len()).unwrap_or(0));
            }
        }
    }
    let models = root.join("models");
    if let Ok(entries) = std::fs::read_dir(&models) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.starts_with("ggml-") && name.ends_with(".bin") {
                total = total.saturating_add(entry.metadata().map(|meta| meta.len()).unwrap_or(0));
            }
        }
    }
    total
}

fn status_at(root: &Path, settings: DictationSettings) -> DictationStatus {
    let runtime_present = runtime_ready_at(root);
    let model_present = model_present_at(root);
    let model_valid = model_valid_at(root);
    let capture = capture_supported();
    let builtin_ready = capture && runtime_present && model_valid;

    let hex_path = hex::locate_hex(settings.hex_path.as_deref());
    let hex_available = hex_path.is_some();
    let active = resolve_engine(&settings.engine, hex_available);

    let reason = if !capture {
        Some("unsupported_platform")
    } else if active == "hex" {
        if !hex_available {
            Some("hex_missing")
        } else {
            None
        }
    } else if !runtime_present {
        Some("runtime_missing")
    } else if !model_present {
        Some("model_missing")
    } else if !model_valid {
        Some("model_invalid")
    } else {
        None
    };

    let engine_version = if active == "hex" {
        hex::version_hint(
            hex_path
                .as_deref()
                .or(settings.hex_path.as_deref().map(Path::new)),
        )
        .unwrap_or_default()
    } else {
        ENGINE_VERSION.to_string()
    };
    let model_name = if active == "hex" {
        format!("Hex · {}", settings.hex_model)
    } else {
        MODEL_NAME.to_string()
    };
    let quantization = if active == "hex" {
        "gguf"
    } else {
        MODEL_QUANTIZATION
    };
    let hex_version = hex::version_hint(hex_path.as_deref());
    // Model path and download size always describe the built-in Parakeet
    // install so its settings card stays truthful while Hex is active; Hex's
    // own paths travel in the hex_* fields.
    let model_path = model_dir_at(root).display().to_string();

    DictationStatus {
        engine: if active == "hex" { "hex" } else { ENGINE_NAME },
        engine_version,
        model_name,
        quantization,
        ready: reason.is_none(),
        runtime_present,
        model_present,
        setup_supported: setup_supported(),
        capture_supported: capture,
        privacy: "local",
        install_dir: root.display().to_string(),
        engine_path: if active == "hex" {
            hex_path.as_ref().map(|path| path.display().to_string())
        } else {
            runtime_present.then(|| engine_library_at(root).display().to_string())
        },
        model_path,
        model_download_bytes: MODEL_ARCHIVE_BYTES,
        reason,
        partial_enabled: settings.partial_enabled,
        ghost_text_enabled: settings.ghost_text_enabled,
        mic_device: settings.mic_device,
        shortcut: settings.shortcut,
        legacy_whisper_bytes: legacy_whisper_bytes_at(root),
        engine_choice: match settings.engine.as_str() {
            "hex" => "hex",
            "builtin" => "builtin",
            _ => "auto",
        },
        active_engine: active,
        builtin_ready,
        hex_available,
        hex_path: hex_path.map(|path| path.display().to_string()),
        hex_version,
        hex_model: settings.hex_model,
    }
}

pub fn status() -> DictationStatus {
    status_at(&dictation_root(), settings())
}

fn setup_error(status: &DictationStatus) -> String {
    match status.reason {
        Some("hex_missing") => {
            "Hex is selected as the voice engine but was not found. Install Hex, point HARU at it, or switch to the built-in engine."
                .to_string()
        }
        Some("runtime_missing") => {
            "Voice input needs the local Parakeet runtime. Open the mic menu to set it up."
                .to_string()
        }
        Some("model_missing") | Some("model_invalid") => {
            "Voice input needs the Parakeet speech model. Open the mic menu to set it up."
                .to_string()
        }
        _ => "Voice input is not ready on this device.".to_string(),
    }
}

#[tauri::command]
pub fn dictation_status() -> DictationStatus {
    status()
}

#[tauri::command]
pub async fn dictation_save_settings(
    settings: DictationSettingsPatch,
) -> Result<DictationSettings, String> {
    let mut config = crate::config::load();
    if let Some(value) = settings.partial_enabled {
        config.dictation_partial_enabled = Some(value);
    }
    if let Some(value) = settings.ghost_text_enabled {
        config.dictation_ghost_text = Some(value);
    }
    if let Some(value) = settings.mic_device {
        config.dictation_mic_device = value.filter(|device| !device.trim().is_empty());
    }
    if let Some(value) = settings.shortcut {
        let shortcut = value.trim();
        if !shortcut.is_empty() {
            config.dictation_shortcut = Some(shortcut.to_string());
        }
    }
    crate::config::write_config(&config)
        .map_err(|error| format!("Could not save dictation settings: {error}"))?;

    let root = dictation_root();
    let mut hex_settings = hex::load_settings(&root);
    let mut switched_to_builtin = false;
    if let Some(engine) = settings.engine {
        let engine = engine.trim().to_ascii_lowercase();
        match engine.as_str() {
            "auto" => hex_settings.engine = None,
            "hex" => hex_settings.engine = Some("hex".to_string()),
            "builtin" => {
                hex_settings.engine = Some("builtin".to_string());
                switched_to_builtin = true;
            }
            _ => return Err("Unknown voice engine.".to_string()),
        }
    }
    if let Some(path) = settings.hex_path {
        let path = path.trim();
        hex_settings.path = (!path.is_empty()).then(|| path.to_string());
    }
    if let Some(model) = settings.hex_model {
        let model = model.trim();
        hex_settings.model = (!model.is_empty()).then(|| model.to_string());
    }
    hex::save_settings(&root, &hex_settings)?;
    if switched_to_builtin {
        hex::HexEngine::shutdown().await;
    }
    Ok(crate::dictation::settings())
}

fn emit_progress(app: &tauri::AppHandle, stage: &'static str, received: u64, total: u64) {
    let _ = app.emit(
        "dictation.setup.progress",
        SetupProgress {
            stage,
            received,
            total,
        },
    );
}

/// Explicit, one-time install of the runtime and model. Nothing is downloaded
/// until the user presses the button; every artifact is SHA-256 pinned.
#[tauri::command]
pub async fn dictation_setup(app: tauri::AppHandle) -> Result<DictationStatus, String> {
    let root = dictation_root();
    install(&app, &root, false).await?;
    Ok(status())
}

/// Re-download both packages even when they look present (repair / update).
#[tauri::command]
pub async fn dictation_update(app: tauri::AppHandle) -> Result<DictationStatus, String> {
    let root = dictation_root();
    install(&app, &root, true).await?;
    Ok(status())
}

/// Explicit remove. The confirmation lives in the UI; this command is the
/// action the user confirmed, and it removes only HARU's own dictation files.
#[tauri::command]
pub async fn dictation_remove() -> Result<DictationStatus, String> {
    let root = dictation_root();
    sherpa::reset();
    for dir in [model_dir_at(&root), root.join(RUNTIME_DIR)] {
        if dir.exists() {
            std::fs::remove_dir_all(&dir)
                .map_err(|error| format!("Could not remove {}: {error}", dir.display()))?;
        }
    }
    Ok(status())
}

/// The explicit cleanup action for a pre-Parakeet whisper.cpp install. Never
/// runs automatically; the Settings card shows the size first.
#[tauri::command]
pub async fn dictation_remove_legacy_whisper() -> Result<DictationStatus, String> {
    let root = dictation_root();
    let bin = root.join("bin");
    if let Ok(entries) = std::fs::read_dir(&bin) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name == "whisper-cli.exe" || name == "whisper.dll" || name.starts_with("ggml") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let models = root.join("models");
    if let Ok(entries) = std::fs::read_dir(&models) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name.starts_with("ggml-") && name.ends_with(".bin") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    Ok(status())
}

async fn install(app: &tauri::AppHandle, root: &Path, force: bool) -> Result<(), String> {
    let lock = SETUP_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = lock
        .try_lock()
        .map_err(|_| "Voice setup is already running.".to_string())?;

    if !setup_supported() {
        return Err(format!(
            "Automatic voice setup is not available on this platform. Place the official sherpa-onnx {} Windows x64 runtime and the Parakeet int8 model under {}.",
            ENGINE_VERSION,
            root.display()
        ));
    }

    std::fs::create_dir_all(root)
        .map_err(|error| format!("Could not create {}: {error}", root.display()))?;

    if force || !runtime_ready_at(root) {
        download_runtime(app, root).await?;
    }
    if force || !model_valid_at(root) {
        download_model(app, root).await?;
    }
    // A warm recognizer holds the old files open; drop it so the next warmup
    // loads what was just installed.
    sherpa::reset();
    emit_progress(app, "done", 0, 0);
    Ok(())
}

async fn download_runtime(app: &tauri::AppHandle, root: &Path) -> Result<(), String> {
    let archive = root.join("sherpa-runtime.tar.bz2.part");
    let _ = std::fs::remove_file(&archive);
    download_to(
        app,
        RUNTIME_ARCHIVE_URL,
        &archive,
        RUNTIME_ARCHIVE_SHA256,
        Some(RUNTIME_ARCHIVE_BYTES),
        RUNTIME_ARCHIVE_BYTES,
        "runtime",
    )
    .await?;
    emit_progress(app, "verify", 0, 0);
    let bin_dir = runtime_bin_dir_at(root);
    std::fs::create_dir_all(&bin_dir)
        .map_err(|error| format!("Could not create {}: {error}", bin_dir.display()))?;
    let result = extract_runtime(&archive, &bin_dir);
    let _ = std::fs::remove_file(&archive);
    result?;
    if !runtime_ready_at(root) {
        return Err(
            "The runtime package did not contain the required sherpa-onnx files.".to_string(),
        );
    }
    Ok(())
}

fn extract_runtime(archive: &Path, bin_dir: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive)
        .map_err(|error| format!("Could not open the downloaded runtime: {error}"))?;
    let reader = DecoderReader::new(std::io::BufReader::with_capacity(64 * 1024, file));
    let mut tar = tar::Archive::new(reader);
    let mut found = vec![false; RUNTIME_FILES.len()];
    let entries = tar
        .entries()
        .map_err(|error| format!("The runtime package is not a readable archive: {error}"))?;
    for entry in entries {
        let mut entry =
            entry.map_err(|error| format!("Could not read the runtime package: {error}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry
            .path()
            .map_err(|error| format!("The runtime package has an unsafe path: {error}"))?
            .to_string_lossy()
            .replace('\\', "/");
        let Some((index, (_, name))) = RUNTIME_FILES
            .iter()
            .enumerate()
            .find(|(_, (source, _))| path.ends_with(source))
        else {
            continue;
        };
        let destination = bin_dir.join(name);
        write_entry(&mut entry, &destination)?;
        found[index] = true;
    }
    if let Some((source, _)) = RUNTIME_FILES
        .iter()
        .zip(found.iter())
        .find(|(_, ok)| !**ok)
        .map(|(file, _)| file)
    {
        return Err(format!("The runtime package is missing {source}."));
    }
    Ok(())
}

async fn download_model(app: &tauri::AppHandle, root: &Path) -> Result<(), String> {
    let archive = root.join("parakeet-model.tar.bz2.part");
    let _ = std::fs::remove_file(&archive);
    download_to(
        app,
        MODEL_ARCHIVE_URL,
        &archive,
        MODEL_ARCHIVE_SHA256,
        Some(MODEL_ARCHIVE_BYTES),
        MODEL_ARCHIVE_BYTES,
        "model",
    )
    .await?;
    emit_progress(app, "verify", 0, 0);
    let model_dir = model_dir_at(root);
    std::fs::create_dir_all(&model_dir)
        .map_err(|error| format!("Could not create {}: {error}", model_dir.display()))?;
    let result = extract_model(&archive, &model_dir);
    let _ = std::fs::remove_file(&archive);
    result
}

fn extract_model(archive: &Path, model_dir: &Path) -> Result<(), String> {
    let file = std::fs::File::open(archive)
        .map_err(|error| format!("Could not open the downloaded model: {error}"))?;
    let reader = DecoderReader::new(std::io::BufReader::with_capacity(64 * 1024, file));
    let mut tar = tar::Archive::new(reader);
    let mut found = vec![false; MODEL_ARTIFACTS.len()];
    let entries = tar
        .entries()
        .map_err(|error| format!("The model package is not a readable archive: {error}"))?;
    for entry in entries {
        let mut entry =
            entry.map_err(|error| format!("Could not read the model package: {error}"))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry
            .path()
            .map_err(|error| format!("The model package has an unsafe path: {error}"))?
            .to_string_lossy()
            .replace('\\', "/");
        let Some((index, artifact)) = MODEL_ARTIFACTS
            .iter()
            .enumerate()
            .find(|(_, artifact)| path.ends_with(artifact.file))
        else {
            continue;
        };
        let destination = model_dir.join(artifact.file);
        write_entry(&mut entry, &destination)?;
        found[index] = true;
    }
    for (index, artifact) in MODEL_ARTIFACTS.iter().enumerate() {
        if !found[index] {
            return Err(format!("The model package is missing {}.", artifact.file));
        }
        let path = model_dir.join(artifact.file);
        let meta = std::fs::metadata(&path)
            .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
        if meta.len() != artifact.bytes {
            let _ = std::fs::remove_file(&path);
            return Err(format!(
                "{} has the wrong size and was rejected.",
                artifact.file
            ));
        }
        let digest = sha256_file(&path)?;
        if !digest.eq_ignore_ascii_case(artifact.sha256) {
            let _ = std::fs::remove_file(&path);
            return Err(format!(
                "{} failed SHA-256 verification and was rejected.",
                artifact.file
            ));
        }
    }
    Ok(())
}

fn write_entry<R: std::io::Read>(entry: &mut R, destination: &Path) -> Result<(), String> {
    let temporary = destination.with_extension("part");
    let mut output = std::fs::File::create(&temporary)
        .map_err(|error| format!("Could not write {}: {error}", temporary.display()))?;
    std::io::copy(entry, &mut output)
        .map_err(|error| format!("Could not extract {}: {error}", destination.display()))?;
    std::io::Write::flush(&mut output)
        .map_err(|error| format!("Could not flush {}: {error}", destination.display()))?;
    drop(output);
    let _ = std::fs::remove_file(destination);
    std::fs::rename(&temporary, destination)
        .map_err(|error| format!("Could not finish {}: {error}", destination.display()))
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| format!("Could not open {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(::hex::encode(hasher.finalize()))
}

async fn download_to(
    app: &tauri::AppHandle,
    url: &str,
    destination: &Path,
    expected_sha256: &str,
    expected_size: Option<u64>,
    max_bytes: u64,
    stage: &'static str,
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("haru-dictation/", env!("CARGO_PKG_VERSION")))
        .timeout(DOWNLOAD_TIMEOUT)
        .build()
        .map_err(|error| format!("Could not prepare the download: {error}"))?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("Could not download the voice files: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "The voice file download failed with HTTP {}.",
            response.status()
        ));
    }
    let declared = response.content_length().unwrap_or(0);
    if declared > max_bytes {
        return Err("The voice file download is larger than expected; it was stopped.".to_string());
    }

    let mut file = tokio::fs::File::create(destination)
        .await
        .map_err(|error| format!("Could not write {}: {error}", destination.display()))?;
    let mut hasher = Sha256::new();
    let mut received = 0u64;
    let mut last_emit = Instant::now();
    let mut stream = response.bytes_stream();

    while let Some(chunk) = stream.next().await {
        let chunk =
            chunk.map_err(|error| format!("The voice file download was interrupted: {error}"))?;
        received = received.saturating_add(chunk.len() as u64);
        if received > max_bytes {
            drop(file);
            let _ = std::fs::remove_file(destination);
            return Err(
                "The voice file download exceeded its size limit; it was stopped.".to_string(),
            );
        }
        hasher.update(&chunk);
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
            .await
            .map_err(|error| format!("Could not save the voice file: {error}"))?;
        // One update per second keeps the progress UI readable and avoids a
        // screen reader announcing every network chunk.
        if last_emit.elapsed() >= Duration::from_secs(1) {
            emit_progress(app, stage, received, declared);
            last_emit = Instant::now();
        }
    }
    tokio::io::AsyncWriteExt::flush(&mut file)
        .await
        .map_err(|error| format!("Could not finish saving the voice file: {error}"))?;
    drop(file);
    emit_progress(app, stage, received, declared);

    if let Some(expected) = expected_size {
        if received != expected {
            let _ = std::fs::remove_file(destination);
            return Err(format!(
                "The voice file download was incomplete ({received} of {expected} bytes). Nothing was installed."
            ));
        }
    }
    let digest = ::hex::encode(hasher.finalize());
    if !digest.eq_ignore_ascii_case(expected_sha256) {
        let _ = std::fs::remove_file(destination);
        return Err(
            "The voice file failed SHA-256 verification. Nothing was installed.".to_string(),
        );
    }
    Ok(())
}

/// PCM16 little-endian bytes from the webview to the float samples the C API
/// takes. The input is zeroed by the caller once this copy exists.
fn pcm16_to_f32(pcm: &[u8]) -> Vec<f32> {
    pcm.chunks_exact(2)
        .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0)
        .collect()
}

/// Digital silence makes an ASR model hallucinate words. Reject an utterance
/// before running inference when there is no usable signal. The threshold is
/// deliberately low: AGC is requested during capture, and quiet-but-real
/// speech must still reach the model.
fn pcm_has_speech(pcm: &[u8]) -> bool {
    if pcm.len() < 2 {
        return false;
    }
    let mut peak = 0i32;
    let mut sum = 0f64;
    let mut count = 0u64;
    for chunk in pcm.chunks_exact(2) {
        let sample = i16::from_le_bytes([chunk[0], chunk[1]]) as i32;
        peak = peak.max(sample.abs());
        sum += (sample as f64) * (sample as f64);
        count += 1;
    }
    let rms = (sum / count.max(1) as f64).sqrt();
    peak >= 1200 && rms >= 700.0
}

fn normalize_transcript(raw: &str) -> String {
    let text = raw
        .replace('\0', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        return text;
    }
    let bracketed = (text.starts_with('[') && text.ends_with(']'))
        || (text.starts_with('(') && text.ends_with(')'));
    if bracketed {
        return String::new();
    }
    let lower = text.to_ascii_lowercase();
    let marker = lower.trim_matches(|c: char| c == '[' || c == ']' || c == '(' || c == ')');
    if matches!(
        marker,
        "blank_audio" | "silence" | "music" | "noise" | "sound" | "inaudible"
    ) {
        return String::new();
    }
    if !text.chars().any(|c| c.is_alphanumeric()) {
        return String::new();
    }
    text
}

#[tauri::command]
pub fn dictation_cancel() {
    CANCELLED.store(true, Ordering::SeqCst);
    hex::HexEngine::cancel();
}

/// Warm the active engine once (single-flight) and report how long it took.
/// The UI keeps this off the critical path: hover/focus starts it, and the
/// first partial simply appears when it is ready.
#[tauri::command]
pub async fn dictation_warm() -> DictationWarmup {
    let current = status();
    if !current.ready {
        return DictationWarmup {
            warmed: false,
            warmup_ms: 0,
        };
    }
    let settings = settings();
    let started = Instant::now();
    let warmed = if current.active_engine == "hex" {
        match hex::locate_hex(settings.hex_path.as_deref()) {
            Some(path) => hex::HexEngine::warm(&path, &settings.hex_model)
                .await
                .is_ok(),
            None => false,
        }
    } else {
        let root = dictation_root();
        let runtime = runtime_bin_dir_at(&root);
        let model = model_dir_at(&root);
        tauri::async_runtime::spawn_blocking(move || sherpa::warm(&runtime, &model))
            .await
            .map(|result| result.is_ok())
            .unwrap_or(false)
            && sherpa::is_warm()
    };
    DictationWarmup {
        warmed,
        warmup_ms: started.elapsed().as_millis() as u64,
    }
}

/// Run one inference on the active engine, serialized against every other
/// dictation inference.
async fn decode(pcm: &mut Vec<u8>, partial: bool, timeout: Duration) -> Result<String, String> {
    if CANCELLED.load(Ordering::SeqCst) {
        pcm.fill(0);
        return Err("Transcription was cancelled.".to_string());
    }
    let settings = settings();
    let hex_path = hex::locate_hex(settings.hex_path.as_deref());
    if resolve_engine(&settings.engine, hex_path.is_some()) == "hex" {
        let Some(path) = hex_path else {
            pcm.fill(0);
            return Err(setup_error(&status()));
        };
        let result =
            hex::HexEngine::transcribe(pcm, &path, &settings.hex_model, partial, timeout).await;
        pcm.fill(0);
        if CANCELLED.load(Ordering::SeqCst) {
            return Err("Transcription was cancelled.".to_string());
        }
        return match result {
            Ok(text) => Ok(text),
            // A busy engine drops a live window instead of queueing it.
            Err(hex::HexError::Busy) => Err("Dictation is already transcribing.".to_string()),
            // Warmup owns that message; a partial is simply skipped.
            Err(hex::HexError::NotReady(_)) if partial => Ok(String::new()),
            Err(error) => Err(error.user_message()),
        };
    }

    let lock = TRANSCRIBE_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = lock
        .try_lock()
        .map_err(|_| "Dictation is already transcribing.".to_string())?;

    let samples = pcm16_to_f32(pcm);
    pcm.fill(0);
    let text = tauri::async_runtime::spawn_blocking(move || sherpa::transcribe(&samples))
        .await
        .map_err(|error| format!("The local Parakeet engine failed: {error}"))??;
    if CANCELLED.load(Ordering::SeqCst) {
        return Err("Transcription was cancelled.".to_string());
    }
    Ok(text)
}

fn decode_pcm(pcm_base64: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let max_encoded = max_bytes.saturating_add(2) / 3 * 4 + 8;
    if pcm_base64.len() > max_encoded {
        return Err("That recording is too long.".to_string());
    }
    BASE64
        .decode(pcm_base64.as_bytes())
        .map_err(|_| "The recording could not be read.".to_string())
}

#[tauri::command]
pub async fn dictation_transcribe(
    pcm_base64: String,
    sample_rate: u32,
) -> Result<DictationTranscript, String> {
    let current = status();
    if !current.ready {
        return Err(setup_error(&current));
    }
    if sample_rate != SAMPLE_RATE {
        return Err("Dictation expects 16 kHz mono audio.".to_string());
    }
    // A new request starts a new cancellation scope: a cancel meant for the
    // previous take must not poison this one.
    CANCELLED.store(false, Ordering::SeqCst);
    let mut pcm = decode_pcm(&pcm_base64, MAX_UTTERANCE_BYTES)?;
    if pcm.len() < MIN_UTTERANCE_BYTES {
        pcm.fill(0);
        return Err("Nothing was recorded.".to_string());
    }
    if pcm.len() > MAX_UTTERANCE_BYTES {
        pcm.fill(0);
        return Err("That recording is too long. Dictation is limited to 60 seconds.".to_string());
    }
    let duration_ms = (pcm.len() as u64 / 2) * 1000 / SAMPLE_RATE as u64;
    if !pcm_has_speech(&pcm) {
        pcm.fill(0);
        return Ok(DictationTranscript {
            text: String::new(),
            duration_ms,
            no_speech: true,
            engine: current.engine,
            latency_ms: 0,
        });
    }

    let started = Instant::now();
    let raw = decode(&mut pcm, false, FINAL_TIMEOUT).await?;
    let latency_ms = started.elapsed().as_millis() as u64;
    let text = normalize_transcript(&raw);
    Ok(DictationTranscript {
        no_speech: text.is_empty(),
        text,
        duration_ms,
        engine: current.engine,
        latency_ms,
    })
}

#[tauri::command]
pub async fn dictation_partial(
    app: tauri::AppHandle,
    pcm_base64: String,
    sample_rate: u32,
    seq: u64,
    take: u64,
) -> Result<DictationPartial, String> {
    let current = status();
    if !current.ready {
        return Err(setup_error(&current));
    }
    if sample_rate != SAMPLE_RATE {
        return Err("Dictation expects 16 kHz mono audio.".to_string());
    }
    // See dictation_transcribe: each request owns its cancellation scope.
    CANCELLED.store(false, Ordering::SeqCst);
    let started = Instant::now();
    let mut pcm = decode_pcm(&pcm_base64, MAX_PARTIAL_BYTES)?;
    if pcm.len() < MIN_PARTIAL_BYTES {
        pcm.fill(0);
        return Ok(DictationPartial {
            take,
            seq,
            text: String::new(),
            latency_ms: 0,
            dropped: true,
        });
    }
    if pcm.len() > MAX_PARTIAL_BYTES {
        pcm.fill(0);
        return Err("That dictation window is too long.".to_string());
    }
    if !pcm_has_speech(&pcm) {
        pcm.fill(0);
        return Ok(DictationPartial {
            take,
            seq,
            text: String::new(),
            latency_ms: 0,
            dropped: false,
        });
    }

    let raw = match decode(&mut pcm, true, PARTIAL_TIMEOUT).await {
        Ok(raw) => raw,
        Err(error) if error == "Dictation is already transcribing." => {
            return Ok(DictationPartial {
                take,
                seq,
                text: String::new(),
                latency_ms: 0,
                dropped: true,
            });
        }
        Err(error) => return Err(error),
    };
    let partial = DictationPartial {
        take,
        seq,
        text: normalize_transcript(&raw),
        latency_ms: started.elapsed().as_millis() as u64,
        dropped: false,
    };
    let _ = app.emit("dictation.partial", &partial);
    Ok(partial)
}

/// One transcription for the remote console: no webview, no live partials,
/// one complete utterance in and plain text out.
#[derive(Debug, Clone, Serialize)]
pub struct RemoteTranscript {
    pub text: String,
    /// `parakeet` (in-process built-in) or `hex`.
    pub engine: &'static str,
    pub duration_ms: u64,
}

#[derive(Debug, Clone)]
pub enum RemoteTranscribeError {
    /// No engine is installed/configured on this device (the route answers 501).
    Unavailable(&'static str),
    /// The recording itself is unusable, e.g. too short (the route answers 400).
    Invalid(&'static str),
    /// Another dictation pass holds the engine (the route answers 429).
    Busy,
    /// A short, user-facing reason; never a path, token or stack trace.
    Failed(String),
}

const REMOTE_BUILTIN_ENGINE: &str = "parakeet";
const REMOTE_HEX_ENGINE: &str = "hex";

/// Which engine serves one remote request.
///
/// The remote path prefers the in-process built-in engine: Hex is a
/// desktop-local service and the console may be talking to a machine where it
/// is not running. Hex is used only when it is the configured engine and it is
/// available (it accepts the same 16 kHz mono WAV payload), or when it is the
/// only engine present.
fn resolve_remote_engine(
    choice: &str,
    builtin_ready: bool,
    hex_available: bool,
) -> Option<&'static str> {
    match choice {
        "hex" if hex_available => Some(REMOTE_HEX_ENGINE),
        _ if builtin_ready => Some(REMOTE_BUILTIN_ENGINE),
        _ if hex_available => Some(REMOTE_HEX_ENGINE),
        _ => None,
    }
}

/// Transcribe one complete 16 kHz mono PCM16 utterance for the remote
/// console. Shares the desktop engines (and their locks) but never depends on
/// a webview, the microphone, or the app window being open.
pub async fn transcribe_remote(
    mut pcm: Vec<u8>,
) -> Result<RemoteTranscript, RemoteTranscribeError> {
    let root = dictation_root();
    // Capture support is a webview concern; a remote request only needs the
    // runtime and the model on disk.
    let builtin_ready = runtime_ready_at(&root) && model_valid_at(&root);
    let settings = settings();
    let hex_path = hex::locate_hex(settings.hex_path.as_deref());
    let Some(engine) = resolve_remote_engine(&settings.engine, builtin_ready, hex_path.is_some())
    else {
        pcm.fill(0);
        return Err(RemoteTranscribeError::Unavailable(
            "No speech engine is available on this machine. Install the built-in model or Hex first.",
        ));
    };
    let duration_ms = (pcm.len() as u64 / 2) * 1000 / SAMPLE_RATE as u64;
    if pcm.len() < MIN_UTTERANCE_BYTES {
        pcm.fill(0);
        return Err(RemoteTranscribeError::Invalid("Nothing was recorded."));
    }
    if !pcm_has_speech(&pcm) {
        pcm.fill(0);
        return Ok(RemoteTranscript {
            text: String::new(),
            engine,
            duration_ms,
        });
    }
    // A new request starts a new cancellation scope, exactly like the
    // desktop command: a cancel meant for the previous take must not poison
    // this one.
    CANCELLED.store(false, Ordering::SeqCst);

    let raw = if engine == REMOTE_HEX_ENGINE {
        let path = hex_path.ok_or(RemoteTranscribeError::Unavailable(
            "Hex is not available on this machine.",
        ))?;
        let result =
            hex::HexEngine::transcribe(&pcm, &path, &settings.hex_model, false, FINAL_TIMEOUT)
                .await;
        pcm.fill(0);
        match result {
            Ok(text) => text,
            Err(hex::HexError::Busy) => return Err(RemoteTranscribeError::Busy),
            Err(error) => {
                return Err(RemoteTranscribeError::Failed(error.user_message()));
            }
        }
    } else {
        let lock = TRANSCRIBE_LOCK.get_or_init(|| Mutex::new(()));
        let _guard = lock.try_lock().map_err(|_| {
            pcm.fill(0);
            RemoteTranscribeError::Busy
        })?;
        let samples = pcm16_to_f32(&pcm);
        pcm.fill(0);
        // The desktop warms at app setup; a remote request can be the first
        // use of the engine, so load the recognizer here too. Single-flight
        // and a no-op once warm.
        if !sherpa::is_warm() {
            let runtime = runtime_bin_dir_at(&root);
            let model = model_dir_at(&root);
            tauri::async_runtime::spawn_blocking(move || sherpa::warm(&runtime, &model))
                .await
                .map_err(|_| {
                    RemoteTranscribeError::Failed(
                        "The local speech engine could not start.".to_string(),
                    )
                })?
                .map_err(|_| {
                    RemoteTranscribeError::Failed(
                        "The local speech engine could not start.".to_string(),
                    )
                })?;
        }
        tauri::async_runtime::spawn_blocking(move || sherpa::transcribe(&samples))
            .await
            .map_err(|_| {
                RemoteTranscribeError::Failed(
                    "The local speech engine could not transcribe this recording.".to_string(),
                )
            })?
            .map_err(|_| {
                RemoteTranscribeError::Failed(
                    "The local speech engine could not transcribe this recording.".to_string(),
                )
            })?
    };

    if CANCELLED.load(Ordering::SeqCst) {
        return Err(RemoteTranscribeError::Failed(
            "Transcription was cancelled.".to_string(),
        ));
    }
    Ok(RemoteTranscript {
        text: normalize_transcript(&raw),
        engine,
        duration_ms,
    })
}

/// Installed Hex models and CLI version for the settings card. Spawns the Hex
/// CLI, so the UI asks for it only while the card is visible.
#[tauri::command]
pub async fn dictation_hex_models() -> hex::HexModelCatalog {
    let settings = settings();
    let Some(path) = hex::locate_hex(settings.hex_path.as_deref()) else {
        return hex::HexModelCatalog {
            path: None,
            version: None,
            models: Vec::new(),
            error: Some("Hex was not found on this device.".to_string()),
        };
    };
    match tauri::async_runtime::spawn_blocking(move || hex::model_catalog(&path)).await {
        Ok(catalog) => catalog,
        Err(error) => hex::HexModelCatalog {
            path: None,
            version: None,
            models: Vec::new(),
            error: Some(error.to_string()),
        },
    }
}

/// Open Hex's own model manager (the one place models are installed).
#[tauri::command]
pub async fn dictation_hex_manage() -> Result<(), String> {
    let settings = settings();
    let path = hex::locate_hex(settings.hex_path.as_deref())
        .ok_or_else(|| "Hex was not found on this device.".to_string())?;
    tauri::async_runtime::spawn_blocking(move || hex::open_model_manager(&path))
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "haru-dictation-test-{name}-{}",
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// The built-in engine's tests must not depend on whether Hex happens to be
    /// installed on the machine running them.
    fn builtin_settings() -> DictationSettings {
        DictationSettings {
            engine: "builtin".to_string(),
            ..DictationSettings::default()
        }
    }

    #[test]
    fn automatic_engine_prefers_hex_only_when_it_is_available() {
        assert_eq!(resolve_engine("auto", true), "hex");
        assert_eq!(resolve_engine("auto", false), "builtin");
        assert_eq!(resolve_engine("hex", false), "hex");
        assert_eq!(resolve_engine("builtin", true), "builtin");
        assert_eq!(resolve_engine("nonsense", true), "hex");
    }

    #[test]
    fn remote_requests_prefer_the_builtin_engine() {
        // auto: built-in wins even when Hex is installed (Hex is desktop-local).
        assert_eq!(resolve_remote_engine("auto", true, true), Some("parakeet"));
        // Hex only when it is the configured engine and it is present.
        assert_eq!(resolve_remote_engine("hex", true, true), Some("hex"));
        assert_eq!(resolve_remote_engine("hex", true, false), Some("parakeet"));
        // A missing built-in install falls back to Hex when present.
        assert_eq!(resolve_remote_engine("builtin", false, true), Some("hex"));
        // Neither engine: the route answers 501.
        assert_eq!(resolve_remote_engine("auto", false, false), None);
        assert_eq!(resolve_remote_engine("hex", false, false), None);
    }

    #[test]
    fn pcm16_is_converted_to_normalized_floats() {
        let pcm = [0x00u8, 0x00, 0xff, 0x7f, 0x00, 0x80];
        let samples = pcm16_to_f32(&pcm);
        assert_eq!(samples.len(), 3);
        assert_eq!(samples[0], 0.0);
        assert!((samples[1] - 32767.0 / 32768.0).abs() < 1e-6);
        assert_eq!(samples[2], -1.0);
    }

    #[test]
    fn transcript_cleanup_drops_markers_and_keeps_speech() {
        assert_eq!(normalize_transcript("  hello   world \n"), "hello world");
        assert_eq!(normalize_transcript("[BLANK_AUDIO]"), "");
        assert_eq!(normalize_transcript("(silence)"), "");
        assert_eq!(normalize_transcript("[Music]"), "");
        assert_eq!(normalize_transcript("(clippers whirring)"), "");
        assert_eq!(normalize_transcript("***"), "");
        assert_eq!(normalize_transcript("play the music"), "play the music");
    }

    #[test]
    fn energy_gate_rejects_silence_and_quiet_noise_and_accepts_a_tone() {
        assert!(!pcm_has_speech(&[0u8; 640]));
        let mut quiet = Vec::new();
        for index in 0..1600 {
            let value = if index % 2 == 0 { 500i16 } else { -500 };
            quiet.extend_from_slice(&value.to_le_bytes());
        }
        assert!(!pcm_has_speech(&quiet));
        let mut tone = Vec::new();
        for index in 0..1600 {
            let value = ((index as f64 * 0.2).sin() * 4000.0) as i16;
            tone.extend_from_slice(&value.to_le_bytes());
        }
        assert!(pcm_has_speech(&tone));
    }

    #[test]
    fn utterance_limits_are_bounded() {
        assert_eq!(MAX_UTTERANCE_BYTES, 1_920_000);
        assert_eq!(MAX_PARTIAL_BYTES, 160_000);
        assert!(MIN_UTTERANCE_BYTES < MAX_UTTERANCE_BYTES);
        assert!(MIN_PARTIAL_BYTES < MAX_PARTIAL_BYTES);
        assert_eq!(status().privacy, "local");
    }

    #[test]
    fn model_artifacts_are_pinned_and_fit_the_declared_download() {
        let total: u64 = MODEL_ARTIFACTS.iter().map(|artifact| artifact.bytes).sum();
        // The archive is compressed, so it is smaller than the payload; both
        // the archive and every extracted file have their own digest.
        assert!(total > MODEL_ARCHIVE_BYTES);
        assert_eq!(total, 663_043_117);
        for artifact in MODEL_ARTIFACTS {
            assert_eq!(artifact.sha256.len(), 64);
        }
        assert_eq!(RUNTIME_ARCHIVE_SHA256.len(), 64);
        assert_eq!(MODEL_ARCHIVE_SHA256.len(), 64);
    }

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn status_reports_missing_runtime_and_model_without_touching_disk() {
        let root = temp_root("status");
        let before = std::fs::read_dir(&root).unwrap().count();
        let status = status_at(&root, builtin_settings());
        assert!(!status.ready);
        assert_eq!(status.reason, Some("runtime_missing"));
        assert!(!status.runtime_present);
        assert!(!status.model_present);
        assert_eq!(status.model_download_bytes, MODEL_ARCHIVE_BYTES);
        assert!(status.partial_enabled);
        assert!(status.ghost_text_enabled);
        // A status read must never start a download.
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), before);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn status_distinguishes_missing_from_invalid_model() {
        let root = temp_root("invalid");
        let bin = runtime_bin_dir_at(&root);
        std::fs::create_dir_all(&bin).unwrap();
        for (_, name) in RUNTIME_FILES {
            std::fs::write(bin.join(name), b"x").unwrap();
        }
        assert_eq!(
            status_at(&root, builtin_settings()).reason,
            Some("model_missing")
        );
        let model_dir = model_dir_at(&root);
        std::fs::create_dir_all(&model_dir).unwrap();
        for artifact in MODEL_ARTIFACTS {
            std::fs::write(model_dir.join(artifact.file), b"x").unwrap();
        }
        assert_eq!(
            status_at(&root, builtin_settings()).reason,
            Some("model_invalid")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn artifact_hash_verification_rejects_tampered_files() {
        let root = temp_root("hash");
        let path = root.join("artifact.bin");
        std::fs::write(&path, b"real artifact").unwrap();
        let digest = sha256_file(&path).unwrap();
        assert_eq!(digest.len(), 64);
        std::fs::write(&path, b"tampered artifact").unwrap();
        assert_ne!(sha256_file(&path).unwrap(), digest);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn settings_round_trip_through_the_config_shape() {
        let mut config = crate::config::AppConfig::default();
        assert_eq!(settings_from_config(&config).shortcut, "Ctrl+Shift+Space");
        config.dictation_partial_enabled = Some(false);
        config.dictation_ghost_text = Some(false);
        config.dictation_mic_device = Some("Mic 2".to_string());
        config.dictation_shortcut = Some("Alt+D".to_string());
        let settings = settings_from_config(&config);
        assert!(!settings.partial_enabled);
        assert!(!settings.ghost_text_enabled);
        assert_eq!(settings.mic_device.as_deref(), Some("Mic 2"));
        assert_eq!(settings.shortcut, "Alt+D");
        // A blank shortcut falls back instead of disabling the gesture.
        config.dictation_shortcut = Some("  ".to_string());
        assert_eq!(settings_from_config(&config).shortcut, "Ctrl+Shift+Space");
    }

    #[test]
    fn legacy_whisper_files_are_measured_not_deleted() {
        let root = temp_root("legacy");
        let bin = root.join("bin");
        let models = root.join("models");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(bin.join("whisper-cli.exe"), vec![0u8; 10]).unwrap();
        std::fs::write(bin.join("ggml.dll"), vec![0u8; 5]).unwrap();
        std::fs::write(models.join("ggml-base.en.bin"), vec![0u8; 20]).unwrap();
        assert_eq!(legacy_whisper_bytes_at(&root), 35);
        assert!(bin.join("whisper-cli.exe").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
