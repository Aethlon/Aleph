//! First-run bootstrap.
//!
//! On the very first launch (no `~/.haru/.initialized` marker) this module:
//!   1. ensures the `~/.haru` directory tree exists (incl. `logs`),
//!   2. writes the marker atomically (tmp file + rename),
//!   3. emits `haru:first-run` with `{ "firstRun": true }` so the frontend
//!      onboarding overlay can key off a backend event instead of guessing.
//!
//! Called FIRST inside the Tauri `.setup` closure - config-defined windows are
//! created before setup runs, so the emit reaches listeners immediately.

use std::path::PathBuf;
use tauri::{AppHandle, Emitter};

use serde::{Deserialize, Serialize};

/// Directory holding all HARU app state (`~/.haru`).
pub fn haru_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".haru")
}

fn marker_file() -> PathBuf {
    haru_dir().join(".initialized")
}

/// Returns `true` if this is the first launch (marker was absent and the
/// bootstrap event was emitted), `false` otherwise. Never blocks startup:
/// filesystem failures degrade to a warning and still report first-run once.
pub fn ensure_first_run(app: &AppHandle) -> bool {
    let dir = haru_dir();
    let marker = marker_file();

    // Idempotent: logs dir is created eagerly elsewhere too, this is a safety net.
    if let Err(e) = std::fs::create_dir_all(dir.join("logs")) {
        tracing::warn!(error = %e, "first_run: could not create ~/.haru/logs");
    }

    if marker.exists() {
        tracing::debug!("first_run: marker present - not a first launch");
        return false;
    }

    tracing::info!("first_run: no marker found - running first-launch bootstrap");

    // Atomic-ish write: stage into a temp sibling then rename over the target so
    // a crash mid-write can never leave a half-initialized marker behind.
    let tmp = dir.join(".initialized.tmp");
    match std::fs::write(&tmp, b"1").and_then(|_| std::fs::rename(&tmp, &marker)) {
        Ok(()) => tracing::info!(path = %marker.display(), "first_run: marker written"),
        Err(e) => {
            // Non-fatal: worst case the next launch re-runs bootstrap/onboarding.
            tracing::warn!(error = %e, "first_run: failed to write marker file");
            let _ = std::fs::remove_file(&tmp);
        }
    }

    match app.emit("haru:first-run", serde_json::json!({ "firstRun": true })) {
        Ok(_) => tracing::info!("first_run: emitted haru:first-run"),
        Err(e) => tracing::warn!(error = %e, "first_run: emit failed"),
    }
    true
}

// ---------------------------------------------------------------------------
// Setup state
//
// One resumable record owned by the backend, so the agent window and the IDE
// cannot disagree about whether setup is done. Steps are written as they are
// settled; a crash resumes at the first pending step. `profile.hasOnboarded`
// stays a frontend mirror for one release.
// ---------------------------------------------------------------------------

pub const SETUP_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    #[default]
    Pending,
    Done,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetupState {
    pub version: u32,
    #[serde(default)]
    pub steps: std::collections::BTreeMap<String, StepStatus>,
    #[serde(default)]
    pub completed_at_ms: Option<i64>,
}

impl Default for SetupState {
    fn default() -> Self {
        Self {
            version: SETUP_VERSION,
            steps: std::collections::BTreeMap::new(),
            completed_at_ms: None,
        }
    }
}

impl SetupState {
    pub fn status(&self, step: &str) -> StepStatus {
        self.steps.get(step).copied().unwrap_or_default()
    }

    /// Whether the step was settled, either done or deliberately skipped.
    pub fn is_settled(&self, step: &str) -> bool {
        !matches!(self.status(step), StepStatus::Pending)
    }

    pub fn mark(&mut self, step: &str, status: StepStatus) {
        let step = step.trim();
        if step.is_empty() {
            return;
        }
        self.steps.insert(step.to_string(), status);
    }

    pub fn is_complete(&self) -> bool {
        self.completed_at_ms.is_some()
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

fn setup_file() -> PathBuf {
    haru_dir().join("setup.json")
}

fn load_from(path: &std::path::Path) -> SetupState {
    if !path.exists() {
        return SetupState::default();
    }
    let parsed = std::fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|raw| serde_json::from_str::<SetupState>(&raw).map_err(|e| e.to_string()));
    match parsed {
        Ok(state) => state,
        Err(error) => {
            // Keep the unreadable file for inspection instead of deleting it.
            tracing::warn!(%error, path = %path.display(), "first_run: setup state unreadable; starting fresh");
            let backup = path.with_extension("json.bak");
            let _ = std::fs::remove_file(&backup);
            let _ = std::fs::rename(path, &backup);
            SetupState::default()
        }
    }
}

fn save_to(path: &std::path::Path, state: &SetupState) -> Result<(), String> {
    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| format!("setup dir: {e}"))?;
    let tmp = dir.join(format!("setup.json.{}.tmp", std::process::id()));
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| format!("setup encode: {e}"))?;
    std::fs::write(&tmp, bytes).map_err(|e| format!("setup write: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("setup rename: {e}")
    })
}

pub fn load_setup_state() -> SetupState {
    load_from(&setup_file())
}

pub fn save_setup_state(state: &SetupState) -> Result<(), String> {
    save_to(&setup_file(), state)
}

pub fn mark_setup_step(step: &str, status: StepStatus) -> Result<SetupState, String> {
    let mut state = load_setup_state();
    state.mark(step, status);
    save_setup_state(&state)?;
    Ok(state)
}

pub fn complete_setup() -> Result<SetupState, String> {
    let mut state = load_setup_state();
    if state.completed_at_ms.is_none() {
        state.completed_at_ms = Some(now_ms());
    }
    save_setup_state(&state)?;
    Ok(state)
}

pub fn reset_setup() -> Result<SetupState, String> {
    let state = SetupState::default();
    save_setup_state(&state)?;
    Ok(state)
}

#[tauri::command]
pub fn setup_state_get() -> SetupState {
    load_setup_state()
}

#[tauri::command]
pub fn setup_step_set(step: String, status: StepStatus) -> Result<SetupState, String> {
    mark_setup_step(&step, status)
}

#[tauri::command]
pub fn setup_complete() -> Result<SetupState, String> {
    complete_setup()
}

#[tauri::command]
pub fn setup_reset() -> Result<SetupState, String> {
    reset_setup()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file() -> PathBuf {
        std::env::temp_dir()
            .join(format!("haru-setup-{}", uuid::Uuid::new_v4()))
            .join("setup.json")
    }

    #[test]
    fn a_missing_file_is_an_incomplete_default() {
        let state = load_from(&temp_file());
        assert_eq!(state, SetupState::default());
        assert!(!state.is_complete());
    }

    #[test]
    fn steps_round_trip_and_completion_is_sticky() {
        let path = temp_file();
        let mut state = SetupState::default();
        state.mark("provider", StepStatus::Skipped);
        state.mark("workspace", StepStatus::Done);
        state.completed_at_ms = Some(now_ms());
        save_to(&path, &state).expect("save");
        let loaded = load_from(&path);
        assert_eq!(loaded.status("provider"), StepStatus::Skipped);
        assert!(loaded.is_settled("provider"));
        assert_eq!(loaded.status("workspace"), StepStatus::Done);
        assert!(!loaded.is_settled("capabilities"));
        assert!(loaded.is_complete());
    }

    #[test]
    fn an_empty_step_name_is_ignored() {
        let mut state = SetupState::default();
        state.mark("   ", StepStatus::Done);
        assert!(state.steps.is_empty());
    }

    #[test]
    fn a_corrupted_file_is_backed_up_not_lost() {
        let path = temp_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{ not json").unwrap();
        let state = load_from(&path);
        assert_eq!(state, SetupState::default());
        assert!(!path.exists());
        assert!(path.with_extension("json.bak").exists());
    }

    #[test]
    fn saving_replaces_atomically_and_leaves_no_temp_file() {
        let path = temp_file();
        save_to(&path, &SetupState::default()).expect("first");
        let mut state = SetupState::default();
        state.mark("provider", StepStatus::Done);
        save_to(&path, &state).expect("second");
        assert_eq!(load_from(&path).status("provider"), StepStatus::Done);
        let leftovers = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }
}
