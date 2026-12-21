//! Local bridge between the desktop app and the `haru` terminal CLI.
//!
//! The CLI does not reimplement the agent loop. It drives the same harness the
//! app does over the authenticated loopback daemon, so a terminal run has the
//! real tools, Vanta context, memory and worktrees.
//!
//! Discovery is one user-scoped file: `~/.haru/daemon.json` holds the base URL
//! and a bearer token issued by the app. It is written once per app launch when
//! the token is stale and is never exposed over the network. The daemon binds
//! `127.0.0.1` only.
//!
//! The global `~/.haru/cli.toml` that `haru connect` writes is imported into
//! the desktop provider store on startup, but only when that provider has no
//! key yet: the CLI must not overwrite a provider the desktop user configured.

use std::time::Duration;

use haru_config::{DaemonFile, GlobalConfig};

const DEFAULT_PORT: u16 = 4318;
const PORT_SCAN: u16 = 12;
const CLI_PAIRING_LABEL: &str = "haru-cli";

/// Called once from setup. Starts the loopback daemon when the global config
/// allows it, then publishes `~/.haru/daemon.json` for the CLI.
pub fn init(app: &tauri::AppHandle) {
    let config = GlobalConfig::load().unwrap_or_default();
    if !config.daemon.auto_start {
        tracing::info!(target: "haru_lib::cli_bridge", "daemon auto-start disabled");
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = ensure_daemon(&app).await {
            tracing::warn!(target: "haru_lib::cli_bridge", "{error}");
        }
    });
    tauri::async_runtime::spawn(async move {
        // The provider store's global connection is registered just before this
        // module is called; a short yield keeps the first read from racing it.
        tokio::time::sleep(Duration::from_millis(700)).await;
        import_global_provider();
    });
}

async fn ensure_daemon(app: &tauri::AppHandle) -> Result<(), String> {
    if let Some(file) = DaemonFile::load() {
        if healthy(&file).await {
            tracing::info!(
                target: "haru_lib::cli_bridge",
                "reusing daemon at {}",
                file.base_url
            );
            return Ok(());
        }
    }

    let mut last_error = String::new();
    for offset in 0..PORT_SCAN {
        let port = DEFAULT_PORT + offset;
        match crate::network::daemon::start_daemon_server(app.clone(), port, false).await {
            Ok(status) => {
                let token = rotate_cli_pairing(app)?;
                DaemonFile {
                    base_url: status.base_url.clone(),
                    token,
                    version: env!("CARGO_PKG_VERSION").to_string(),
                    pid: std::process::id(),
                    started_ms: haru_telemetry::now_ms(),
                }
                .save()?;
                tracing::info!(
                    target: "haru_lib::cli_bridge",
                    "daemon {} · CLI token written to ~/.haru/daemon.json",
                    status.base_url
                );
                return Ok(());
            }
            Err(error) => {
                last_error = error;
                // An in-process daemon returns its existing status, so a bind
                // failure here really is another listener on that port.
            }
        }
    }
    Err(format!(
        "could not start the CLI daemon on ports {DEFAULT_PORT}..{}: {last_error}",
        DEFAULT_PORT + PORT_SCAN - 1
    ))
}

async fn healthy(file: &DaemonFile) -> bool {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_millis(1500))
        .build()
    {
        Ok(client) => client,
        Err(_) => return false,
    };
    let url = format!("{}/api/v1/status", file.base_url.trim_end_matches('/'));
    matches!(
        client.get(url).bearer_auth(&file.token).send().await,
        Ok(response) if response.status().is_success()
    )
}

fn rotate_cli_pairing(app: &tauri::AppHandle) -> Result<String, String> {
    if let Ok(clients) = crate::network::remote::list_pairings(app) {
        for client in clients {
            if client.label == CLI_PAIRING_LABEL && client.revoked_at_ms.is_none() {
                let _ = crate::network::remote::revoke_pairing(app, &client.id);
            }
        }
    }
    let pairing = crate::network::remote::create_pairing(app, CLI_PAIRING_LABEL)?;
    Ok(pairing.token)
}

/// Import the CLI-connected provider when the desktop has no key for it.
///
/// This is what makes `haru connect` visible in Settings: one credential store,
/// two fronts. An existing desktop key always wins. Runs on startup and on
/// demand via the daemon's `POST /api/v1/providers/import-cli` route.
///
/// Returns `Ok(true)` when the provider was imported, `Ok(false)` when there
/// was nothing to import (no CLI provider, or the desktop already has a key).
pub fn import_global_provider_now() -> Result<bool, String> {
    let config = GlobalConfig::load()?;
    if !config.is_connected() {
        return Ok(false);
    }
    let provider = config.provider.id.trim().to_ascii_lowercase();
    if provider.is_empty() {
        return Ok(false);
    }
    if crate::provider_store::get_credential(&provider)
        .and_then(|credential| credential.api_key)
        .filter(|key| !key.trim().is_empty())
        .is_some()
    {
        return Ok(false);
    }
    let Some(key) = config.resolved_api_key() else {
        return Ok(false);
    };
    let endpoint = config.provider.endpoint.trim();
    let model = config.provider.model.trim();
    crate::provider_store::commands::provider_save_config_sync(
        provider.clone(),
        (!endpoint.is_empty()).then(|| endpoint.to_string()),
        Some(key),
        (!model.is_empty()).then(|| model.to_string()),
        None,
        None,
    )?;
    tracing::info!(
        target: "haru_lib::cli_bridge",
        "imported CLI provider '{provider}' into the desktop store"
    );
    Ok(true)
}

fn import_global_provider() {
    match import_global_provider_now() {
        Ok(_) => {}
        Err(error) => tracing::warn!(
            target: "haru_lib::cli_bridge",
            "could not import CLI provider: {error}"
        ),
    }
}

/// Mirror a desktop provider into `~/.haru/cli.toml` so the CLI sees the same
/// provider / model / key immediately.
///
/// Called after every desktop provider mutation (`provider_set`,
/// `provider_set_model`, `provider_save_config`, `provider_clear`): the
/// desktop is the source of truth for providers, and `haru connect` +
/// `import-cli` cover the other direction. Clearing a provider that the CLI
/// still points at drops the CLI provider block too.
pub fn export_provider_to_cli(provider: &str) {
    let provider = provider.trim().to_ascii_lowercase();
    if provider.is_empty() {
        return;
    }
    let Ok(mut config) = GlobalConfig::load_or_init() else {
        return;
    };
    match crate::provider_store::get_credential(&provider) {
        Some(credential) => {
            let Some(key) = credential.api_key.filter(|key| !key.trim().is_empty()) else {
                return;
            };
            config.provider.id = provider.clone();
            config.provider.model = credential.model.unwrap_or_default();
            config.provider.endpoint = credential.base_url.unwrap_or_default();
            config.provider.api_key = key;
            config.provider.api_key_env.clear();
            if let Err(error) = config.save() {
                tracing::warn!(
                    target: "haru_lib::cli_bridge",
                    "could not mirror provider '{provider}' to cli.toml: {error}"
                );
            }
        }
        None => {
            if config.provider.id.trim().eq_ignore_ascii_case(&provider) {
                config.provider = haru_config::ProviderConfig::default();
                let _ = config.save();
            }
        }
    }
}
