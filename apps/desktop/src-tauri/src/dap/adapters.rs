//! Debug adapter registry: defaults keyed by adapter type, merged with user
//! overrides from `~/.haru/dap.json` (mirrors the LSP registry pattern).

use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DapAdapterConfig {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub command: Vec<String>,
    /// "stdio" | "tcp"
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub detail: String,
    /// vscode-js-debug folder for the `node` adapter (dapDebugServer.js).
    #[serde(default)]
    pub js_debug_path: Option<String>,
    /// Real readiness verdict from `probe_adapter`, not a PATH hit. Computed
    /// after the registry merge, so a `dap.json` value for it is ignored.
    #[serde(default)]
    pub available: bool,
    /// Why the adapter is (not) available - actionable, e.g. the exact pip
    /// command the user has to run.
    #[serde(default)]
    pub probe_detail: String,
}

lazy_static! {
    static ref USER_OVERRIDES: Mutex<HashMap<String, DapAdapterConfig>> =
        Mutex::new(load_user_overrides());
}

fn home_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
}

pub fn registry_file() -> PathBuf {
    home_dir().join(".haru").join("dap.json")
}

fn load_user_overrides() -> HashMap<String, DapAdapterConfig> {
    let Ok(text) = std::fs::read_to_string(registry_file()) else {
        return HashMap::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return HashMap::new();
    };
    overrides_from_value(&value)
}

/// Accepts either `{"adapters": {"<type>": {...}}}` or a bare
/// `{"<type>": {...}}` mapping of adapter type to config.
fn overrides_from_value(value: &serde_json::Value) -> HashMap<String, DapAdapterConfig> {
    let empty = serde_json::Map::new();
    let map = value
        .get("adapters")
        .and_then(|a| a.as_object())
        .or_else(|| value.as_object())
        .unwrap_or(&empty);
    map.iter()
        .filter_map(|(k, v)| {
            let mut cfg = serde_json::from_value::<DapAdapterConfig>(v.clone()).ok()?;
            cfg.id = k.clone();
            Some((k.clone(), cfg))
        })
        .collect()
}

/// A bare adapter binary name is the only thing this probe can resolve. Names
/// carrying shell metacharacters are rejected rather than passed on: the probe
/// runs `which` with the name as a single argv entry, and `probe_binary` is
/// bool-shaped, so the rejection is reported through the log.
fn valid_binary_name(name: &str) -> bool {
    let ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '\\' | ':'));
    if !ok {
        tracing::warn!(
            name = %name,
            "rejecting debug adapter binary probe - not a plain command name"
        );
    }
    ok
}

/// Look a bare command name up on PATH and return the absolute path of the
/// first entry that exists. This mirrors what `spawn` would pick, which is why
/// the interpreter ranking resolves first and decides second: the *path* is the
/// thing that has to be judged, not the name.
pub fn resolve_binary(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    if name.contains('/') || name.contains('\\') {
        return Path::new(name).is_file().then(|| name.to_string());
    }
    if !valid_binary_name(name) {
        return None;
    }
    let (tool, args): (&str, Vec<&str>) = if cfg!(windows) {
        ("where.exe", vec![name])
    } else {
        ("which", vec![name])
    };
    let out = crate::proc::hidden_cmd(tool).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let listing = String::from_utf8_lossy(&out.stdout).into_owned();
    listing
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && Path::new(line).is_file())
        .map(str::to_string)
}

fn probe_binary(name: &str) -> bool {
    resolve_binary(name).is_some()
}

fn first_probe_ok(command: &[String]) -> bool {
    command.first().map(|c| probe_binary(c)).unwrap_or(false)
}

// -- Interpreter selection ----------------------------------------------------

/// Where a candidate interpreter came from. Declaration order is the priority
/// order: an explicit `dap.json` command always wins, then the Windows `py`
/// launcher, then a bare PATH hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum InterpreterSource {
    Override = 0,
    PyLauncher = 1,
    Path = 2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interpreter {
    pub executable: String,
    pub source: InterpreterSource,
}

/// MSYS2 / MinGW / Cygwin / Git-for-Windows pythons are never the right debug
/// target on Windows, and "first name on PATH wins" is exactly how one got
/// picked here. Rejected by path segment, not by file name, and without
/// rejecting `/usr/bin/python3` on real Unix.
pub fn is_foreign_shell_path(path: &str) -> bool {
    let norm = path.replace('/', "\\").to_ascii_lowercase();
    if norm
        .split('\\')
        .any(|seg| seg.starts_with("msys") || seg.starts_with("mingw") || seg.starts_with("cygwin"))
    {
        return true;
    }
    // Git for Windows ships an MSYS2 python under <install>\usr\bin.
    cfg!(windows) && norm.contains("\\git\\usr\\bin\\")
}

/// Pure ranking: drop foreign-shell interpreters, then order by source priority.
/// Stable within a source, so discovery order survives.
pub fn rank_interpreters(candidates: &[Interpreter]) -> Vec<Interpreter> {
    let mut out: Vec<Interpreter> = candidates
        .iter()
        .filter(|c| !is_foreign_shell_path(&c.executable))
        .cloned()
        .collect();
    out.sort_by_key(|c| c.source);
    out
}

const PY_LAUNCHER_PROBE: &str = "import sys; print(sys.executable)";
const DEBUGPY_PROBE: &str =
    "import debugpy,sys; print(getattr(debugpy,'__version__','?')); print(sys.executable)";
/// Short enough that a wedged interpreter cannot hold up the adapter list.
const PROBE_BUDGET: Duration = Duration::from_secs(5);
const LAUNCHER_BUDGET: Duration = Duration::from_secs(3);

struct Captured {
    status: std::process::ExitStatus,
    stdout: String,
    stderr: String,
}

/// Run a short probe with a hard wall-clock budget. `Command::output` has no
/// timeout, so the child is polled and killed on expiry - a wedged interpreter
/// must not hang the UI.
fn run_capture_timeout(cmd: &mut Command, budget: Duration) -> Result<Captured, String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    // Both pipes are drained on their own threads: leaving either unread would
    // block the child the moment it filled the OS pipe buffer.
    fn drain(pipe: Option<impl Read + Send + 'static>) -> Option<std::thread::JoinHandle<Vec<u8>>> {
        pipe.map(|mut p| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = p.read_to_end(&mut buf);
                buf
            })
        })
    }
    let out_handle = drain(child.stdout.take());
    let err_handle = drain(child.stderr.take());

    let deadline = Instant::now() + budget;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => return Err(format!("wait failed: {}", e)),
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("timed out after {}ms", budget.as_millis()));
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    let stdout = out_handle
        .map(|h| h.join().unwrap_or_default())
        .unwrap_or_default();
    let stderr = err_handle
        .map(|h| h.join().unwrap_or_default())
        .unwrap_or_default();
    Ok(Captured {
        status,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

/// The Windows `py` launcher resolved to a real interpreter path, so the
/// candidate can be judged (and rejected) on its actual location.
fn py_launcher_interpreter() -> Option<Interpreter> {
    let launcher = resolve_binary("py")?;
    let out = run_capture_timeout(
        crate::proc::hidden_cmd(&launcher).args(["-3", "-c", PY_LAUNCHER_PROBE]),
        LAUNCHER_BUDGET,
    )
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let executable = out.stdout.lines().next()?.trim().to_string();
    (!executable.is_empty()).then_some(Interpreter {
        executable,
        source: InterpreterSource::PyLauncher,
    })
}

/// Candidates for the python adapter, best first, foreign shells already gone.
/// A `dap.json` command override is layered on top by `all_adapters`, so an
/// explicit user choice always beats anything discovered here.
fn discover_python_interpreters() -> Vec<Interpreter> {
    let mut candidates: Vec<Interpreter> = py_launcher_interpreter().into_iter().collect();
    for name in ["python", "python3"] {
        if let Some(path) = resolve_binary(name) {
            candidates.push(Interpreter {
                executable: path,
                source: InterpreterSource::Path,
            });
        }
    }
    rank_interpreters(&candidates)
}

pub fn default_adapters() -> Vec<DapAdapterConfig> {
    let python_bin = discover_python_interpreters()
        .first()
        .map(|i| i.executable.clone())
        .unwrap_or_else(|| "python".to_string());
    let lldb_bin = ["lldb-dap", "lldb-vscode"]
        .iter()
        .find(|b| probe_binary(b))
        .map(|s| s.to_string())
        .unwrap_or_else(|| "lldb-dap".to_string());

    vec![
        DapAdapterConfig {
            id: "python".into(),
            label: "Python (debugpy)".into(),
            command: vec![python_bin, "-m".into(), "debugpy.adapter".into()],
            transport: "stdio".into(),
            host: "127.0.0.1".into(),
            port: None,
            detail: "Runs `<python> -m debugpy.adapter`; the interpreter is resolved through the `py` launcher and then PATH, skipping MSYS/MinGW/Cygwin builds, and a dap.json command override always wins.".into(),
            js_debug_path: None,
            available: false,
            probe_detail: String::new(),
        },
        DapAdapterConfig {
            id: "lldb".into(),
            label: "LLDB (lldb-dap)".into(),
            command: vec![lldb_bin],
            transport: "stdio".into(),
            host: "127.0.0.1".into(),
            port: None,
            detail: "Probes PATH for lldb-dap, then lldb-vscode; override via dap.json.".into(),
            js_debug_path: None,
            available: false,
            probe_detail: String::new(),
        },
        DapAdapterConfig {
            id: "delve".into(),
            label: "Go (Delve)".into(),
            command: vec!["dlv".into(), "dap".into(), "--listen=127.0.0.1:{port}".into()],
            transport: "tcp".into(),
            host: "127.0.0.1".into(),
            port: None,
            detail: "`dlv dap` serves on an ephemeral 127.0.0.1 port assigned per launch.".into(),
            js_debug_path: None,
            available: false,
            probe_detail: String::new(),
        },
        DapAdapterConfig {
            id: "node".into(),
            label: "Node.js (vscode-js-debug)".into(),
            command: vec![
                "node".into(),
                "{jsDebugPath}/dapDebugServer.js".into(),
                "{port}".into(),
            ],
            transport: "tcp".into(),
            host: "127.0.0.1".into(),
            port: None,
            detail: "Requires vscode-js-debug: set jsDebugPath (folder containing dapDebugServer.js) in ~/.haru/dap.json under \"node\".".into(),
            js_debug_path: None,
            available: false,
            probe_detail: String::new(),
        },
    ]
}

/// Overlay user fields over a base config (only present/non-empty values win).
/// `available` / `probe_detail` are intentionally not copied: they are computed
/// by `probe_adapter` after the merge, never read from `dap.json`.
pub fn merge_override(base: &mut DapAdapterConfig, o: &DapAdapterConfig) {
    if !o.label.is_empty() {
        base.label = o.label.clone();
    }
    if !o.command.is_empty() {
        base.command = o.command.clone();
    }
    if !o.transport.is_empty() {
        base.transport = o.transport.clone();
    }
    if !o.host.is_empty() {
        base.host = o.host.clone();
    }
    if o.port.is_some() {
        base.port = o.port;
    }
    if !o.detail.is_empty() {
        base.detail = o.detail.clone();
    }
    if o.js_debug_path.is_some() {
        base.js_debug_path = o.js_debug_path.clone();
    }
}

/// Defaults merged with `~/.haru/dap.json` overrides; unknown override ids
/// become additional custom adapters.
pub fn all_adapters() -> Vec<DapAdapterConfig> {
    let overrides = USER_OVERRIDES.lock().clone();
    merge_adapters(default_adapters(), &overrides)
}

fn merge_adapters(
    defaults: Vec<DapAdapterConfig>,
    overrides: &HashMap<String, DapAdapterConfig>,
) -> Vec<DapAdapterConfig> {
    let mut out = defaults;
    for (id, o) in overrides {
        match out.iter_mut().find(|c| c.id == *id) {
            Some(base) => merge_override(base, o),
            None => out.push(o.clone()),
        }
    }
    out
}

pub fn resolve_adapter(id: &str) -> Result<DapAdapterConfig, String> {
    all_adapters()
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| {
            format!(
                "Unknown debug adapter '{}' (add it to {} to register custom adapters)",
                id,
                registry_file().display()
            )
        })
}

/// Cheap PATH/existence probe used by `dap_get_adapters`. True here only means
/// the command exists — `probe_adapter` is what actually answers "can I debug".
pub fn installed_probe(cfg: &DapAdapterConfig) -> bool {
    match cfg.id.as_str() {
        "node" => {
            first_probe_ok(&cfg.command)
                && cfg
                    .js_debug_path
                    .as_deref()
                    .map(Path::new)
                    .map(|p| p.exists())
                    .unwrap_or(false)
        }
        _ => first_probe_ok(&cfg.command),
    }
}

/// Readiness verdict surfaced by `dap_get_adapters` so the UI can disable Start
/// with a reason instead of letting the user eat a request timeout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AdapterProbe {
    pub available: bool,
    pub detail: String,
}

/// The interpreter part of a `dap.json` override, if the user pinned one. An
/// explicit choice is trusted as written, including a foreign-shell path.
fn has_command_override(id: &str) -> bool {
    USER_OVERRIDES
        .lock()
        .get(id)
        .map(|o| !o.command.is_empty())
        .unwrap_or(false)
}

fn last_meaningful_line(text: &str) -> Option<String> {
    // A python traceback is multi-line; the final line carries the reason.
    text.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .map(str::to_string)
}

/// Real readiness check. `python` imports debugpy in a bounded subprocess —
/// existence of the binary was never sufficient, which is how a launch could
/// sit for 15 seconds before failing.
pub fn probe_adapter(cfg: &DapAdapterConfig) -> AdapterProbe {
    if cfg.id == "python" {
        return probe_python(cfg, has_command_override("python"));
    }
    match installed_probe(cfg) {
        true => AdapterProbe {
            available: true,
            detail: cfg.detail.clone(),
        },
        false => {
            let what = cfg
                .command
                .first()
                .cloned()
                .unwrap_or_else(|| cfg.id.clone());
            AdapterProbe {
                available: false,
                detail: format!("`{}` was not found on PATH. {}", what, cfg.detail),
            }
        }
    }
}

/// `trust_foreign` is true for a `dap.json` override: the user asked for that
/// interpreter by name, so MSYS/MinGW is only warned about, never rewritten.
fn probe_python(cfg: &DapAdapterConfig, trust_foreign: bool) -> AdapterProbe {
    let Some(raw) = cfg.command.first() else {
        return AdapterProbe {
            available: false,
            detail: "No interpreter is configured for the python adapter.".into(),
        };
    };
    // Resolve the executable path first, then decide: judging the bare name is
    // what made this wrong in the first place.
    let executable = if trust_foreign {
        raw.clone()
    } else {
        resolve_binary(raw).unwrap_or_else(|| raw.clone())
    };
    if !trust_foreign && is_foreign_shell_path(&executable) {
        return AdapterProbe {
            available: false,
            detail: format!(
                "{} is an MSYS/MinGW/Cygwin Python, which cannot host a Windows debug session. Point the python adapter at a Windows interpreter in {}.",
                executable,
                registry_file().display()
            ),
        };
    }
    match run_capture_timeout(
        crate::proc::hidden_cmd(&executable).args(["-c", DEBUGPY_PROBE]),
        PROBE_BUDGET,
    ) {
        Err(e) => AdapterProbe {
            available: false,
            detail: format!("Could not run {}: {}.", executable, e),
        },
        Ok(out) if out.status.success() => {
            let mut lines = out.stdout.lines();
            let version = lines.next().unwrap_or("?").trim();
            let located = lines.next().unwrap_or("").trim();
            let located = if located.is_empty() {
                executable.as_str()
            } else {
                located
            };
            AdapterProbe {
                available: true,
                detail: format!("debugpy {} in {}", version, located),
            }
        }
        Ok(out) => {
            let reason = last_meaningful_line(&out.stderr)
                .or_else(|| last_meaningful_line(&out.stdout))
                .unwrap_or_else(|| {
                    out.status
                        .code()
                        .map(|c| format!("interpreter exited with code {}", c))
                        .unwrap_or_else(|| "interpreter produced no diagnostics".to_string())
                });
            AdapterProbe {
                available: false,
                detail: format!(
                    "debugpy is not available in {} ({}). Install it with: \"{}\" -m pip install debugpy",
                    executable, reason, executable
                ),
            }
        }
    }
}

/// Bind 127.0.0.1:0, read the assigned port, drop the listener. There is an
/// inherent race between the drop and the adapter binding the same port.
pub fn reserve_ephemeral_port() -> Result<u16, String> {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("ephemeral port bind failed: {}", e))?
        .local_addr()
        .map(|a| a.port())
        .map_err(|e| format!("ephemeral port local_addr failed: {}", e))
}

/// Substitute `{port}` / `{jsDebugPath}` placeholders in the command template.
pub fn materialize_command(cfg: &DapAdapterConfig, port: u16) -> Result<Vec<String>, String> {
    cfg.command
        .iter()
        .map(|arg| {
            let mut a = arg.replace("{port}", &port.to_string());
            if a.contains("{jsDebugPath}") {
                let p = cfg.js_debug_path.as_deref().ok_or_else(|| {
                    "node adapter requires a dap.json override with \"jsDebugPath\" (path to the vscode-js-debug folder)".to_string()
                })?;
                a = a.replace("{jsDebugPath}", p);
            }
            Ok(a)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn overrides_parse_wrapped_and_bare_shapes() {
        let wrapped = json!({
            "adapters": {
                "python": { "command": ["C:/Python312/python.exe", "-m", "debugpy.adapter"] },
                "delve": { "transport": "tcp", "port": 2345 }
            }
        });
        let map = overrides_from_value(&wrapped);
        assert_eq!(map.len(), 2);
        assert_eq!(map["python"].command[0], "C:/Python312/python.exe");
        assert_eq!(map["delve"].port, Some(2345));
        assert_eq!(map["delve"].id, "delve");

        let bare = json!({ "mycustom": { "command": ["foo"], "transport": "stdio" } });
        let map = overrides_from_value(&bare);
        assert_eq!(map.len(), 1);
        assert_eq!(map["mycustom"].command[0], "foo");
    }

    #[test]
    fn merge_keeps_defaults_where_override_empty() {
        let mut base = default_adapters().remove(0);
        let o = DapAdapterConfig {
            command: vec!["/opt/py/bin/python".into()],
            ..Default::default()
        };
        merge_override(&mut base, &o);
        assert_eq!(base.command, vec!["/opt/py/bin/python"]);
        assert_eq!(base.id, "python");
        assert_eq!(base.transport, "stdio"); // untouched default
        assert_eq!(base.label, "Python (debugpy)");
    }

    #[test]
    fn unknown_overrides_register_custom_adapters() {
        let mut defaults = default_adapters();
        let mut overrides = HashMap::new();
        overrides.insert(
            "mycustom".to_string(),
            DapAdapterConfig {
                id: "mycustom".into(),
                label: "Custom".into(),
                command: vec!["custom-dap".into()],
                transport: "stdio".into(),
                host: String::new(),
                port: None,
                detail: String::new(),
                js_debug_path: None,
                available: false,
                probe_detail: String::new(),
            },
        );
        let out = merge_adapters(std::mem::take(&mut defaults), &overrides);
        assert_eq!(out.len(), 5);
        assert_eq!(out.last().unwrap().id, "mycustom");
    }

    #[test]
    fn materialize_substitutes_placeholders() {
        let delve = resolve_adapter("delve").unwrap_or(DapAdapterConfig {
            id: "delve".into(),
            command: vec![
                "dlv".into(),
                "dap".into(),
                "--listen=127.0.0.1:{port}".into(),
            ],
            ..Default::default()
        });
        let cmd = materialize_command(&delve, 4711).unwrap();
        assert_eq!(cmd[2], "--listen=127.0.0.1:4711");

        let node_missing = DapAdapterConfig {
            id: "node".into(),
            command: vec!["node".into(), "{jsDebugPath}/dapDebugServer.js".into()],
            ..Default::default()
        };
        assert!(materialize_command(&node_missing, 1000).is_err());

        let mut node = node_missing;
        node.js_debug_path = Some("C:/tools/js-debug".into());
        let cmd = materialize_command(&node, 1000).unwrap();
        assert_eq!(cmd[1], "C:/tools/js-debug/dapDebugServer.js");
    }

    // -- Interpreter selection (pure ranking) ---------------------------------

    fn interp(path: &str, source: InterpreterSource) -> Interpreter {
        Interpreter {
            executable: path.to_string(),
            source,
        }
    }

    #[test]
    fn foreign_shell_paths_are_recognised() {
        // The exact interpreter that caused the reported failure.
        assert!(is_foreign_shell_path(
            "C:\\msys64\\mingw64\\bin\\python.exe"
        ));
        assert!(is_foreign_shell_path("c:/msys64/mingw64/bin/python3.exe"));
        assert!(is_foreign_shell_path("C:\\cygwin64\\bin\\python3.exe"));
        assert!(is_foreign_shell_path("/usr/bin/mingw32-python"));
        // Real Windows interpreters and real Unix ones must survive.
        assert!(!is_foreign_shell_path(
            "C:\\Users\\jenit\\AppData\\Local\\Programs\\Python\\Python312\\python.exe"
        ));
        assert!(!is_foreign_shell_path("C:/Python312/python.exe"));
        assert!(!is_foreign_shell_path("/usr/bin/python3"));
    }

    #[test]
    fn ranking_rejects_msys_and_orders_override_then_launcher_then_path() {
        let ranked = rank_interpreters(&[
            // Discovery order is exactly what broke: PATH first, and the first
            // PATH hit is the MSYS2 build.
            interp(
                "C:\\msys64\\mingw64\\bin\\python.exe",
                InterpreterSource::Path,
            ),
            interp(
                "C:\\msys64\\mingw64\\bin\\python3.exe",
                InterpreterSource::Path,
            ),
            interp("C:\\Python312\\python.exe", InterpreterSource::Path),
            interp("C:\\Python312\\python.exe", InterpreterSource::PyLauncher),
            interp(
                "C:\\work\\.venv\\Scripts\\python.exe",
                InterpreterSource::Override,
            ),
        ]);
        let paths: Vec<(&str, InterpreterSource)> = ranked
            .iter()
            .map(|i| (i.executable.as_str(), i.source))
            .collect();
        assert_eq!(
            paths,
            vec![
                (
                    "C:\\work\\.venv\\Scripts\\python.exe",
                    InterpreterSource::Override
                ),
                ("C:\\Python312\\python.exe", InterpreterSource::PyLauncher),
                ("C:\\Python312\\python.exe", InterpreterSource::Path),
            ]
        );
        // Nothing under msys/mingw survives the filter.
        assert!(ranked.iter().all(|i| !i.executable.contains("msys")));
    }

    #[test]
    fn ranking_with_nothing_but_msys_finds_no_interpreter() {
        let ranked = rank_interpreters(&[
            interp(
                "C:\\msys64\\mingw64\\bin\\python.exe",
                InterpreterSource::Path,
            ),
            interp(
                "C:\\msys64\\usr\\bin\\python.exe",
                InterpreterSource::PyLauncher,
            ),
        ]);
        assert!(ranked.is_empty());
    }

    /// The filter is unconditional: a foreign-shell path is never a valid
    /// debug target, so ranking drops it even when it is the only candidate.
    /// Trusting a user override is `probe_python`'s job (see its `trust_foreign`
    /// argument), which keeps the two decisions from being conflated here.
    #[test]
    fn ranking_drops_a_foreign_shell_even_when_it_is_the_only_candidate() {
        let ranked = rank_interpreters(&[interp(
            "C:\\msys64\\mingw64\\bin\\python.exe",
            InterpreterSource::Override,
        )]);
        assert!(ranked.is_empty());
    }

    #[test]
    fn a_valid_override_outranks_the_launcher_and_path() {
        let ranked = rank_interpreters(&[
            interp("C:\\Python312\\python.exe", InterpreterSource::Path),
            interp("C:\\Python312\\python.exe", InterpreterSource::PyLauncher),
            interp(
                "C:\\work\\.venv\\Scripts\\python.exe",
                InterpreterSource::Override,
            ),
        ]);
        assert_eq!(ranked[0].source, InterpreterSource::Override);
        assert_eq!(ranked[0].executable, "C:\\work\\.venv\\Scripts\\python.exe");
    }

    #[test]
    fn python_probe_rejects_an_msys_interpreter_without_running_it() {
        // Deterministic and hermetic: the path is rejected before any process
        // is spawned, so this holds on every machine.
        let cfg = DapAdapterConfig {
            id: "python".into(),
            command: vec![
                "C:\\msys64\\mingw64\\bin\\python.exe".into(),
                "-m".into(),
                "debugpy.adapter".into(),
            ],
            ..Default::default()
        };
        let probe = probe_python(&cfg, false);
        assert!(!probe.available);
        assert!(probe.detail.contains("MSYS"), "got: {}", probe.detail);
        assert!(probe.detail.contains("pip install debugpy") || probe.detail.contains("dap.json"));
    }

    #[test]
    fn python_probe_reports_the_install_hint_for_a_missing_module() {
        // A real interpreter without debugpy must produce an actionable hint,
        // not "not installed". Uses the same interpreter the ranking would
        // never pick (msys), so it is honest about the failure mode.
        let Some(python) = resolve_binary("python") else {
            eprintln!("skipping: no python on PATH");
            return;
        };
        let cfg = DapAdapterConfig {
            id: "python".into(),
            command: vec![python.clone(), "-m".into(), "debugpy.adapter".into()],
            ..Default::default()
        };
        let probe = probe_python(&cfg, true);
        if probe.available {
            assert!(probe.detail.contains("debugpy"), "got: {}", probe.detail);
        } else {
            assert!(
                probe.detail.contains("-m pip install debugpy"),
                "unavailable probe must carry the fix: {}",
                probe.detail
            );
        }
    }

    #[test]
    fn resolve_binary_returns_an_absolute_path_or_nothing() {
        assert!(resolve_binary("").is_none());
        assert!(resolve_binary("definitely-not-a-real-binary-xyz").is_none());
        if let Some(found) = resolve_binary("python") {
            assert!(
                Path::new(&found).is_file(),
                "resolved path must exist: {}",
                found
            );
            // Resolution is what makes the msys rejection possible at all.
            assert!(!found.is_empty());
        }
    }
}
