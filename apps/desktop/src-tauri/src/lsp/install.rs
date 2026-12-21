//! LSP server auto-install.
//!
//! A STATIC recipe table maps builtin language ids (`default_lsp_configs`
//! keys) to package-manager commands. The installer streams child output to
//! the frontend via `lsp-install-progress` events, guards against concurrent
//! installs of the same id, enforces a hard 600s timeout, and re-probes the
//! binary afterwards. Custom servers from `~/.haru/lsp.json` are surfaced as
//! non-installable passthrough rows (`manager: "custom"`).

use lazy_static::lazy_static;
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

/// Hard ceiling for one full install run (all attempts combined).
const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);

/// How many log lines to keep in the returned tail.
const LOG_TAIL_LINES: usize = 40;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallRecipe {
    /// Matches the `language_id` key of a `default_lsp_configs()` entry.
    pub id: String,
    pub label: String,
    /// One of: npm | pip | rustup | go | manual | custom
    pub manager: String,
    pub command: Vec<String>,
    pub post_check_binary: Option<String>,
    pub manual_instructions: Option<String>,
    pub estimated_size: Option<String>,
}

lazy_static! {
    static ref IN_FLIGHT: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
}

/// Removes the id from the in-flight set no matter how the install ends.
struct InFlightGuard(String);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        IN_FLIGHT.lock().remove(&self.0);
    }
}

/// The static, user-input-free recipe table. Ids MUST exist as a `language_id`
/// in the support manifest (`tests::recipe_table_matches_configs`), which is
/// `default_lsp_configs()` plus `lsp_support::extra_lsp_configs()`. Comparing
/// against `default_lsp_configs()` alone used to make a recipe for `php`,
/// `ruby`, `vue`, `svelte` or `shellscript` a compile-time-shaped mistake, and
/// those five are exactly the languages that had none.
/// Language ids HARU can install on its own, derived from the recipe table.
///
/// The support manifest's `auto_installable` flag used to be a hand-kept
/// `matches!` list. It drifted: it claimed `php`, `ruby`, `vue`, `svelte` and
/// `shellscript`, none of which has a recipe, so those languages rendered a
/// working install button that could only ever answer "No install recipe for
/// '<id>'.". Deriving the set from the recipes makes that class of drift
/// impossible — add a recipe and the flag appears; delete one and it goes.
pub fn installable_language_ids() -> Vec<String> {
    builtin_recipes()
        .iter()
        .filter(|r| !r.id.starts_with("custom:"))
        .map(|r| r.id.clone())
        .collect()
}

/// Whether HARU can install `id` itself, ignoring the custom-server passthroughs.
///
/// The eight `manager: "manual"` rows are still *in* the table -
/// `install_blocking` answers them with their manual instructions and
/// `custom_passthrough_recipes` keys off the same list - but they are not
/// installs this module can run. They used to count as recipes, which made the
/// support manifest advertise an Install button for `toml`, `c`, `cpp`, `java`,
/// `kotlin`, `dart`, `csharp` and `powershell` whose only possible outcome is
/// `'<X>' has no automatic installer`, and whose recipe has an empty `command`,
/// so the UI rendered "Run: " followed by nothing.
pub fn has_install_recipe(id: &str) -> bool {
    builtin_recipes()
        .iter()
        .any(|r| r.id == id && r.manager != "manual")
}

/// `pub(crate)` so `managed::npm` can name the real manager in its "no private
/// package for this language" error instead of saying "some package manager".
pub(crate) fn builtin_recipes() -> Vec<InstallRecipe> {
    let clangd_manual = "Windows: winget install LLVM.LLVM\nmacOS: brew install llvm\nLinux: sudo apt install clangd (or dnf install clangd)\nhttps://clangd.llvm.org/installation";
    vec![
        InstallRecipe {
            id: "typescript".into(),
            label: "TypeScript".into(),
            manager: "npm".into(),
            command: vec![
                "npm".into(), "install".into(), "-g".into(),
                "typescript@5.9.3".into(), "typescript-language-server".into(),
            ],
            post_check_binary: Some("typescript-language-server".into()),
            manual_instructions: None,
            estimated_size: Some("~15 MB".into()),
        },
        InstallRecipe {
            id: "javascript".into(),
            label: "JavaScript".into(),
            manager: "npm".into(),
            command: vec![
                "npm".into(), "install".into(), "-g".into(),
                "typescript@5.9.3".into(), "typescript-language-server".into(),
            ],
            post_check_binary: Some("typescript-language-server".into()),
            manual_instructions: None,
            estimated_size: Some("~15 MB".into()),
        },
        InstallRecipe {
            id: "python".into(),
            label: "Python".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "pyright".into()],
            post_check_binary: Some("pyright-langserver".into()),
            manual_instructions: None,
            estimated_size: Some("~20 MB".into()),
        },
        InstallRecipe {
            id: "sql".into(),
            label: "SQL".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "sql-language-server".into()],
            post_check_binary: Some("sql-language-server".into()),
            manual_instructions: None,
            estimated_size: Some("~5 MB".into()),
        },
        InstallRecipe {
            // Taplo's npm package is the formatter, not the language server.
            // Installing `@taplo/cli` and spawning `taplo lsp stdio` produces a
            // process that exits before answering `initialize` (no output), so
            // this is a manual, standalone-binary install now.
            id: "toml".into(),
            label: "TOML".into(),
            manager: "manual".into(),
            command: vec![],
            post_check_binary: Some("taplo".into()),
            manual_instructions: Some(
                "Download the standalone Taplo binary from https://github.com/tamasfe/taplo/releases\n\
                 (taplo-windows-x86_64.zip on 64-bit Windows) and put `taplo` on your PATH.\n\
                 The npm package @taplo/cli contains the formatter only, not the language server."
                    .into(),
            ),
            estimated_size: None,
        },
        InstallRecipe {
            id: "json".into(),
            label: "JSON".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "vscode-langservers-extracted".into()],
            post_check_binary: Some("vscode-json-language-server".into()),
            manual_instructions: None,
            estimated_size: Some("~20 MB".into()),
        },
        InstallRecipe {
            id: "html".into(),
            label: "HTML".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "vscode-langservers-extracted".into()],
            post_check_binary: Some("vscode-html-language-server".into()),
            manual_instructions: None,
            estimated_size: Some("~20 MB".into()),
        },
        InstallRecipe {
            id: "css".into(),
            label: "CSS".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "vscode-langservers-extracted".into()],
            post_check_binary: Some("vscode-css-language-server".into()),
            manual_instructions: None,
            estimated_size: Some("~20 MB".into()),
        },
        InstallRecipe {
            id: "eslint".into(),
            label: "ESLint".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "vscode-langservers-extracted".into()],
            post_check_binary: Some("vscode-eslint-language-server".into()),
            manual_instructions: None,
            estimated_size: Some("~20 MB".into()),
        },
        InstallRecipe {
            id: "markdown".into(),
            label: "Markdown".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "vscode-langservers-extracted".into()],
            post_check_binary: Some("vscode-markdown-language-server".into()),
            manual_instructions: None,
            estimated_size: Some("~20 MB".into()),
        },
        InstallRecipe {
            id: "yaml".into(),
            label: "YAML".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "yaml-language-server".into()],
            post_check_binary: Some("yaml-language-server".into()),
            manual_instructions: None,
            estimated_size: Some("~15 MB".into()),
        },
        InstallRecipe {
            id: "rust".into(),
            label: "Rust".into(),
            manager: "rustup".into(),
            command: vec!["rustup".into(), "component".into(), "add".into(), "rust-analyzer".into()],
            post_check_binary: Some("rust-analyzer".into()),
            manual_instructions: None,
            estimated_size: Some("~70 MB".into()),
        },
        InstallRecipe {
            id: "go".into(),
            label: "Go".into(),
            manager: "go".into(),
            command: vec!["go".into(), "install".into(), "golang.org/x/tools/gopls@latest".into()],
            post_check_binary: Some("gopls".into()),
            manual_instructions: None,
            estimated_size: Some("~40 MB".into()),
        },
        // -- The five languages the manifest promised and the table never had ----
        //
        // `auto_installable: true` was hardcoded for these in
        // `lsp_support::language_support_manifest`, so the UI drew a working
        // Install button that could only ever answer "No install recipe for
        // '<id>'.". Every package and binary below was read out of the npm
        // registry / rubygems.org, not from a blog post - and two of the installed
        // binary names are NOT the package name:
        //   @vue/language-server      -> vue-language-server
        //   svelte-language-server    -> svelteserver
        InstallRecipe {
            id: "php".into(),
            label: "PHP".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "intelephense".into()],
            post_check_binary: Some("intelephense".into()),
            manual_instructions: None,
            estimated_size: Some("~50 MB".into()),
        },
        InstallRecipe {
            id: "vue".into(),
            label: "Vue".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "@vue/language-server".into()],
            post_check_binary: Some("vue-language-server".into()),
            manual_instructions: None,
            estimated_size: Some("~20 MB".into()),
        },
        // The npm package is `svelte-language-server`; the executable it puts on
        // PATH is `svelteserver`, which is also the command `extra_lsp_configs`
        // spawns. A post-check on the package name probes for something npm can
        // never have installed.
        InstallRecipe {
            id: "svelte".into(),
            label: "Svelte".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "svelte-language-server".into()],
            post_check_binary: Some("svelteserver".into()),
            manual_instructions: None,
            estimated_size: Some("~10 MB".into()),
        },
        InstallRecipe {
            id: "shellscript".into(),
            label: "Shell scripts".into(),
            manager: "npm".into(),
            command: vec!["npm".into(), "install".into(), "-g".into(), "bash-language-server".into()],
            post_check_binary: Some("bash-language-server".into()),
            manual_instructions: None,
            estimated_size: Some("~5 MB".into()),
        },
        InstallRecipe {
            id: "ruby".into(),
            label: "Ruby".into(),
            manager: "gem".into(),
            command: vec!["gem".into(), "install".into(), "solargraph".into()],
            post_check_binary: Some("solargraph".into()),
            manual_instructions: None,
            estimated_size: Some("~30 MB".into()),
        },
        InstallRecipe {
            id: "c".into(),
            label: "C".into(),
            manager: "manual".into(),
            command: vec![],
            post_check_binary: Some("clangd".into()),
            manual_instructions: Some(clangd_manual.into()),
            estimated_size: None,
        },
        InstallRecipe {
            id: "cpp".into(),
            label: "C++".into(),
            manager: "manual".into(),
            command: vec![],
            post_check_binary: Some("clangd".into()),
            manual_instructions: Some(clangd_manual.into()),
            estimated_size: None,
        },
        InstallRecipe {
            id: "java".into(),
            label: "Java".into(),
            manager: "manual".into(),
            command: vec![],
            post_check_binary: Some("jdtls".into()),
            manual_instructions: Some(
                "Download eclipse.jdt.ls from https://github.com/eclipse-jdtls/eclipse.jdt.ls/releases\nand put the `jdtls` launcher script on your PATH."
                    .into(),
            ),
            estimated_size: None,
        },
        InstallRecipe {
            id: "kotlin".into(),
            label: "Kotlin".into(),
            manager: "manual".into(),
            command: vec![],
            post_check_binary: Some("kotlin-language-server".into()),
            manual_instructions: Some(
                "Download kotlin-language-server from https://github.com/fwcd/kotlin-language-server/releases\nand put the binary on your PATH."
                    .into(),
            ),
            estimated_size: None,
        },
        InstallRecipe {
            id: "dart".into(),
            label: "Dart/Flutter".into(),
            manager: "manual".into(),
            command: vec![],
            post_check_binary: Some("dart".into()),
            manual_instructions: Some(
                "Install the Dart SDK: https://dart.dev/get-dart\nThe `dart` binary ships the language server (`dart language-server`)."
                    .into(),
            ),
            estimated_size: None,
        },
        InstallRecipe {
            id: "csharp".into(),
            label: "C#".into(),
            manager: "manual".into(),
            command: vec![],
            post_check_binary: Some("OmniSharp".into()),
            manual_instructions: Some(
                "Download OmniSharp from https://github.com/OmniSharp/omnisharp-roslyn/releases\n(omnisharp-win-x64 / omnisharp-linux-x64 / omnisharp-osx) and expose `OmniSharp` on your PATH."
                    .into(),
            ),
            estimated_size: None,
        },
        InstallRecipe {
            id: "powershell".into(),
            label: "PowerShell".into(),
            manager: "manual".into(),
            command: vec![],
            post_check_binary: Some("pwsh".into()),
            manual_instructions: Some(
                "Requires PowerShell 7 (pwsh) on PATH plus PowerShellEditorServices.\nEasiest: install the VS Code PowerShell extension (ms-vscode.PowerShell), which vendors\nPowerShellEditorServices, or `Install-Module PowerShellEditorServices` from the\nPowerShell Gallery and ensure Start-EditorServices.ps1 is discoverable."
                    .into(),
            ),
            estimated_size: None,
        },
    ]
}

/// Manager availability probes (pure mapping, unit-tested).
fn manager_probe(manager: &str) -> Option<Vec<String>> {
    match manager {
        "npm" => Some(vec!["npm".into(), "--version".into()]),
        "pip" => Some(vec![
            "python".into(),
            "-m".into(),
            "pip".into(),
            "--version".into(),
        ]),
        "rustup" => Some(vec!["rustup".into(), "--version".into()]),
        "go" => Some(vec!["go".into(), "version".into()]),
        // `gem --version` is the cheapest proof that RubyGems itself resolved,
        // which is a stronger requirement than `ruby --version`: `gem install`
        // has nothing to install into without it.
        "gem" => Some(vec!["gem".into(), "--version".into()]),
        _ => None,
    }
}

/// Per-id secondary attempts. Only pyright needs one: when npm is missing,
/// fall back to pip (upgrade pip first, then install pyright).
fn fallback_attempts(id: &str) -> Vec<Vec<String>> {
    match id {
        "python" => vec![
            vec![
                "python".into(),
                "-m".into(),
                "pip".into(),
                "install".into(),
                "--upgrade".into(),
                "pip".into(),
            ],
            vec![
                "python".into(),
                "-m".into(),
                "pip".into(),
                "install".into(),
                "pyright".into(),
            ],
        ],
        _ => Vec::new(),
    }
}

fn home_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
}

/// Names + language ids of custom servers stored in ~/.haru/lsp.json
/// (parsed locally - the registry's cache stays private).
fn custom_server_entries() -> Vec<(String, String)> {
    let path = home_dir().join(".haru").join("lsp.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    value
        .get("servers")
        .and_then(|s| s.as_array())
        .map(|servers| {
            servers
                .iter()
                .filter_map(|s| {
                    let name = s.get("name")?.as_str()?.to_string();
                    let lang = s
                        .get("language_id")
                        .and_then(|l| l.as_str())
                        .unwrap_or("")
                        .to_string();
                    Some((name, lang))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Non-installable passthrough rows for custom registry servers.
fn custom_passthrough_recipes() -> Vec<InstallRecipe> {
    custom_server_entries()
        .into_iter()
        .map(|(name, _lang)| InstallRecipe {
            id: format!("custom:{}", name),
            label: name.clone(),
            manager: "custom".into(),
            command: Vec::new(),
            post_check_binary: None,
            manual_instructions: None,
            estimated_size: None,
        })
        .collect()
}

/// Emit one line of install progress on the `lsp-install-progress` event.
///
/// `pub(crate)` because `managed::npm` installs through the same pipe: a user
/// watching a private-prefix install in the same panel that shows a global one
/// should not have to care which installer ran, and a second event name would
/// split the log in two.
pub(crate) fn emit_progress(app: &AppHandle, id: &str, stage: &str, message: &str) {
    let _ = app.emit(
        "lsp-install-progress",
        serde_json::json!({ "id": id, "stage": stage, "message": message }),
    );
}

/// Quote a single token for a `cmd.exe /C` command line.
fn quote_token(token: &str) -> String {
    if token.is_empty() {
        "\"\"".to_string()
    } else if token.contains(' ') {
        format!("\"{}\"", token)
    } else {
        token.to_string()
    }
}

/// Build a spawnable command for the host OS. On Windows everything goes
/// through `cmd.exe /C` so `.cmd` shims (npm, rustup, ...) resolve via
/// PATHEXT; `proc::hidden_cmd` keeps it from flashing a console.
pub(crate) fn build_command(program: &str, args: &[String]) -> Command {
    #[cfg(windows)]
    {
        let mut cmdline = quote_token(program);
        for arg in args {
            cmdline.push(' ');
            cmdline.push_str(&quote_token(arg));
        }
        let mut cmd = crate::proc::hidden_cmd("cmd.exe");
        cmd.arg("/C").arg(&cmdline);
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = crate::proc::hidden_cmd(program);
        cmd.args(args);
        cmd
    }
}

/// Probe whether a binary is reachable on PATH (mirrors `lsp_check_binary`).
/// The name goes to `which`/`where.exe` as one argv entry, so it never becomes
/// shell syntax; only bare names from the static recipe table are accepted.
fn probe_binary(command: &str) -> Result<Option<String>, String> {
    if command.is_empty()
        || !command
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '\\' | ':'))
    {
        return Err(format!(
            "invalid post-check binary name '{}' — expected a plain command name, e.g. 'clangd'",
            command
        ));
    }
    #[cfg(windows)]
    let probe = crate::proc::hidden_cmd("where.exe").arg(command).output();
    #[cfg(not(windows))]
    let probe = crate::proc::hidden_cmd("which").arg(command).output();
    Ok(probe.ok().and_then(|out| {
        if out.status.success() {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if path.is_empty() {
                None
            } else {
                Some(path.lines().next().unwrap_or(&path).to_string())
            }
        } else {
            None
        }
    }))
}

/// Cheap synchronous availability check for a package manager.
fn manager_available(manager: &str) -> bool {
    let Some(argv) = manager_probe(manager) else {
        return false;
    };
    build_command(&argv[0], &argv[1..])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn tail_of(log: &[String], lines: usize) -> String {
    let start = log.len().saturating_sub(lines);
    log[start..].join("\n")
}

/// Spawn one install step, stream its stdout/stderr lines as
/// `lsp-install-progress` "output" events, enforce the remaining-time budget.
///
/// `pub(crate)` so the private-prefix npm installer reuses the streaming, the
/// timeout enforcement and the `cmd.exe /C` Windows shim handling rather than
/// growing a second, subtly different copy of each.
pub(crate) fn run_step(
    app: &AppHandle,
    id: &str,
    argv: &[String],
    remaining: Option<Duration>,
    log: &mut Vec<String>,
) -> Result<(), String> {
    let Some(budget) = remaining else {
        return Err("install timed out (600s limit)".into());
    };

    let mut cmd = build_command(&argv[0], &argv[1..]);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch '{}': {}", argv[0], e))?;

    let stdout = child.stdout.take().ok_or("no stdout on install process")?;
    let stderr = child.stderr.take().ok_or("no stderr on install process")?;
    let streams: Vec<Box<dyn std::io::Read + Send>> = vec![Box::new(stdout), Box::new(stderr)];

    let buffer: Arc<StdMutex<Vec<String>>> = Arc::new(StdMutex::new(Vec::new()));
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();

    for stream in streams {
        let app = app.clone();
        let id = id.to_string();
        let buffer = Arc::clone(&buffer);
        let done_tx = done_tx.clone();
        std::thread::spawn(move || {
            let reader = BufReader::new(stream);
            for line in reader.lines().map_while(Result::ok) {
                emit_progress(&app, &id, "output", &line);
                let mut buf = buffer.lock().unwrap_or_else(|e| e.into_inner());
                buf.push(line);
            }
            let _ = done_tx.send(());
        });
    }
    drop(done_tx);

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if started.elapsed() > budget {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                log.extend(buffer.lock().unwrap_or_else(|e| e.into_inner()).drain(..));
                return Err(format!("failed to wait on '{}': {}", argv[0], e));
            }
        }
    };

    // Give readers up to 2s to flush remaining lines (grandchildren may hold
    // the pipes briefly); anything later is dropped rather than blocking.
    for _ in 0..2 {
        if done_rx.recv_timeout(Duration::from_secs(1)).is_ok() {
            break;
        }
    }
    log.extend(buffer.lock().unwrap_or_else(|e| e.into_inner()).drain(..));

    match status {
        Some(status) if status.success() => Ok(()),
        Some(status) => Err(match status.code() {
            Some(code) => format!("'{}' exited with code {}", argv[0], code),
            None => format!("'{}' was terminated", argv[0]),
        }),
        None => Err(format!(
            "'{}' exceeded the {}s install timeout and was killed",
            argv[0],
            INSTALL_TIMEOUT.as_secs()
        )),
    }
}

fn unknown_recipe_error(id: &str) -> String {
    if custom_passthrough_recipes().iter().any(|r| r.id == id) {
        format!(
            "'{}' is a custom server from ~/.haru/lsp.json - custom servers are managed manually \
             (edit the registry or install the toolchain yourself).",
            id
        )
    } else {
        format!("No install recipe for '{}'.", id)
    }
}

fn install_blocking(app: AppHandle, id: &str) -> Result<String, String> {
    let recipe = builtin_recipes()
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| unknown_recipe_error(id))?;

    if recipe.manager == "manual" {
        return Err(format!(
            "'{}' has no automatic installer. Manual install:\n{}",
            recipe.label,
            recipe
                .manual_instructions
                .as_deref()
                .unwrap_or("See the server's documentation.")
        ));
    }

    if !IN_FLIGHT.lock().insert(id.to_string()) {
        return Err(format!("'{}' is already installing.", recipe.label));
    }
    let _guard = InFlightGuard(id.to_string());

    emit_progress(
        &app,
        id,
        "start",
        &format!("Installing {} (via {})", recipe.label, recipe.manager),
    );
    let mut log: Vec<String> = vec![format!("$ installing {} ({})", recipe.id, recipe.manager)];

    // Dedupe: if the target binary is already reachable (e.g. a sibling recipe
    // installed the shared package moments ago), skip straight to done.
    if let Some(bin) = recipe.post_check_binary.as_deref() {
        if let Some(path) = probe_binary(bin)? {
            let msg = format!("Already installed: {} found at {}", bin, path);
            log.push(msg.clone());
            emit_progress(&app, id, "done", &msg);
            return Ok(tail_of(&log, LOG_TAIL_LINES));
        }
    }

    let started = Instant::now();
    let mut attempts = vec![recipe.command.clone()];
    if recipe.manager == "npm" && !manager_available("npm") {
        let fallback = fallback_attempts(id);
        if fallback.is_empty() {
            return Err("npm is not available on PATH - install Node.js first.".into());
        }
        log.push("npm not found - falling back to pip".to_string());
        attempts = fallback;
    }
    if recipe.manager == "go" && !manager_available("go") {
        return Err("go is not available on PATH - install the Go toolchain first.".into());
    }
    if recipe.manager == "rustup" && !manager_available("rustup") {
        return Err(
            "rustup is not available on PATH - install Rust via https://rustup.rs first.".into(),
        );
    }
    if recipe.manager == "gem" && !manager_available("gem") {
        return Err(
            "gem is not available on PATH - install Ruby via https://ruby-lang.org first.".into(),
        );
    }

    let mut failure: Option<String> = None;
    for attempt in &attempts {
        log.push(format!("$ {}", attempt.join(" ")));
        let remaining = INSTALL_TIMEOUT.checked_sub(started.elapsed());
        match run_step(&app, id, attempt, remaining, &mut log) {
            Ok(()) => {
                failure = None;
                break;
            }
            Err(e) => {
                log.push(format!("attempt failed: {}", e));
                failure = Some(e);
            }
        }
    }
    if let Some(err) = failure {
        log.push("install failed".to_string());
        let tail = tail_of(&log, LOG_TAIL_LINES);
        emit_progress(&app, id, "error", &err);
        return Err(tail);
    }

    let summary = match recipe.post_check_binary.as_deref() {
        Some(bin) => match probe_binary(bin)? {
            Some(path) => format!("installed: {} found at {}", bin, path),
            None => format!(
                "install finished but '{}' was not found on PATH yet - you may need to restart HARU \
                 so it picks up an updated PATH",
                bin
            ),
        },
        None => "install finished".to_string(),
    };
    log.push(summary.clone());
    emit_progress(&app, id, "done", &summary);
    Ok(tail_of(&log, LOG_TAIL_LINES))
}

#[tauri::command]
pub async fn lsp_install_recipes() -> Result<Vec<InstallRecipe>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let mut out = builtin_recipes();
        out.extend(custom_passthrough_recipes());
        Ok(out)
    })
    .await
    .map_err(|e| format!("lsp_install_recipes join failed: {}", e))?
}

#[tauri::command]
pub async fn lsp_install_server(app: AppHandle, id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || install_blocking(app, &id))
        .await
        .map_err(|e| format!("lsp_install_server join failed: {}", e))?
}

#[cfg(test)]
mod tests {
    use super::{builtin_recipes, fallback_attempts, manager_probe, quote_token, tail_of};
    use std::collections::HashSet;

    /// Every recipe id must be a real manifest language id, and every manifest
    /// language must be covered - the table may never drift.
    ///
    /// The comparison is against `language_support_manifest()`, not
    /// `default_lsp_configs()`. Those are the same set today plus the five
    /// `lsp_support::extra_lsp_configs()` languages, and comparing against
    /// `default_lsp_configs()` alone structurally forbade a recipe for any of
    /// them - which is precisely the set that had none.
    #[test]
    fn recipe_table_matches_configs() {
        let config_ids: HashSet<String> = crate::lsp_support::language_support_manifest()
            .into_iter()
            .map(|c| c.language_id)
            .collect();
        let recipe_ids: HashSet<String> = builtin_recipes().into_iter().map(|r| r.id).collect();
        assert_eq!(
            recipe_ids, config_ids,
            "recipe ids and manifest language ids diverged"
        );
    }

    /// The five languages the manifest hardcoded `auto_installable: true` for,
    /// with the binary each recipe has to find afterwards.
    ///
    /// These are the ones that made the user-visible bug: a button that worked,
    /// a message that said there was nothing to install. The `post_check_binary`
    /// values are asserted literally because three of them are not the package
    /// name, and a "post-check" naming the package would probe for a file npm can
    /// never produce - which reads as a successful install and a server that
    /// still does not start.
    #[test]
    fn the_five_missing_languages_have_recipes_that_can_be_probed() {
        let expected = [
            ("php", "npm", "intelephense"),
            ("vue", "npm", "vue-language-server"),
            ("svelte", "npm", "svelteserver"),
            ("shellscript", "npm", "bash-language-server"),
            ("ruby", "gem", "solargraph"),
        ];
        for (id, manager, binary) in expected {
            let recipe = builtin_recipes()
                .into_iter()
                .find(|r| r.id == id)
                .unwrap_or_else(|| panic!("no recipe for '{}'", id));
            assert_eq!(
                recipe.manager, manager,
                "'{}' runs under the wrong manager",
                id
            );
            assert_eq!(
                recipe.post_check_binary.as_deref(),
                Some(binary),
                "'{}' post-checks the wrong binary",
                id
            );
            assert!(
                !recipe.command.is_empty(),
                "'{}' has no install command",
                id
            );
            assert!(
                super::has_install_recipe(id),
                "'{}' must be advertised as auto-installable now",
                id
            );
        }
    }

    /// A `manual` recipe is instructions for the user, not an install HARU runs.
    ///
    /// `has_install_recipe` is what `lsp_support`'s `auto_installable` is derived
    /// from, and a `true` here is what put an Install button in front of a recipe
    /// whose command is empty and whose only outcome is
    /// `'<X>' has no automatic installer`.
    #[test]
    fn manual_recipes_are_not_auto_installable() {
        for id in ["c", "cpp", "java", "kotlin", "dart", "csharp", "powershell"] {
            let recipe = builtin_recipes()
                .into_iter()
                .find(|r| r.id == id)
                .unwrap_or_else(|| panic!("'{}' must stay in the table for its manual text", id));
            assert_eq!(recipe.manager, "manual", "'{}' is no longer manual", id);
            assert!(
                !super::has_install_recipe(id),
                "'{}' is manual, so the manifest must not offer to install it",
                id
            );
        }
        // And the recipes that CAN run an install are still advertised.
        for id in ["typescript", "sql", "yaml", "php", "ruby", "rust", "go"] {
            assert!(
                super::has_install_recipe(id),
                "'{}' should be auto-installable",
                id
            );
        }
    }

    #[test]
    /// The manifest's `auto_installable` flag must never promise an install
    /// the backend cannot perform.
    ///
    /// It was a hand-kept literal that claimed five languages with no recipe,
    /// which put a working-looking button in the UI that could only answer
    /// "No install recipe for '<id>'". Now the flag is derived, so this test
    /// guards the derivation rather than a second copy of the list.
    fn manifest_only_promises_installs_that_have_recipes() {
        for lang in crate::lsp_support::language_support_manifest() {
            if lang.auto_installable {
                assert!(
                    super::has_install_recipe(&lang.language_id),
                    "manifest claims '{}' is auto-installable but no recipe exists, so the \
                     install button can only fail",
                    lang.language_id
                );
            }
        }
    }

    /// Every language the manifest lists at all should be one HARU either has
    /// a recipe for or has deliberately declared manual. A language with
    /// neither is a row nobody wrote.
    #[test]
    fn every_manifest_language_is_known_to_the_recipe_table_or_is_manual() {
        let manual = [
            "toml",
            "c",
            "cpp",
            "java",
            "kotlin",
            "dart",
            "csharp",
            "powershell",
        ];
        for lang in crate::lsp_support::language_support_manifest() {
            let known = super::has_install_recipe(&lang.language_id)
                || manual.contains(&lang.language_id.as_str())
                || lang.language_id.starts_with("custom:");
            assert!(
                known,
                "manifest lists '{}' but the recipe table neither installs it nor knows it",
                lang.language_id
            );
        }
    }

    /// Every `manager` must be one `manager_probe` knows how to check (or is
    /// `manual` / `custom`, which by definition has nothing to probe). Without
    /// `gem` here the ruby recipe would reach `install_blocking` and fall
    /// through both availability gates as if it had been verified.
    ///
    /// This function was missing its `#[test]` attribute, so the set it lists was
    /// never actually checked by anything.
    #[test]
    fn managers_are_from_known_set() {
        let known = ["npm", "pip", "rustup", "go", "gem", "manual", "custom"];
        for recipe in builtin_recipes() {
            assert!(
                known.contains(&recipe.manager.as_str()),
                "unexpected manager '{}' on {}",
                recipe.manager,
                recipe.id
            );
        }
    }

    #[test]
    fn manual_recipes_carry_instructions_auto_ones_commands() {
        for recipe in builtin_recipes() {
            if recipe.manager == "manual" {
                assert!(
                    recipe.command.is_empty(),
                    "{} is manual but has a command",
                    recipe.id
                );
                let text = recipe.manual_instructions.as_deref().unwrap_or("");
                assert!(
                    !text.trim().is_empty(),
                    "{} is missing manual instructions",
                    recipe.id
                );
            } else {
                assert!(
                    !recipe.command.is_empty(),
                    "{} has no install command",
                    recipe.id
                );
                assert!(
                    recipe.post_check_binary.is_some(),
                    "{} has no post-check binary",
                    recipe.id
                );
            }
        }
    }

    #[test]
    fn manager_probes_map_to_version_checks() {
        assert_eq!(manager_probe("npm").unwrap(), vec!["npm", "--version"]);
        assert_eq!(
            manager_probe("pip").unwrap(),
            vec!["python", "-m", "pip", "--version"]
        );
        assert_eq!(
            manager_probe("rustup").unwrap(),
            vec!["rustup", "--version"]
        );
        assert_eq!(manager_probe("go").unwrap(), vec!["go", "version"]);
        assert_eq!(manager_probe("gem").unwrap(), vec!["gem", "--version"]);
        assert!(manager_probe("manual").is_none());
        assert!(manager_probe("custom").is_none());
    }

    #[test]
    fn pyright_pip_fallback_upgrades_pip_first() {
        let attempts = fallback_attempts("python");
        assert_eq!(attempts.len(), 2);
        assert_eq!(attempts[0].last().map(String::as_str), Some("pip"));
        assert_eq!(attempts[1].last().map(String::as_str), Some("pyright"));
        assert!(fallback_attempts("typescript").is_empty());
    }

    #[test]
    fn quote_token_handles_spaces_and_empty() {
        assert_eq!(quote_token("npm"), "npm");
        assert_eq!(
            quote_token("C:\\Program Files\\node\\npm.cmd"),
            "\"C:\\Program Files\\node\\npm.cmd\""
        );
        assert_eq!(quote_token(""), "\"\"");
    }

    #[test]
    fn tail_keeps_only_last_lines() {
        let log: Vec<String> = (0..50).map(|i| i.to_string()).collect();
        let tail = tail_of(&log, 10);
        assert!(tail.starts_with("40\n"));
        assert!(tail.ends_with("49"));
    }
}
