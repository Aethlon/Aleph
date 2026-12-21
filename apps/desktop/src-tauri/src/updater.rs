//! Auto-update command surface for the main window.
//!
//! Why this exists instead of calling `plugin:updater|*` from the webview: the
//! plugin's JS API has no way to ask "is an updater even configured in this
//! build?". `check()` on a build with an empty `plugins.updater.pubkey` fails at
//! *download* time with a minisign decode error, which reads to a user as a
//! corrupt download rather than as "this build cannot update". Going through
//! Rust lets `haru_updater_status` answer that question truthfully first, and it
//! keeps the `tauri-plugin-updater` version lockstep decision in exactly one
//! place (Cargo.toml) instead of two (Cargo.toml + package.json).
//!
//! The pubkey lives in the config that `tauri::generate_context!` embeds, and
//! `tauri.conf.json` ships it empty. `scripts/build-release.ps1` merges the real
//! public key into the config for the bundling pass, so a signed release binary
//! carries a key and every other build honestly reports "not configured".

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_updater::{Update, UpdaterExt};

/// Progress channel name. `Channel` is deliberately not used: `@tauri-apps/api/core`
/// is aliased to the transport shim, which exports only `invoke` and
/// `convertFileSrc`, so a `Channel` argument would have nowhere to come from.
pub const PROGRESS_EVENT: &str = "haru:update-progress";

/// The update returned by the last successful `haru_check_for_update`. Held in
/// Tauri state because `Update` is a large owned value and the frontend only
/// ever needs a second, `Result`-free call to install it.
pub struct PendingUpdate(Mutex<Option<Update>>);

impl Default for PendingUpdate {
    fn default() -> Self {
        Self::new()
    }
}

impl PendingUpdate {
    pub fn new() -> Self {
        Self(Mutex::new(None))
    }

    fn set(&self, update: Option<Update>) {
        match self.0.lock() {
            Ok(mut guard) => *guard = update,
            // A panicked check leaves the mutex poisoned. Clearing the pending
            // update is strictly better than refusing every future install.
            Err(poisoned) => *poisoned.into_inner() = None,
        }
    }

    fn take(&self) -> Option<Update> {
        match self.0.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterStatus {
    /// False when the build carries no signing public key or no endpoint, i.e.
    /// when an update check could only ever fail for reasons the UI cannot fix.
    pub configured: bool,
    /// Why it is not configured, surfaced verbatim in the UI.
    pub reason: Option<String>,
    pub current_version: String,
    pub endpoint: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateMetadata {
    pub version: String,
    pub current_version: String,
    pub notes: String,
    pub date: Option<String>,
    pub target: String,
    pub download_url: String,
    /// Set when the release body starts with `[FORCE_UPDATE]`; the marker is
    /// stripped from `notes` so the UI never renders it.
    pub force_update: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressPayload {
    pub downloaded: u64,
    pub total: Option<u64>,
}

const FORCE_MARKER: &str = "[FORCE_UPDATE]";

/// The updater plugin does not expose its resolved config, so the shape is read
/// back out of the merged app config. `pubkey` is a required field on the
/// plugin's `Config`, so a `plugins.updater` block that lost its key (or was
/// never merged in at all) surfaces here as a parse error rather than as an
/// `Err` from deep inside signature verification.
fn read_updater_config(app: &AppHandle) -> Result<tauri_plugin_updater::Config, String> {
    let value = app
        .config()
        .plugins
        .0
        .get("updater")
        .cloned()
        .ok_or_else(|| "plugins.updater is absent from the compiled config".to_string())?;
    serde_json::from_value(value).map_err(|e| format!("plugins.updater is malformed: {e}"))
}

#[tauri::command]
pub fn haru_updater_status(app: AppHandle) -> Result<UpdaterStatus, String> {
    let current_version = app.package_info().version.to_string();
    let config = match read_updater_config(&app) {
        Ok(config) => config,
        Err(reason) => {
            return Ok(UpdaterStatus {
                configured: false,
                reason: Some(reason),
                current_version,
                endpoint: None,
            })
        }
    };

    if config.pubkey.trim().is_empty() {
        return Ok(UpdaterStatus {
            configured: false,
            reason: Some(
                "this build carries no updater public key (run the build through \
                 scripts/build-release.ps1, which injects one)"
                    .to_string(),
            ),
            current_version,
            endpoint: config.endpoints.first().map(|u| u.to_string()),
        });
    }

    if config.endpoints.is_empty() {
        return Ok(UpdaterStatus {
            configured: false,
            reason: Some("this build declares no updater endpoint".to_string()),
            current_version,
            endpoint: None,
        });
    }

    Ok(UpdaterStatus {
        configured: true,
        reason: None,
        current_version,
        endpoint: config.endpoints.first().map(|u| u.to_string()),
    })
}

#[tauri::command]
pub async fn haru_check_for_update(
    app: AppHandle,
    pending: State<'_, PendingUpdate>,
) -> Result<Option<UpdateMetadata>, String> {
    let status = haru_updater_status(app.clone())?;
    if !status.configured {
        return Err(status
            .reason
            .unwrap_or_else(|| "updates are not configured".to_string()));
    }

    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;

    let metadata = update.as_ref().map(|update| {
        let raw_body = update.body.clone().unwrap_or_default();
        let force_update = raw_body.starts_with(FORCE_MARKER);
        UpdateMetadata {
            version: update.version.clone(),
            current_version: update.current_version.clone(),
            notes: if force_update {
                raw_body.trim_start_matches(FORCE_MARKER).trim().to_string()
            } else {
                raw_body
            },
            date: update.date.map(|d| d.to_string()),
            target: update.target.clone(),
            download_url: update.download_url.to_string(),
            force_update,
        }
    });

    pending.set(update);
    Ok(metadata)
}

#[tauri::command]
pub async fn haru_install_update(
    app: AppHandle,
    pending: State<'_, PendingUpdate>,
) -> Result<(), String> {
    let update = pending
        .take()
        .ok_or_else(|| "there is no pending update; run haru_check_for_update first".to_string())?;

    // On Windows the NSIS installer is launched with `/R` in passive mode, so it
    // restarts HARU itself and this process is gone before the call returns -
    // `haru_relaunch` is the cross-platform safety net, not the Windows path.
    //
    // Two handles because `download_and_install` takes both callbacks and each
    // one has to read the running total; `AppHandle` is an `Arc` clone, and a
    // plain counter would not survive the `Send` bound an async command needs.
    let progress_handle = app.clone();
    let finish_handle = app.clone();
    let downloaded = AtomicU64::new(0);

    update
        .download_and_install(
            |chunk_length, content_length| {
                let total = downloaded.fetch_add(chunk_length as u64, Ordering::Relaxed)
                    + chunk_length as u64;
                let _ = progress_handle.emit(
                    PROGRESS_EVENT,
                    ProgressPayload {
                        downloaded: total,
                        total: content_length,
                    },
                );
            },
            || {
                let total = downloaded.load(Ordering::Relaxed);
                let _ = finish_handle.emit(
                    PROGRESS_EVENT,
                    ProgressPayload {
                        downloaded: total,
                        total: Some(total),
                    },
                );
            },
        )
        .await
        .map_err(|e| e.to_string())?;

    Ok(())
}

/// Relaunch after a successful install. `request_restart` is the same primitive
/// `tauri-plugin-process`'s `restart` command calls, and `process:allow-restart`
/// stays granted in `capabilities/default.json` for any direct JS caller.
#[tauri::command]
pub fn haru_relaunch(app: AppHandle) {
    app.request_restart();
}
