//! Custom LSP server registry + hot-reload file sync.
//!
//! Custom servers live in `~/.haru/lsp.json`. Watchers per project dir feed
//! changed files into running language servers (`didOpen`/`didChange`) so
//! diagnostics stay fresh for both the editor and the agent harness.

use super::{
    default_lsp_configs, sync_file_blocking, ConfigSource, LspServerConfig, SourcedConfig,
};
use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use tauri::AppHandle;

/// One `managed` record: an absolute path HARU must use for a language instead
/// of resolving one.
///
/// `runtime` and `args` are optional so a hand-written `{"binary": "..."}` - the
/// shape the file has had since the escape hatch was added - keeps working
/// exactly as before. They exist because the private npm installs cannot record
/// a `.cmd` shim: `lsp::start_server_blocking` spawns through
/// `proc::hidden_cmd`, a bare `Command::new` that does not consult `PATHEXT`, so
/// on Windows the only spawnable program for a Node-hosted server is `node.exe`
/// itself with the package's JS entry as its first argument.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManagedRecord {
    /// The absolute path to spawn, or - when `runtime` is set - the first
    /// argument for it.
    pub binary: String,
    /// Interpreter to spawn instead of `binary`. A Node-hosted server records the
    /// absolute `node.exe` here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    /// Arguments recorded at install time. When absent, the language's shipped
    /// config supplies them (`lsp::managed::configured_args`), so correcting a
    /// flag does not require reinstalling every language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
}

struct LspWatch {
    _watch: crate::indexer::watcher::WorkspaceWatcher,
}

lazy_static! {
    static ref CUSTOM_CONFIGS: Mutex<Vec<LspServerConfig>> = Mutex::new(load_custom_from_disk());
    static ref DISABLED_BUILTIN: Mutex<Vec<String>> = Mutex::new(load_disabled_from_disk());
    static ref WATCHERS: Mutex<HashMap<String, LspWatch>> = Mutex::new(HashMap::new());
}

fn registry_file() -> PathBuf {
    home_dir().join(".haru").join("lsp.json")
}

/// The per-project overrides. Deliberately inside the project so an agent can
/// edit it with the same file tools it already uses, and so the entry travels
/// with the repository.
pub fn project_registry_file(dir: &str) -> PathBuf {
    PathBuf::from(dir).join(".haru").join("lsp.json")
}

fn home_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
}

fn load_custom_from(path: &std::path::Path) -> Vec<LspServerConfig> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    value
        .get("servers")
        .and_then(|s| serde_json::from_value::<Vec<LspServerConfig>>(s.clone()).ok())
        .unwrap_or_default()
}

fn load_custom_from_disk() -> Vec<LspServerConfig> {
    load_custom_from(&registry_file())
}

/// Project entries are read on every registry read rather than cached: the
/// file is small, and an agent or the user may have just written it. A stale
/// cache here is exactly the "installed but never activated" failure this
/// surface exists to remove.
fn load_project_custom(dir: Option<&str>) -> Vec<LspServerConfig> {
    let Some(dir) = dir.map(str::trim).filter(|d| !d.is_empty()) else {
        return Vec::new();
    };
    load_custom_from(&project_registry_file(dir))
}

/// Re-read the user's global file. Called before a list/start so an edit made
/// outside HARU (an agent, an editor, `lsp_save_custom_server` from an older
/// window) is live without restarting the app.
pub fn reload_registry_from_disk() {
    *CUSTOM_CONFIGS.lock() = load_custom_from_disk();
    *DISABLED_BUILTIN.lock() = load_disabled_from_disk();
}

/// Read-modify-write helper: load the whole document, hand it to `mutate`,
/// write it back.
///
/// Every writer in this file has to go through here. `lsp.json` is a document
/// with three independent sections — `servers`, `disabled_builtin`, and
/// `managed` (pinned absolute binary paths). When each writer read only its
/// own key and wrote a single-key document, saving a custom server wiped the
/// disabled list, and toggling a built-in wiped the managed pins. The managed
/// block is the one that hurts: losing it means a verified, deliberately
/// pinned rust-analyzer binary silently reverts to the npm recipe.
fn mutate_registry_file<F>(mutate: F) -> Result<(), String>
where
    F: FnOnce(&mut serde_json::Value),
{
    let path = registry_file();
    let mut value = if path.exists() {
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .unwrap_or_else(|| serde_json::json!({}))
    } else {
        serde_json::json!({})
    };
    if !value.is_object() {
        value = serde_json::json!({});
    }
    mutate(&mut value);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

fn save_custom_to_disk(configs: &[LspServerConfig]) -> Result<(), String> {
    // Preserve `disabled_builtin` and `managed`; only replace `servers`.
    mutate_registry_file(|value| {
        value["servers"] = serde_json::json!(configs);
    })
}

fn load_disabled_from_disk() -> Vec<String> {
    let path = registry_file();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    value
        .get("disabled_builtin")
        .and_then(|d| d.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn save_disabled_to_disk(disabled: &[String]) -> Result<(), String> {
    // Preserve `servers` and `managed`; only replace `disabled_builtin`.
    mutate_registry_file(|value| {
        value["disabled_builtin"] = serde_json::json!(disabled);
    })
}

/// The `managed` record for one language, or `None` if there is none.
///
/// `None` for anything unusable - absent, malformed, or a `binary` that is not a
/// string - because a record that cannot be spawned is not a configuration. A
/// `binary` that is a valid string but a *missing file* is returned here on
/// purpose: `lsp::managed::configured_command` is what decides that, because
/// "the file is gone" and "there is no record" are different fallbacks.
pub fn managed_record(language_id: &str) -> Option<ManagedRecord> {
    let path = registry_file();
    let text = std::fs::read_to_string(&path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    serde_json::from_value::<ManagedRecord>(value.get("managed")?.get(language_id)?.clone()).ok()
}

/// Write one `managed` record, leaving every other section alone.
///
/// Goes through [`mutate_registry_file`] like the other two writers for the same
/// reason: this file holds `servers`, `disabled_builtin` *and* `managed`, and a
/// single-key write here would wipe a user's custom servers the moment HARU
/// installed a language server of its own.
pub fn record_managed_binary(language_id: &str, record: &ManagedRecord) -> Result<(), String> {
    let encoded = serde_json::to_value(record).map_err(|e| e.to_string())?;
    mutate_registry_file(|value| {
        let Some(object) = value.as_object_mut() else {
            return;
        };
        let managed = object
            .entry("managed".to_string())
            .or_insert_with(|| serde_json::json!({}));
        if !managed.is_object() {
            *managed = serde_json::json!({});
        }
        if let Some(map) = managed.as_object_mut() {
            map.insert(language_id.to_string(), encoded);
        }
    })
}

/// Every configured server, with where each came from.
///
/// Extension-contributed servers land in the same list as built-ins and user
/// entries (see [`crate::extensions::merge_lsp_sources`]) — deliberately not a
/// separate collection the UI has to join, because a second list is exactly how
/// "is `rust-analyzer` mine or HARU's?" becomes unanswerable.
pub fn all_sourced_configs_for(dir: Option<&str>) -> Vec<SourcedConfig> {
    let disabled = DISABLED_BUILTIN.lock();
    // `extra_lsp_configs()` lives in `lsp_support` because the support
    // manifest and the server table have to agree, but they are built-ins in
    // every sense that matters to a caller: they ship with HARU, a user can
    // disable them by name, and `lsp_list_servers` must expose them or the
    // frontend has no config to register for their extensions. Keeping them
    // out of this list was why PHP/Ruby/Vue/Svelte/shell scripts could be
    // installed and still reject every start with "No LSP config found".
    let builtins: Vec<LspServerConfig> = default_lsp_configs()
        .into_iter()
        .chain(crate::lsp_support::extra_lsp_configs())
        .map(|mut c| {
            if disabled.contains(&c.name) {
                c.enabled = false;
            }
            c
        })
        .collect();
    let extensions = crate::extensions::extension_lsp_configs(&crate::extensions::cached_records());
    let custom: Vec<LspServerConfig> = CUSTOM_CONFIGS.lock().clone();
    let project = load_project_custom(dir);
    crate::extensions::merge_lsp_sources(builtins, &extensions, &custom, &project)
}

pub fn all_sourced_configs() -> Vec<SourcedConfig> {
    all_sourced_configs_for(None)
}

pub fn all_configs_for(dir: Option<&str>) -> Vec<LspServerConfig> {
    all_sourced_configs_for(dir)
        .into_iter()
        .map(|s| s.config)
        .collect()
}

pub fn all_configs() -> Vec<LspServerConfig> {
    all_configs_for(None)
}

/// Whether `name` is contributed by an installed, enabled extension.
///
/// Lets a writer refuse a change it cannot persist: `lsp_set_enabled` on an
/// extension's server would otherwise look like it worked while writing back an
/// unchanged custom list, and the toggle would revert on the next read.
pub fn extension_owner(name: &str) -> Option<String> {
    crate::extensions::cached_records()
        .into_iter()
        .filter(|r| r.active())
        .find_map(|record| {
            let id = record.id()?.to_string();
            record
                .manifest?
                .contributes
                .lsp_servers
                .iter()
                .any(|s| s.name == name)
                .then_some(id)
        })
}

pub fn is_builtin(name: &str) -> bool {
    default_lsp_configs().iter().any(|c| c.name == name)
}

#[tauri::command]
pub async fn lsp_save_custom_server(config: LspServerConfig) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut configs = CUSTOM_CONFIGS.lock();
        configs.retain(|c| c.name != config.name);
        configs.push(config.clone());
        save_custom_to_disk(&configs)?;
        Ok(serde_json::json!({ "ok": true, "name": config.name }))
    })
    .await
    .map_err(|e| format!("lsp_save_custom_server join failed: {}", e))?
}

#[tauri::command]
pub async fn lsp_remove_custom_server(name: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut configs = CUSTOM_CONFIGS.lock();
        let before = configs.len();
        configs.retain(|c| c.name != name);
        save_custom_to_disk(&configs)?;
        Ok(serde_json::json!({ "ok": true, "removed": before > configs.len() }))
    })
    .await
    .map_err(|e| format!("lsp_remove_custom_server join failed: {}", e))?
}

#[tauri::command]
pub async fn lsp_set_enabled(name: String, enabled: bool) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // An extension's server has no entry of its own to flip: the record is
        // the extension manifest, and the toggle that governs it is the
        // extension's. Falling through to `CUSTOM_CONFIGS` here would find
        // nothing, rewrite the user's `servers` list unchanged, and answer "ok" —
        // a toggle that looks like it worked and reverts on the next read.
        if let Some(extension_id) = extension_owner(&name) {
            return Err(format!(
                "'{}' is contributed by the extension '{}' — enable or disable the extension \
                 in Settings instead of the server",
                name, extension_id
            ));
        }
        if is_builtin(&name) {
            let mut disabled = DISABLED_BUILTIN.lock();
            disabled.retain(|n| n != &name);
            if !enabled {
                disabled.push(name.clone());
            }
            save_disabled_to_disk(&disabled)?;
        } else {
            let mut configs = CUSTOM_CONFIGS.lock();
            if let Some(c) = configs.iter_mut().find(|c| c.name == name) {
                c.enabled = enabled;
            }
            save_custom_to_disk(&configs)?;
        }
        Ok(serde_json::json!({ "ok": true, "name": name, "enabled": enabled }))
    })
    .await
    .map_err(|e| format!("lsp_set_enabled join failed: {}", e))?
}

/// One row of `lsp_list_servers`: a configured server, joined against what the
/// process is actually doing with it.
///
/// Split out of the command because the *shape* is the contract here and the
/// command needs an `AppHandle` to produce it. `name` / `running` / `server_id`
/// and the rest are load-bearing for the frontend and must not be renamed or
/// dropped; `last_error` is added, never substituted. `source` is a parameter
/// rather than a lookup so a row can be produced over a fixed set of configs in
/// a test without consulting the developer's home directory.
fn server_row(
    config: &LspServerConfig,
    source: &ConfigSource,
    server_id: Option<String>,
    failure: Option<&super::LspStartFailure>,
) -> serde_json::Value {
    let (source, extension_id) = source.row();
    serde_json::json!({
        "name": config.name,
        "language_id": config.language_id,
        "command": config.command,
        "args": config.args,
        "file_extensions": config.file_extensions,
        "initialization_options": config.initialization_options,
        "enabled": config.enabled,
        "builtin": is_builtin(&config.name),
        // Which of the three sources this row came from, so the Settings list
        // can label an extension's server as such instead of calling it
        // "custom" and leaving the user to guess who owns it.
        "source": source,
        "extension_id": extension_id,
        "running": server_id.is_some(),
        "server_id": server_id,
        // Why the last attempt to start this language's server failed, verbatim
        // from the failure path — a missing binary, a rustup proxy that exited
        // before answering `initialize`, a crash with its stderr tail. `null`
        // when there is nothing to report, which is the only honest answer for a
        // healthy server: it must not share a shape with a server that has
        // never been tried.
        //
        // Outlives the server entry on purpose. `LSP_MANAGER` evicts a server the
        // moment its stdout closes, so a crash would erase its own explanation
        // and leave a row that says `running: false` and nothing else — the same
        // blank state as a server that was never started.
        "last_error": failure.map(|f| f.message.clone()),
        "last_error_at": failure.map(|f| f.at_unix_ms),
    })
}

/// Every configured server as a row, in registry order.
///
/// `configs` is a parameter rather than a call to [`all_sourced_configs`] so the
/// shape can be pinned over a fixed set of configs — that call reads the user's
/// own `~/.haru/lsp.json` and `~/.haru/extensions/`, and a test whose fixture
/// depends on the developer's home directory is a test that fails on someone
/// else's machine.
///
/// `running` is `language_id -> server_id` for what is in the manager right now,
/// which is also what makes the eviction note above observable: a language absent
/// from this map is a language whose server is gone, and it still gets a row.
fn server_rows(
    configs: Vec<SourcedConfig>,
    running: &HashMap<String, String>,
) -> Vec<serde_json::Value> {
    configs
        .into_iter()
        .map(|sourced| {
            let server_id = running.get(&sourced.config.language_id).cloned();
            let failure = super::last_start_failure(&sourced.config.language_id);
            server_row(
                &sourced.config,
                &sourced.source,
                server_id,
                failure.as_ref(),
            )
        })
        .collect()
}

#[tauri::command]
pub async fn lsp_list_servers(
    _app: AppHandle,
    dir: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // An agent or the user may have edited `~/.haru/lsp.json` since the last
        // read. Reloading here is what makes "install then configure" finish
        // without an app restart.
        reload_registry_from_disk();
        let running: HashMap<String, String> = {
            let mgr = super::LSP_MANAGER.lock();
            mgr.iter()
                .map(|(id, s)| (s.language_id.clone(), id.clone()))
                .collect()
        };
        Ok(server_rows(
            all_sourced_configs_for(dir.as_deref()),
            &running,
        ))
    })
    .await
    .map_err(|e| format!("lsp_list_servers join failed: {}", e))?
}

/// Force a re-read of the global registry. Project entries are already read on
/// every list, so this exists for the explicit "reload after editing" action.
#[tauri::command]
pub async fn lsp_reload_config() -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        reload_registry_from_disk();
        Ok(serde_json::json!({
            "ok": true,
            "path": registry_file().to_string_lossy(),
        }))
    })
    .await
    .map_err(|e| format!("lsp_reload_config join failed: {}", e))?
}

/// A `which`/`where.exe` probe takes the name as a single argv entry (no shell),
/// and only bare binary names / paths are meaningful input. Anything carrying
/// shell metacharacters is rejected instead of being resolved.
fn valid_binary_token(name: &str) -> Result<&str, String> {
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '\\' | ':'));
    if !ok {
        return Err(format!(
            "invalid binary name '{}' — expected a plain command name, e.g. 'rust-analyzer' \
             (allowed: letters, digits, and . _ - / \\ :)",
            name
        ));
    }
    Ok(name)
}

#[tauri::command]
pub async fn lsp_check_binary(command: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let command = valid_binary_token(&command)?.to_string();
        #[cfg(windows)]
        let probe = crate::proc::hidden_cmd("where.exe").arg(&command).output();
        #[cfg(not(windows))]
        let probe = crate::proc::hidden_cmd("which").arg(&command).output();
        match probe {
            Ok(out) if out.status.success() => {
                Ok(serde_json::json!({ "found": true, "path": String::from_utf8_lossy(&out.stdout).trim() }))
            }
            _ => Ok(serde_json::json!({ "found": false, "path": null })),
        }
    })
    .await
    .map_err(|e| format!("lsp_check_binary join failed: {}", e))?
}

/// Start (or reuse) a debounced watcher on a project dir that syncs changed
/// files into running language servers.
pub fn watch_dir_inner(app: AppHandle, dir: &str) {
    let key = dir.to_string();
    {
        let watchers = WATCHERS.lock();
        if watchers.contains_key(&key) {
            return;
        }
    }

    let app_for_cb = app.clone();
    let dir_for_cb = dir.to_string();
    let on_change = move |path: PathBuf, is_delete: bool| {
        if is_delete {
            return;
        }
        let Some(path_str) = path.to_str() else {
            return;
        };
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if ext.is_empty()
            || !all_configs_for(Some(&dir_for_cb))
                .iter()
                .any(|c| c.enabled && c.file_extensions.contains(&ext))
        {
            return;
        }
        // A running server gets the new text; a language with no server is left
        // alone. Auto-starting here would turn "an agent wrote a .rs file" into a
        // managed download for a server the user never opened — see
        // `sync_running_file_blocking`. `check_diagnostics` and the editor remain
        // the explicit paths that may start one.
        if super::sync_running_file_blocking(&app_for_cb, &dir_for_cb, path_str).is_ok() {
            // The watcher is also the only place a save is observable (monaco
            // has no save event), and a save is what makes a server recompute
            // diagnostics and semantic tokens.
            let _ = super::notify_save_blocking(&app_for_cb, path_str);
        }
    };

    let watcher = match crate::indexer::watcher::WorkspaceWatcher::start(dir, on_change) {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!("LSP watcher failed for {}: {}", dir, e);
            return;
        }
    };
    WATCHERS.lock().insert(key, LspWatch { _watch: watcher });
}

#[tauri::command]
pub async fn lsp_watch_dir(app: AppHandle, dir: String) -> Result<serde_json::Value, String> {
    watch_dir_inner(app, &dir);
    Ok(serde_json::json!({ "ok": true, "dir": dir }))
}

#[tauri::command]
pub async fn lsp_unwatch_dir(dir: String) -> Result<serde_json::Value, String> {
    let removed = WATCHERS.lock().remove(&dir).is_some();
    Ok(serde_json::json!({ "ok": true, "removed": removed }))
}

/// Manually sync a single file into its language server (editor saves, agent
/// writes, or user-triggered refresh).
#[tauri::command]
pub async fn lsp_sync_file(
    app: AppHandle,
    dir: String,
    path: String,
) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        sync_file_blocking(&app, &dir, &path)?;
        Ok(serde_json::json!({ "ok": true, "path": path }))
    })
    .await
    .map_err(|e| format!("lsp_sync_file join failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::{server_row, server_rows, ConfigSource, LspServerConfig, SourcedConfig};
    use crate::lsp::{record_start_failure, LspStartFailure};
    use std::collections::HashMap;

    /// A language id of this test's own, so the process-wide failure store — read
    /// by every one of these tests, and written to by the rest of the `lsp`
    /// module's suite — cannot decide what is asserted here.
    const BROKEN: &str = "haru-test-registry-broken";
    const HEALTHY: &str = "haru-test-registry-healthy";

    fn config(language_id: &str) -> LspServerConfig {
        LspServerConfig {
            name: format!("{language_id} server"),
            language_id: language_id.to_string(),
            command: "haru-test-language-server".into(),
            args: vec!["--stdio".into()],
            file_extensions: vec!["harutest".into()],
            initialization_options: None,
            enabled: true,
            root_uri: None,
        }
    }

    /// Wrap a fixture config with the provenance a user entry would carry.
    fn sourced(config: LspServerConfig) -> SourcedConfig {
        SourcedConfig {
            config,
            source: ConfigSource::User,
        }
    }

    /// The gap this row shape exists to close: a server that cannot start has to
    /// be able to say why, in the one place the user goes to look.
    ///
    /// `running: false` with an empty `server_id` *is* the evicted-server case —
    /// `LSP_MANAGER` drops a crashed server's entry before anything can render it,
    /// so if the reason lived there it would be gone by the time it was read.
    #[test]
    fn a_server_that_failed_reports_the_reason_it_failed() {
        let reason = "Failed to start LSP 'haru-test-language-server': The system cannot find the file specified.";
        record_start_failure(BROKEN, reason);

        let rows = server_rows(vec![sourced(config(BROKEN))], &HashMap::new());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["running"], false);
        assert!(rows[0]["server_id"].is_null(), "nothing is running for it");
        assert_eq!(rows[0]["last_error"], reason);
        assert!(
            rows[0]["last_error_at"].as_i64().is_some_and(|at| at > 0),
            "the row must carry when it failed, or a stale report reads as a fresh one: {}",
            rows[0]["last_error_at"]
        );
    }

    /// `null` is the only honest answer for a server with nothing to report, and
    /// it has to be distinguishable from a server that has never been tried —
    /// which is why the field is always present rather than omitted.
    #[test]
    fn a_healthy_server_reports_no_error() {
        let rows = server_rows(vec![sourced(config(HEALTHY))], &HashMap::new());
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0]["last_error"].is_null(),
            "a server that has not failed must not carry a reason: {}",
            rows[0]["last_error"]
        );
        assert!(rows[0]["last_error_at"].is_null());
    }

    /// `last_error` is a *last* failure, not a current one: a language that came
    /// back up still has the crash on record, and the row must not hide it.
    ///
    /// `running` and `last_error` are two independent facts and this is where they
    /// are decided separately. Whether an up server is *shown* as broken is the
    /// frontend's call — and it is the right one there, because the reason belongs
    /// to a process that no longer exists.
    #[test]
    fn a_recovered_server_still_carries_the_failure_it_recovered_from() {
        const RECOVERED: &str = "haru-test-registry-recovered";
        record_start_failure(
            RECOVERED,
            "the server exited (exit code: 1) after starting.",
        );

        let mut running = HashMap::new();
        running.insert(RECOVERED.to_string(), format!("{RECOVERED}-abc123"));

        let rows = server_rows(vec![sourced(config(RECOVERED))], &running);
        assert_eq!(rows[0]["running"], true);
        assert_eq!(rows[0]["server_id"], format!("{RECOVERED}-abc123"));
        assert_eq!(
            rows[0]["last_error"],
            "the server exited (exit code: 1) after starting."
        );
    }

    /// Every field the frontend already reads, asserted present on every row.
    /// `LspServerInfo` and the Settings row are built on all of them, so a rename
    /// or a drop is a silent break on the frontend and nothing else would say so.
    #[test]
    fn the_fields_the_frontend_reads_are_all_still_there() {
        let row = server_row(
            &config(HEALTHY),
            &ConfigSource::User,
            Some("rust-abc123".into()),
            Some(&LspStartFailure {
                message: "boom".into(),
                at_unix_ms: 7,
            }),
        );
        for field in [
            "name",
            "language_id",
            "command",
            "args",
            "file_extensions",
            "initialization_options",
            "enabled",
            "builtin",
            "source",
            "extension_id",
            "running",
            "server_id",
            "last_error",
            "last_error_at",
        ] {
            assert!(row.get(field).is_some(), "missing field: {field}");
        }
        assert_eq!(row["name"], "haru-test-registry-healthy server");
        assert_eq!(row["language_id"], HEALTHY);
        assert_eq!(row["command"], "haru-test-language-server");
        assert_eq!(row["args"], serde_json::json!(["--stdio"]));
        assert_eq!(row["file_extensions"], serde_json::json!(["harutest"]));
        assert!(row["initialization_options"].is_null());
        assert_eq!(row["enabled"], true);
        // `is_builtin` answers from the shipped defaults, so a fixture name is
        // never one — which is itself worth pinning.
        assert_eq!(row["builtin"], false);
        assert_eq!(row["source"], "user");
        assert!(row["extension_id"].is_null());
        assert_eq!(row["running"], true);
        assert_eq!(row["server_id"], "rust-abc123");
        assert_eq!(row["last_error"], "boom");
        assert_eq!(row["last_error_at"], 7);
    }

    /// The one thing a second source of truth for LSP servers would take away:
    /// the ability to tell, from a single row, who owns this server. `source`
    /// names the origin and `extension_id` names the extension — a row claiming
    /// to be extension-contributed without naming it answers nothing.
    #[test]
    fn an_extension_contributed_row_names_its_extension() {
        let row = server_row(
            &config(HEALTHY),
            &ConfigSource::Extension {
                extension_id: "acme.rust-lang".into(),
            },
            None,
            None,
        );
        assert_eq!(row["source"], "extension");
        assert_eq!(row["extension_id"], "acme.rust-lang");
    }

    /// A built-in says so, and claims no extension.
    #[test]
    fn a_builtin_row_names_no_extension() {
        let row = server_row(&config(HEALTHY), &ConfigSource::Builtin, None, None);
        assert_eq!(row["source"], "builtin");
        assert!(row["extension_id"].is_null());
    }
}
