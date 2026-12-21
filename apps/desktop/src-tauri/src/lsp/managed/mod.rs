//! Managed LSP runtimes: Node, language-server packages, and the machinery that
//! gets them onto disk safely.
//!
//! This is the *managed* path, added alongside the existing npm/rustup/go
//! installer in `install.rs`, which stays exactly where it was and remains the
//! one-click path for every server HARU does not manage itself.
//!
//! Why any of this exists: a language server is a program, and publishers ship
//! them in two incompatible shapes.
//!
//!  * **Node programs**, which is why there is a managed runtime at all: pyright
//!    publishes **no** platform binaries, only `*.tgz` npm packages that need an
//!    interpreter. A user without Node cannot use the Python language server, and
//!    "install Node first" is not an answer an editor can give on their behalf
//!    every time they open a `.py`.
//!  * **Standalone binaries** — rust-analyzer, one per platform, each with a
//!    GitHub `digest`. These need *no* runtime, and demanding one would be telling
//!    a user to install a toolchain for features that need none.
//!
//! [`runtime_for`] is the single place that distinction is acted on, and it runs
//! before any install: a native server must never cost the user a Node download,
//! and a Node download nobody executes is invisible, so nothing downstream would
//! catch it.
//!
//! The design rules, each of which exists because its absence is a specific
//! failure:
//!
//!  * **Two-phase resolve.** [`resolve`] returns something usable immediately
//!    plus an optional detached upgrade, so a cold start is never slower than
//!    the last good install — and a bad network cannot make the editor wait.
//!  * **Three-tier start.** Cached ? detached upgrade; upgrade failed ? fall
//!    back to the previously downloaded version; nothing cached ? block.
//!    [`status::report`] is that decision, as a pure function.
//!  * **Verify before publish.** Every download lands as `.tmp-*`, is hashed
//!    while it streams, is checked against `SHASUMS256.txt` or GitHub's asset
//!    `digest`, and only then is renamed into place. A crash leaves an inert
//!    file, never a half-written binary.
//!  * **Smoke test the exact command.** The `(program, args)` pair that will be
//!    published is the one that gets a real `initialize` first, so `Ready` means
//!    the process was observed speaking LSP — for a native binary as much as for
//!    a Node one.
//!  * **Never evict what is running.** [`store::eviction_plan`] takes the
//!    in-use version as an argument and refuses to include it.
//!  * **Escape hatch.** An explicitly configured binary path short-circuits
//!    everything: no resolve, no download, no status events.

pub mod archive;
pub mod digest;
pub mod download;
pub mod node;
pub mod npm;
pub mod release;
pub mod server;
pub mod status;
pub mod store;

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

use super::registry;
use node::NodeRuntime;
use server::ServerBinary;
use status::{Phase, ResolveReport};

/// How long a detached upgrade may run before it is abandoned. Zed uses a
/// similar budget: the download is for a *later* session, and a worker pinned
/// for minutes on a slow link is worse than no upgrade at all. Each step carries
/// its own deadline too (`download::DOWNLOAD_DEADLINE`), so this bounds the sum.
pub const UPGRADE_BUDGET: Duration = Duration::from_secs(180);

/// How long a *blocking* install may take when nothing is cached. Generous
/// because the alternative is a language server that never appears, and bounded
/// so a hung network cannot pin a server start forever.
pub const COLD_INSTALL_BUDGET: Duration = Duration::from_secs(600);

/// Rename with a short Windows retry budget.
///
/// The managed upgrade renames the live install aside before publishing the new
/// one. On Windows that rename fails with `Access is denied` while a previous
/// language-server process still holds a file in the directory — the exact
/// `os error 5` that used to strand a managed install and fall back to the
/// broken PATH shim. A held handle usually clears in a few hundred milliseconds
/// after the process is told to stop, so retry before declaring the install
/// unrecoverable. The whole sequence stays bounded and still leaves the old
/// install in place on failure.
pub(crate) fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut delay = Duration::from_millis(80);
    let mut last: Option<std::io::Error> = None;
    for attempt in 0..4 {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) => {
                last = Some(error);
                if attempt < 3 {
                    std::thread::sleep(delay);
                    delay = delay.saturating_mul(3);
                }
            }
        }
    }
    Err(last.expect("at least one rename attempt ran"))
}

/// Where `lsp-dl-status` events go.
///
/// Abstracted so the whole resolve path — including the three-tier fallback — is
/// drivable in a unit test with no Tauri event loop, the same way
/// `dap::session::DapEventSink` is.
pub trait StatusSink: Send + Sync + 'static {
    fn emit_status(&self, language_id: &str, report: &ResolveReport);
}

/// Production sink: forwards to the Tauri event loop.
pub struct TauriStatusSink(pub AppHandle);

impl StatusSink for TauriStatusSink {
    fn emit_status(&self, language_id: &str, report: &ResolveReport) {
        let payload = status::DownloadStatusEvent::new(language_id, report);
        // A frontend that is not listening yet must not break an install, so a
        // serialisation or emit failure is swallowed rather than propagated.
        if let Ok(value) = serde_json::to_value(&payload) {
            let _ = self.0.emit("lsp-dl-status", value);
        }
    }
}

/// `~/.haru/lsp.json` ? `{"managed": {"python": {"binary": "/path/to/pyright-langserver"}}}`.
///
/// The `binary` field alone, with no view of whether the file is there. Kept as
/// its own function because "what is pinned" and "what can be spawned" are
/// different questions - see [`configured_command`], which answers the second.
///
/// A configured path that does not exist returns `None`, so the caller falls
/// through to the managed path: that path's own error is the more useful one.
pub fn configured_binary_path(language_id: &str) -> Option<PathBuf> {
    // Records are written only by the private npm installer (`npm::install_language`),
    // so a language with no private source cannot have a record that is still
    // valid—anything left is from an older build with a different installer.
    // TOML is the live case: `@taplo/cli` is the formatter, not the language
    // server, and an old record pointing at it would override the standalone
    // `taplo` on PATH and reproduce the silent-exit failure.
    if npm::source_for(language_id).is_none() && !server::is_managed(language_id) {
        return None;
    }
    let raw = registry::managed_record(language_id)?.binary;
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    path.is_file().then_some(path)
}

/// The spawnable pair a `managed` record describes.
///
/// Three shapes, all from the same record:
///  * `runtime` + `binary` + `args` ? `(<runtime>, [binary, ...args])`. This is
///    the Node-hosted shape, and it exists because of a Windows trap: npm's shims
///    are `<prefix>/<name>.cmd`, `lsp::start_server_blocking` spawns through
///    `proc::hidden_cmd` (a bare `Command::new`, no `PATHEXT`), so a recorded
///    `.cmd` is unspawnable no matter what is on PATH. Recording `node.exe` and
///    handing it the package's JS file as argv[1] is the only shape that starts.
///  * `binary` + `args` ? `(<binary>, args)`, a plain native binary.
///  * `binary` alone ? `(<binary>, <the language's shipped args>)`.
///
/// The last case is why the args are looked up rather than defaulted to
/// `--stdio`: rust-analyzer takes none, `sql-language-server` needs
/// `up --method stdio`, and `bash-language-server` needs `start`. Inventing
/// `--stdio` for those spawns a process that never speaks LSP.
pub fn configured_command(language_id: &str) -> Option<(String, Vec<String>)> {
    // The existence check is [`configured_binary_path`]'s, deliberately: two
    // answers to "is this pinned path usable" would drift, and this function is
    // the one that decides what gets spawned.
    let binary = configured_binary_path(language_id)?;
    let record = registry::managed_record(language_id)?;
    match record
        .runtime
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        Some(runtime) => {
            if !Path::new(runtime).is_file() {
                return None;
            }
            let mut args = vec![binary.to_string_lossy().into_owned()];
            args.extend(record.args.unwrap_or_else(|| configured_args(language_id)));
            Some((runtime.to_string(), args))
        }
        None => Some((
            binary.to_string_lossy().into_owned(),
            record.args.unwrap_or_else(|| configured_args(language_id)),
        )),
    }
}

/// The arguments a language's shipped config uses.
///
/// `default_lsp_configs()` first and `lsp_support::extra_lsp_configs()` second,
/// because five of the languages HARU spawns servers for (php, ruby, vue,
/// svelte, shellscript) live only in the second table - and `shellscript` and
/// `ruby` both take a subcommand rather than `--stdio`.
pub(crate) fn configured_args(language_id: &str) -> Vec<String> {
    super::default_lsp_configs()
        .into_iter()
        .chain(crate::lsp_support::extra_lsp_configs())
        .find(|c| c.language_id == language_id)
        .map(|c| c.args)
        .unwrap_or_else(|| vec!["--stdio".to_string()])
}

/// The `lsp_runtime_info` payload.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeInfo {
    /// Node's version, without the `v`. Managed or system, whichever is in use.
    pub node_version: Option<String>,
    /// Absolute path to the `node` executable.
    pub node_path: Option<String>,
    /// True when HARU manages the Node in use. False when it is the system's.
    pub managed: bool,
    /// True when the Node version was verified against `SHASUMS256.txt` and
    /// passed its `--version` smoke test. False for a system Node, whose
    /// provenance HARU cannot check.
    pub verified: bool,
    /// The store root, so the UI can show where installs live.
    pub root: String,
    /// Node versions currently installed, newest first.
    pub installed_versions: Vec<String>,
    /// Staged `.tmp-*` files removed by the last sweep. Zero is the healthy case.
    pub swept_temp_files: usize,
}

#[tauri::command]
pub async fn lsp_runtime_info() -> Result<RuntimeInfo, String> {
    tauri::async_runtime::spawn_blocking(|| Ok(runtime_info()))
        .await
        .map_err(|e| format!("lsp_runtime_info join failed: {}", e))?
}

/// The languages HARU can install on its own, straight from the backend table.
///
/// The frontend must not keep its own copy of this list. A stale frontend
/// list is the worst kind of bug here: it advertises "HARU will fetch this"
/// for a language with no managed artifact, the request comes back empty,
/// and the user is left with silence where an install used to be promised.
#[tauri::command]
pub fn lsp_managed_catalog() -> Vec<String> {
    server::managed_servers()
        .iter()
        .map(|s| s.id.to_string())
        .collect()
}

/// Gather runtime state without touching the network.
///
/// Safe to call on every settings render: it reads two directories and starts no
/// downloads. The `.tmp-*` sweep lives here rather than in a dedicated startup
/// hook so it happens on the first thing the UI asks for, with no new lifecycle
/// to register and no chance of it being forgotten.
pub fn runtime_info() -> RuntimeInfo {
    let swept = download::sweep_stale_temp_files(&store::lsp_root()).len();
    let versions: Vec<String> = store::installed_node_versions()
        .into_iter()
        .map(|i| i.version)
        .collect();
    let root = store::lsp_root().to_string_lossy().into_owned();
    match node::installed() {
        Some(managed) => RuntimeInfo {
            node_version: Some(managed.version.clone()),
            node_path: Some(managed.program()),
            managed: true,
            // An empty digest cannot happen for a published install — the
            // manifest is only written after verification — so this is a
            // belt-and-braces check on our own bookkeeping.
            verified: !managed.sha256.is_empty(),
            root,
            installed_versions: versions,
            swept_temp_files: swept,
        },
        None => {
            // No managed runtime: report what the system provides, honestly
            // marked unverified, so the UI can explain the difference rather
            // than claim a guarantee it does not have.
            let system = node::system_runtime();
            RuntimeInfo {
                node_version: system.as_ref().map(|s| s.version.clone()),
                node_path: system.as_ref().map(|s| s.program()),
                managed: false,
                verified: false,
                root,
                installed_versions: versions,
                swept_temp_files: swept,
            }
        }
    }
}

/// A background install, detached from the caller.
pub struct DownloadHandle {
    receiver: std::sync::mpsc::Receiver<ResolveReport>,
}

impl DownloadHandle {
    /// Poll for a finished install without blocking. `None` while it is still
    /// running, which the UI renders as the spinner.
    pub fn try_finish(&self) -> Option<ResolveReport> {
        self.receiver.try_recv().ok()
    }

    /// Wait for the install, bounded. For callers that genuinely need the
    /// outcome and can afford to wait.
    pub fn wait(self, budget: Duration) -> Option<ResolveReport> {
        self.receiver.recv_timeout(budget).ok()
    }
}

/// The two-phase resolve result: something usable *now*, plus an optional
/// upgrade still running behind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The spawnable pair. Present whenever the language can run at all.
    pub command: Option<(String, Vec<String>)>,
    /// The version actually in use. On a fallback this is the *older* version.
    pub version: Option<String>,
    /// True while a background install is still running.
    pub downloading: bool,
    /// Why nothing is usable, when nothing is.
    pub error: Option<String>,
}

/// What to do when nothing at all is cached for a language.
///
/// Two callers, two honest answers, and the difference is the whole reason
/// there are two:
///  * [`ColdStart::Detach`] is what `lsp_resolve_binary` uses. The command's
///    contract is that it never blocks, so a cold start returns `path: null`
///    with `downloading: true` and the caller reacts to `lsp-dl-status`.
///  * [`ColdStart::Wait`] is what the server-start path uses. A language server
///    cannot start without a binary, so there is nothing to detach *from* — the
///    only alternative is a language that silently never works.
///  * [`ColdStart::Reject`] is the same start path when the user has turned
///    automatic installs off. Nothing is downloaded; the caller is handed the
///    reason so it can fail the start out loud instead of reaching for the
///    network on the user's behalf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColdStart {
    /// Return immediately and install in the background.
    Detach,
    /// Block up to the budget, then fail.
    Wait(Duration),
    /// Never install; report why the server cannot start.
    Reject,
}

/// The two network-dependent steps a resolve can take, supplied by the caller.
///
/// Both are parameters rather than direct calls so the *decision* logic — the
/// escape hatch, the two-phase cached path, the cold detach/wait split, the
/// fallback — can be exercised with no network and no Tauri event loop. That
/// logic is the part that is hardest to eyeball and easiest to break.
pub struct Steps<U, W> {
    /// Called when a cached binary is returned: the detached upgrade.
    pub upgrade: U,
    /// Called when nothing is cached and the caller chose to wait.
    pub cold_install: W,
}

/// A testable resolve.
pub fn resolve_with<U, W>(
    language_id: &str,
    cold: ColdStart,
    sink: Arc<dyn StatusSink>,
    steps: Steps<U, W>,
) -> Resolved
where
    U: FnOnce(String) -> ResolveReport + Send + 'static,
    W: FnOnce() -> Result<ServerBinary, String> + Send + 'static,
{
    let sink = &sink;
    // 1. The escape hatch, ahead of everything: no resolve, no download, no
    // status events.
    if let Some(command) = configured_command(language_id) {
        return Resolved {
            command: Some(command),
            version: None,
            downloading: false,
            error: None,
        };
    }

    // A language HARU does not manage: this command has nothing to say, and
    // `lsp_install_server` / PATH remain the answer.
    if server::spec_for(language_id).is_none() {
        return Resolved {
            command: None,
            version: None,
            downloading: false,
            error: None,
        };
    }

    let cached_runtime = node::installed();
    // A native server ignores the runtime entirely, so `None` here — a machine
    // with no Node at all — is a normal answer for rust-analyzer rather than a
    // reason to skip the lookup. Gating this on a managed runtime existing is
    // what would make an installed native server permanently invisible.
    let cached_server = server::installed_binary(language_id, cached_runtime.as_ref());

    // 2. Cached: return it *now*, with the upgrade detached behind it.
    if let Some(binary) = cached_server {
        let version = binary.version.clone();
        let Steps { upgrade, .. } = steps;
        let lang = language_id.to_string();
        // The upgrade closure re-discovers the runtime on the worker thread, so
        // this snapshot cannot outlive what is actually installed.
        // A `Reject` policy means "use what is on disk and touch nothing": an
        // upgrade is still a download, so it is skipped along with a cold
        // install.
        let started =
            cold != ColdStart::Reject && spawn_upgrade(lang, detach_upgrade(upgrade, language_id));
        return Resolved {
            command: Some(binary.command()),
            version: Some(version),
            downloading: started,
            error: None,
        };
    }

    // 3. Nothing cached. Either detach the install or wait for it, per `cold`.
    let Steps { cold_install, .. } = steps;
    match cold {
        ColdStart::Detach => {
            sink.emit_status(
                language_id,
                &ResolveReport::in_progress(Phase::CheckingForUpdate),
            );
            let lang = language_id.to_string();
            let sink = Arc::clone(sink);
            let started = spawn_upgrade(lang.clone(), move || {
                sink.emit_status(&lang, &ResolveReport::in_progress(Phase::Downloading));
                let report = match cold_install() {
                    Ok(binary) => ResolveReport::ready(binary.version),
                    Err(e) => ResolveReport::failed(e),
                };
                sink.emit_status(&lang, &report);
                report
            });
            Resolved {
                command: None,
                version: None,
                downloading: started,
                error: None,
            }
        }
        ColdStart::Reject => Resolved {
            command: None,
            version: None,
            downloading: false,
            error: Some(format!(
                "{} is not installed, and automatic installation is off. Install it from \
                 Settings → Language Servers, or turn automatic installs back on.",
                language_id
            )),
        },
        ColdStart::Wait(_) => {
            sink.emit_status(
                language_id,
                &ResolveReport::in_progress(Phase::CheckingForUpdate),
            );
            match cold_install() {
                Ok(binary) => {
                    let version = binary.version.clone();
                    sink.emit_status(language_id, &ResolveReport::ready(&version));
                    Resolved {
                        command: Some(binary.command()),
                        version: Some(version),
                        downloading: false,
                        error: None,
                    }
                }
                Err(e) => {
                    sink.emit_status(language_id, &ResolveReport::failed(e.clone()));
                    Resolved {
                        command: None,
                        version: None,
                        downloading: false,
                        error: Some(e),
                    }
                }
            }
        }
    }
}

/// Move the caller's one-shot upgrade closure onto the detached worker,
/// supplying the language id it asked for.
fn detach_upgrade<U>(
    upgrade: U,
    language_id: &str,
) -> impl FnOnce() -> ResolveReport + Send + 'static
where
    U: FnOnce(String) -> ResolveReport + Send + 'static,
{
    let lang = language_id.to_string();
    move || upgrade(lang)
}

/// Steps wired to the real network. Both share the language, so each closure
/// captures its own copy.
fn production_steps(
    app: &AppHandle,
    language_id: &str,
) -> Steps<
    impl FnOnce(String) -> ResolveReport + Send + 'static,
    impl FnOnce() -> Result<ServerBinary, String> + Send + 'static,
> {
    let lang_upgrade = language_id.to_string();
    let app_upgrade = app.clone();
    let lang_cold = language_id.to_string();
    let app_cold = app.clone();
    Steps {
        upgrade: move |_lang| {
            let runtime = node::installed();
            let fallback = server::installed_binary(&lang_upgrade, runtime.as_ref())
                .map(|b| b.version)
                .unwrap_or_default();
            run_upgrade(&app_upgrade, &lang_upgrade, &fallback)
        },
        cold_install: move || {
            let spec = server::spec_for(&lang_cold).ok_or("not a managed language")?;
            cold_install(&app_cold, &lang_cold, spec)
        },
    }
}

/// Resolve one language's binary for the command boundary: never blocks.
pub fn resolve_detached(app: &AppHandle, language_id: &str) -> Resolved {
    resolve_detached_with_policy(app, language_id, true)
}

/// [`resolve_detached`], with the automatic-install policy.
///
/// `allow_install == false` is important here and not merely a label: the
/// detached form *starts* an install as a side effect, so a caller that only
/// wants to know what is already present must pass `false` or it will download
/// a server while asking whether one exists.
pub fn resolve_detached_with_policy(
    app: &AppHandle,
    language_id: &str,
    allow_install: bool,
) -> Resolved {
    let sink: Arc<dyn StatusSink> = Arc::new(TauriStatusSink(app.clone()));
    let cold = if allow_install {
        ColdStart::Detach
    } else {
        ColdStart::Reject
    };
    resolve_with(language_id, cold, sink, production_steps(app, language_id))
}

/// Resolve one language's binary for the server-start path: blocks only when
/// nothing is cached, which is the one case where blocking is the only option.
pub fn resolve_for_start(app: &AppHandle, language_id: &str) -> Resolved {
    resolve_for_start_with_policy(app, language_id, true)
}

/// [`resolve_for_start`], with the user's automatic-install policy.
///
/// `allow_install == false` turns a cold start into [`ColdStart::Reject`]: the
/// only thing that happens is a precise reason. An explicit manual install
/// (`lsp_install_server` / `lsp_install_private`) never goes through this path,
/// so opting out of automatic installs does not disable the buttons.
pub fn resolve_for_start_with_policy(
    app: &AppHandle,
    language_id: &str,
    allow_install: bool,
) -> Resolved {
    let sink: Arc<dyn StatusSink> = Arc::new(TauriStatusSink(app.clone()));
    let cold = if allow_install {
        ColdStart::Wait(COLD_INSTALL_BUDGET)
    } else {
        ColdStart::Reject
    };
    resolve_with(language_id, cold, sink, production_steps(app, language_id))
}

/// Whether a managed language already has something spawnable on disk.
///
/// "On disk" includes a user-configured path and an installed managed tree; it
/// deliberately does **not** include a PATH binary, because the managed resolve
/// never falls back to one. Used to refuse a start under an install opt-out
/// before any network step is attempted.
pub fn has_cached_binary(language_id: &str) -> bool {
    if configured_command(language_id).is_some() {
        return true;
    }
    if server::spec_for(language_id).is_none() {
        return false;
    }
    let runtime = node::installed();
    server::installed_binary(language_id, runtime.as_ref()).is_some()
}

// One detached upgrade per language per process. Without this, opening a `.py`
// file in six tabs fires six identical 38 MB downloads.
lazy_static::lazy_static! {
    static ref UPGRADE_IN_FLIGHT: parking_lot::Mutex<std::collections::HashSet<String>> =
        parking_lot::Mutex::new(std::collections::HashSet::new());
}

/// Kick off a detached upgrade, at most one per language per process. Returns
/// whether one was actually started, which is what `downloading` reports.
fn spawn_upgrade<F>(language_id: String, upgrade: F) -> bool
where
    F: FnOnce() -> ResolveReport + Send + 'static,
{
    if !UPGRADE_IN_FLIGHT.lock().insert(language_id.clone()) {
        return false; // already upgrading
    }
    // The guard runs whatever the outcome, so a failed upgrade does not wedge
    // the language into "never try again" for the life of the process.
    struct Guard(String);
    impl Drop for Guard {
        fn drop(&mut self) {
            UPGRADE_IN_FLIGHT.lock().remove(&self.0);
        }
    }

    let worker_id = language_id.clone();
    std::thread::Builder::new()
        .name(format!("lsp-managed-{}", language_id))
        .spawn(move || {
            let _guard = Guard(worker_id);
            upgrade();
        })
        .is_ok()
}

/// The upgrade itself, with the fallback decision in one place.
///
/// `Failed` is reported **only** when the previously downloaded version cannot
/// be used either — see [`status::report`].
fn run_upgrade(app: &AppHandle, language_id: &str, fallback_version: &str) -> ResolveReport {
    let sink = TauriStatusSink(app.clone());
    let spec = match server::spec_for(language_id) {
        Some(s) => s,
        None => return status::report(Some(fallback_version), Some(Err("not managed"))),
    };
    // A native server resolves no runtime, so this is `None` for rust-analyzer
    // and is *not* a half-installed state. A Node-hosted one still falls back to
    // the system runtime so a partially installed state cannot panic.
    let runtime = match runtime_for(spec) {
        Ok(runtime) => runtime,
        Err(e) => {
            let report = status::report(Some(fallback_version), Some(Err(&e)));
            sink.emit_status(language_id, &report);
            return report;
        }
    };
    let report = run_upgrade_with(runtime.as_ref(), spec, language_id, fallback_version);
    sink.emit_status(language_id, &report);
    report
}

/// The upgrade body, split from the Tauri plumbing so it is testable.
fn run_upgrade_with(
    runtime: Option<&NodeRuntime>,
    spec: server::ServerSpec,
    language_id: &str,
    fallback_version: &str,
) -> ResolveReport {
    let provider = release::GithubProvider::new(spec.repo.0, spec.repo.1);
    let plan = match server::plan_download(&provider, spec) {
        Ok(plan) => plan,
        Err(e) => return status::report(Some(fallback_version), Some(Err(&e))),
    };
    // Already at the newest release? Then there is nothing to do, and saying so
    // without a request is the difference between a silent launch and one that
    // talks to GitHub every single time.
    if store::installed_server_versions(language_id)
        .iter()
        .any(|i| i.version == plan.version && i.record.resolves(&i.dir).is_some())
    {
        return ResolveReport::ready(plan.version);
    }
    match store::with_install_lock(|| server::install(spec, runtime)) {
        Ok(binary) => {
            let version = binary.version.clone();
            // Eviction happens here: after the new version is verified and has
            // answered a real `initialize`, and never for the version that was
            // in use when this started.
            let retired = store::retire_server_versions(language_id, Some(fallback_version));
            if !retired.is_empty() {
                tracing::info!(
                    "lsp managed: retired {} superseded {} install(s)",
                    retired.len(),
                    language_id
                );
            }
            ResolveReport::ready(version)
        }
        Err(e) => {
            tracing::warn!("lsp managed: {} upgrade failed: {}", language_id, e);
            status::report(Some(fallback_version), Some(Err(&e)))
        }
    }
}

/// Make sure a usable Node runtime exists, installing one if it does not.
/// Prefers an already-installed managed runtime, then the system's.
pub fn ensure_runtime() -> Result<NodeRuntime, String> {
    if let Some(managed) = node::installed() {
        return Ok(managed);
    }
    if let Some(system) = node::system_runtime() {
        // A system Node is usable but unverified. Adopting it is strictly better
        // than installing a duplicate, and `RuntimeInfo::verified == false` is
        // what keeps that honest.
        return Ok(system);
    }
    node::install(node::PINNED_NODE_VERSION)
}

/// A Node runtime satisfying a package's `engines.node` floor.
///
/// This is the TypeScript path and nothing else: a Node-hosted server that
/// declares a minimum engine cannot merely be "any Node". The order is the same
/// as [`ensure_runtime`] — an already-managed runtime, then the system's — but a
/// too-old candidate is skipped rather than adopted, and the fallback is HARU's
/// pinned managed Node (which is verified against that floor).
pub fn ensure_runtime_at_least(minimum: &str) -> Result<NodeRuntime, String> {
    if let Some(managed) = node::installed() {
        if managed.satisfies(minimum) {
            return Ok(managed);
        }
    }
    if let Some(system) = node::system_runtime() {
        if system.satisfies(minimum) {
            return Ok(system);
        }
    }
    let installed = node::install(node::PINNED_NODE_VERSION)?;
    if !installed.satisfies(minimum) {
        return Err(format!(
            "HARU's managed Node {} is older than the required {}",
            installed.version, minimum
        ));
    }
    Ok(installed)
}

/// The Node runtime a spec needs — `None` for a native server, and *no runtime
/// resolved at all*.
///
/// This is the one place that answers "does this language need Node", and it runs
/// **before** any install. That ordering is the point: rust-analyzer is a
/// self-contained binary, so resolving a runtime for it first would download and
/// verify ~93 MB of Node that no process will ever execute. The failure this
/// prevents is the mirror image of the one it fixes — telling a user to install a
/// 300 MB toolchain — and it happens silently, so nothing downstream would catch
/// it.
fn runtime_for(spec: server::ServerSpec) -> Result<Option<NodeRuntime>, String> {
    if !spec.needs_node {
        return Ok(None);
    }
    ensure_runtime()
        .map(Some)
        .map_err(|e| format!("installing the Node runtime: {}", e))
}

/// The full blocking install for a language, emitting a status per phase.
/// Only reached when nothing is cached, so there is no alternative to waiting.
fn cold_install(
    app: &AppHandle,
    language_id: &str,
    spec: server::ServerSpec,
) -> Result<ServerBinary, String> {
    let sink = TauriStatusSink(app.clone());
    sink.emit_status(language_id, &ResolveReport::in_progress(Phase::Downloading));
    let runtime = runtime_for(spec)?;
    store::with_install_lock(|| server::install(spec, runtime.as_ref()))
        .map_err(|e| format!("installing {}: {}", language_id, e))
}

/// The `lsp_resolve_binary` payload.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveBinaryDto {
    /// The spawnable program: the managed `node`, or the configured binary.
    pub path: Option<String>,
    /// Phase name — the same vocabulary as `lsp-dl-status`.
    pub status: String,
    /// True while a background install is in flight. The caller may poll, or
    /// listen for `lsp-dl-status`.
    pub downloading: bool,
    /// Arguments for `path`. For a Node-hosted server this leads with the entry
    /// point, so `(path, args)` is directly usable as an `LspServerConfig`.
    pub args: Vec<String>,
    /// Version in use.
    pub version: Option<String>,
    /// Why nothing is usable, when nothing is.
    pub error: Option<String>,
}

impl ResolveBinaryDto {
    /// The DTO a [`Resolved`] turns into. Split out because the mapping is where
    /// a "never blocks" claim could quietly become a lie.
    pub fn from_resolved(resolved: Resolved) -> Self {
        let has_command = resolved.command.is_some();
        let (path, args) = match resolved.command {
            Some((program, args)) => (Some(program), args),
            None => (None, Vec::new()),
        };
        Self {
            status: match &resolved.error {
                Some(_) => Phase::Failed.as_str().to_string(),
                // A usable binary with an upgrade in flight is **Ready**, with
                // the upgrade reported through `downloading` — not
                // `Downloading`. Calling it Downloading tells the user their
                // server is missing while it is running and answering; that
                // was the drift this assertion was written to catch.
                None if has_command => Phase::Ready.as_str().to_string(),
                None if resolved.downloading => Phase::Downloading.as_str().to_string(),
                None => Phase::Ready.as_str().to_string(),
            },
            path,
            downloading: resolved.downloading,
            args,
            version: resolved.version,
            error: resolved.error,
        }
    }
}

/// Resolve a language's binary. Never blocks.
///
/// For a managed language that is cached, this returns in well under a
/// millisecond with `downloading: true` while an upgrade runs behind it. For one
/// with nothing cached, it returns `path: null` immediately and the caller learns
/// when the install finishes from `lsp-dl-status` — the alternative, blocking
/// until a 38 MB download completes, is exactly what makes an editor feel broken
/// on a bad connection.
///
/// `allow_install` is the automatic-install policy. It is not cosmetic: the
/// detached form starts the install as a side effect. `false` answers "what is
/// already there" and starts nothing.
#[tauri::command]
pub async fn lsp_resolve_binary(
    app: AppHandle,
    id: String,
    allow_install: Option<bool>,
) -> Result<ResolveBinaryDto, String> {
    let allow_install = allow_install.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || {
        Ok(ResolveBinaryDto::from_resolved(
            resolve_detached_with_policy(&app, &id, allow_install),
        ))
    })
    .await
    .map_err(|e| format!("lsp_resolve_binary join failed: {}", e))?
}

#[cfg(test)]
mod tests;
