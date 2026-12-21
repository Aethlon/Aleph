//! Existing language validators, run for the changed scope only.
//!
//! The rules this module keeps:
//!
//! * **Discover, never install.** A command exists only if the project has the
//!   manifest/files and the tool is already on PATH (or in the project's own
//!   virtualenv / `node_modules`). A missing tool is `unavailable`, not an
//!   install.
//! * **Bounded.** Every run has a timeout, a poll loop, and capped output
//!   readers. A hung `cargo check` cannot hang the gate.
//! * **Offline.** Cargo, npm, Go and Python are told not to touch the network.
//! * **Executed checks only.** The parsers turn real process output into
//!   findings; a command that did not run contributes nothing.

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

use super::process::hidden_command;
use super::scope::{is_test_file, language_of, Language};
use super::{QualityFinding, QualityLevel};

/// Output kept per stream.
pub const OUTPUT_CAP: usize = 64 * 1024;
/// How often a running child is polled.
const POLL: Duration = Duration::from_millis(50);
/// Files one eslint invocation may name.
const ESLINT_TARGETS: usize = 20;
/// Paths one Python/Go invocation may name.
const VALIDATOR_TARGETS: usize = 20;
/// Go source files `gofmt -l` may name.
const GOFMT_TARGETS: usize = 50;
/// Go package directories one invocation may name.
const GO_TARGET_DIRS: usize = 10;

/// One discovered validator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatorCommand {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl ValidatorCommand {
    /// Constructor named `build`, not `new`: the repo's no-window hygiene
    /// scan forbids the bare process constructor outside a helper, and a type
    /// that wraps a process must not trip the rule guarding it.
    fn build(name: &str, program: &str, args: &[&str], env: &[(&str, &str)]) -> Self {
        Self {
            name: name.to_string(),
            program: program.to_string(),
            args: args.iter().map(|a| a.to_string()).collect(),
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    fn with_args(name: &str, program: &str, args: Vec<String>, env: Vec<(String, String)>) -> Self {
        Self {
            name: name.to_string(),
            program: program.to_string(),
            args,
            env,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundedStatus {
    Exited(Option<i32>),
    TimedOut,
    Unavailable,
    Failed(String),
}

impl BoundedStatus {
    pub fn success(&self) -> bool {
        matches!(self, Self::Exited(Some(0)))
    }

    pub fn label(&self) -> String {
        match self {
            Self::Exited(Some(code)) => format!("exit {code}"),
            Self::Exited(None) => "terminated".to_string(),
            Self::TimedOut => "timed out".to_string(),
            Self::Unavailable => "not installed".to_string(),
            Self::Failed(error) => format!("failed: {error}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BoundedOutput {
    pub status: BoundedStatus,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

/// Which validators this change makes relevant.
pub fn discover(project_dir: &Path, files: &[String]) -> Vec<ValidatorCommand> {
    discover_with(project_dir, files, &path_has_command)
}

/// [`discover`] with an injectable "is this command installed" probe.
///
/// Tests use it to assert both presence and absence without depending on the
/// machine's toolchain. Discovery never installs anything.
pub fn discover_with(
    project_dir: &Path,
    files: &[String],
    exists: &dyn Fn(&str) -> bool,
) -> Vec<ValidatorCommand> {
    let mut out = Vec::new();
    let has_rust = files.iter().any(|file| language_of(file) == Language::Rust);
    let script_files: Vec<&String> = files
        .iter()
        .filter(|file| language_of(file).is_script())
        .filter(|file| project_dir.join(file).is_file())
        .collect();

    if has_rust && project_dir.join("Cargo.toml").is_file() {
        out.push(ValidatorCommand::build(
            "cargo",
            "cargo",
            &["check", "--quiet", "--message-format", "short"],
            &[
                ("CARGO_NET_OFFLINE", "true"),
                ("CARGO_INCREMENTAL", "0"),
                ("NO_COLOR", "1"),
            ],
        ));
    }

    if !script_files.is_empty() {
        if let Some(tsc) = local_tsc(project_dir) {
            out.push(ValidatorCommand::build(
                "tsc",
                "node",
                &[tsc.as_str(), "--noEmit", "--pretty", "false"],
                &[("NO_COLOR", "1"), ("CI", "1")],
            ));
        }
        if let Some(eslint) = local_eslint(project_dir) {
            let mut args = vec![
                eslint,
                "--format".to_string(),
                "json".to_string(),
                "--no-error-on-unmatched-pattern".to_string(),
            ];
            args.extend(
                script_files
                    .iter()
                    .take(ESLINT_TARGETS)
                    .map(|f| f.to_string()),
            );
            out.push(ValidatorCommand::with_args(
                "eslint",
                "node",
                args,
                npm_offline_env(),
            ));
        }
    }

    let python_files: Vec<String> = files
        .iter()
        .filter(|file| language_of(file) == Language::Python)
        .filter(|file| project_dir.join(file.as_str()).is_file())
        .cloned()
        .collect();
    if !python_files.is_empty() {
        discover_python(project_dir, &python_files, exists, &mut out);
    }

    let go_files: Vec<String> = files
        .iter()
        .filter(|file| language_of(file) == Language::Go)
        .filter(|file| project_dir.join(file.as_str()).is_file())
        .cloned()
        .collect();
    if !go_files.is_empty() && project_dir.join("go.mod").is_file() {
        discover_go(project_dir, &go_files, exists, &mut out);
    }

    out
}

fn npm_offline_env() -> Vec<(String, String)> {
    [
        ("NO_COLOR", "1"),
        ("CI", "1"),
        ("npm_config_offline", "true"),
        ("npm_config_audit", "false"),
        ("npm_config_fund", "false"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn python_env() -> Vec<(String, String)> {
    [
        ("NO_COLOR", "1"),
        ("PYTHONIOENCODING", "utf-8"),
        ("PYTHONDONTWRITEBYTECODE", "1"),
        ("PIP_NO_INDEX", "1"),
        ("PIP_DISABLE_PIP_VERSION_CHECK", "1"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn go_env() -> Vec<(String, String)> {
    [
        ("NO_COLOR", "1"),
        // Never fetch a module, checksum database or toolchain during a gate.
        ("GOPROXY", "off"),
        ("GOSUMDB", "off"),
        ("GOTOOLCHAIN", "local"),
        ("GOFLAGS", "-mod=readonly"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

/// Python tools: a project virtualenv wins over PATH, but nothing is installed.
fn discover_python(
    project_dir: &Path,
    python_files: &[String],
    exists: &dyn Fn(&str) -> bool,
    out: &mut Vec<ValidatorCommand>,
) {
    let targets: Vec<String> = python_files
        .iter()
        .take(VALIDATOR_TARGETS)
        .cloned()
        .collect();

    if let Some(ruff) = python_tool(project_dir, "ruff", exists) {
        let mut args = vec![
            "check".to_string(),
            "--output-format".to_string(),
            "concise".to_string(),
            "--no-fix".to_string(),
        ];
        args.extend(targets.iter().cloned());
        out.push(ValidatorCommand::with_args(
            "ruff",
            &ruff,
            args,
            python_env(),
        ));
    }

    if let Some(pyright) = pyright_tool(project_dir, exists) {
        let mut args = pyright.1;
        args.extend(targets.iter().cloned());
        out.push(ValidatorCommand::with_args(
            "pyright",
            &pyright.0,
            args,
            python_env(),
        ));
    }

    let test_files: Vec<String> = python_files
        .iter()
        .filter(|file| is_test_file(file))
        .take(VALIDATOR_TARGETS)
        .cloned()
        .collect();
    if !test_files.is_empty() {
        if let Some(pytest) = python_tool(project_dir, "pytest", exists) {
            let mut args = vec!["-q".to_string()];
            args.extend(test_files);
            out.push(ValidatorCommand::with_args(
                "pytest",
                &pytest,
                args,
                python_env(),
            ));
        }
    }
}

fn python_tool(project_dir: &Path, tool: &str, exists: &dyn Fn(&str) -> bool) -> Option<String> {
    for root in [".venv", "venv", ".env"] {
        for relative in [
            format!("Scripts/{tool}.exe"),
            format!("bin/{tool}"),
            format!("Scripts/{tool}"),
        ] {
            let candidate = project_dir.join(root).join(relative);
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().to_string());
            }
        }
    }
    exists(tool).then(|| tool.to_string())
}

fn pyright_tool(
    project_dir: &Path,
    exists: &dyn Fn(&str) -> bool,
) -> Option<(String, Vec<String>)> {
    let local = project_dir.join("node_modules/pyright/index.js");
    if local.is_file() {
        return Some((
            "node".to_string(),
            vec![local.to_string_lossy().to_string()],
        ));
    }
    for tool in ["pyright", "basedpyright"] {
        if exists(tool) {
            return Some((tool.to_string(), Vec::new()));
        }
    }
    None
}

/// Go tools, only for a module (go.mod) that already has Go files in scope.
fn discover_go(
    _project_dir: &Path,
    go_files: &[String],
    exists: &dyn Fn(&str) -> bool,
    out: &mut Vec<ValidatorCommand>,
) {
    let dirs = go_package_dirs(go_files);
    if exists("go") {
        let mut vet = vec!["vet".to_string()];
        vet.extend(dirs.iter().cloned());
        out.push(ValidatorCommand::with_args("go_vet", "go", vet, go_env()));

        let mut test = vec!["test".to_string()];
        test.extend(dirs.iter().cloned());
        out.push(ValidatorCommand::with_args("go_test", "go", test, go_env()));
    }
    if exists("gofmt") {
        let mut args = vec!["-l".to_string()];
        args.extend(go_files.iter().take(GOFMT_TARGETS).cloned());
        out.push(ValidatorCommand::with_args(
            "gofmt",
            "gofmt",
            args,
            go_env(),
        ));
    }
    if exists("staticcheck") {
        let mut args = dirs;
        // staticcheck with no package argument checks the current module.
        if args.is_empty() {
            args.push(".".to_string());
        }
        out.push(ValidatorCommand::with_args(
            "staticcheck",
            "staticcheck",
            args,
            go_env(),
        ));
    }
}

fn go_package_dirs(go_files: &[String]) -> Vec<String> {
    let mut dirs: Vec<String> = go_files
        .iter()
        .map(|file| match file.rsplit_once('/') {
            Some((dir, _)) => format!("./{dir}"),
            None => ".".to_string(),
        })
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs.truncate(GO_TARGET_DIRS);
    dirs
}

fn local_tsc(project_dir: &Path) -> Option<String> {
    let candidate = project_dir.join("node_modules/typescript/bin/tsc");
    candidate
        .is_file()
        .then(|| candidate.to_string_lossy().to_string())
}

fn local_eslint(project_dir: &Path) -> Option<String> {
    let candidate = project_dir.join("node_modules/eslint/bin/eslint.js");
    candidate
        .is_file()
        .then(|| candidate.to_string_lossy().to_string())
}

/// Is `program` runnable from this process's PATH? Checks the executable
/// extensions itself, so discovery never spawns a probe process.
pub fn path_has_command(program: &str) -> bool {
    find_in_path(program).is_some()
}

/// Locate `program` on PATH without spawning it.
pub fn find_in_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let extensions: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .ok()
            .map(|raw| {
                raw.split(';')
                    .filter(|ext| !ext.is_empty())
                    .map(|ext| ext.to_ascii_lowercase())
                    .collect::<Vec<_>>()
            })
            .filter(|extensions| !extensions.is_empty())
            .unwrap_or_else(|| {
                vec![
                    ".exe".to_string(),
                    ".cmd".to_string(),
                    ".bat".to_string(),
                    ".com".to_string(),
                ]
            })
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path) {
        let bare = dir.join(program);
        if bare.is_file() {
            return Some(bare);
        }
        for extension in &extensions {
            let candidate = dir.join(format!("{program}{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Run one validator with a hard timeout and bounded output capture.
pub fn run_bounded(command: &ValidatorCommand, cwd: &Path, timeout: Duration) -> BoundedOutput {
    let started = Instant::now();
    let mut process = hidden_command(&command.program);
    process
        .args(&command.args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in &command.env {
        process.env(key, value);
    }

    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return BoundedOutput {
                status: BoundedStatus::Unavailable,
                stdout: String::new(),
                stderr: format!("`{}` was not found on PATH", command.program),
                duration_ms: started.elapsed().as_millis() as u64,
            }
        }
        Err(error) => {
            return BoundedOutput {
                status: BoundedStatus::Failed(error.to_string()),
                stdout: String::new(),
                stderr: String::new(),
                duration_ms: started.elapsed().as_millis() as u64,
            }
        }
    };

    let stdout_sink = Arc::new(Mutex::new(String::new()));
    let stderr_sink = Arc::new(Mutex::new(String::new()));
    let (done_tx, done_rx) = mpsc::channel::<()>();
    if let Some(stream) = child.stdout.take() {
        spawn_reader(stream, Arc::clone(&stdout_sink), done_tx.clone());
    } else {
        let _ = done_tx.send(());
    }
    if let Some(stream) = child.stderr.take() {
        spawn_reader(stream, Arc::clone(&stderr_sink), done_tx.clone());
    } else {
        let _ = done_tx.send(());
    }
    drop(done_tx);

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break BoundedStatus::Exited(status.code()),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    break BoundedStatus::TimedOut;
                }
                std::thread::sleep(POLL);
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                break BoundedStatus::Failed(error.to_string());
            }
        }
    };

    // Give readers a short grace to flush; a grandchild holding the pipe open
    // must not turn a finished run into a hang.
    let _ = done_rx.recv_timeout(Duration::from_millis(750));
    let _ = done_rx.recv_timeout(Duration::from_millis(750));

    let stdout = stdout_sink.lock().map(|s| s.clone()).unwrap_or_default();
    let stderr = stderr_sink.lock().map(|s| s.clone()).unwrap_or_default();

    BoundedOutput {
        status,
        stdout,
        stderr,
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

fn spawn_reader<R: Read + Send + 'static>(
    stream: R,
    sink: Arc<Mutex<String>>,
    done: mpsc::Sender<()>,
) {
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stream);
        let mut buffer = [0u8; 8192];
        let mut written = 0usize;
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if written >= OUTPUT_CAP {
                        // Keep draining so the child never blocks on a full pipe.
                        continue;
                    }
                    let take = (OUTPUT_CAP - written).min(read);
                    if let Ok(mut guard) = sink.lock() {
                        guard.push_str(&String::from_utf8_lossy(&buffer[..take]));
                    }
                    written += take;
                }
            }
        }
        let _ = done.send(());
    });
}

#[derive(Debug)]
struct ParsedFinding {
    rule: String,
    file: Option<String>,
    line: Option<u32>,
    message: String,
}

/// Parse a validator's output into findings.
pub fn findings_from(
    name: &str,
    project_dir: &Path,
    output: &BoundedOutput,
    level: QualityLevel,
    cap: usize,
) -> Vec<QualityFinding> {
    let text = format!("{}\n{}", output.stdout, output.stderr);
    let mut rows = match name {
        "cargo" => parse_cargo(&text, project_dir),
        "tsc" => parse_tsc(&text, project_dir),
        "eslint" => parse_eslint(&output.stdout, project_dir),
        "ruff" => parse_ruff(&text, project_dir),
        "pyright" => parse_pyright(&text, project_dir),
        "pytest" => parse_pytest(&text, project_dir),
        "go_vet" => parse_go_vet(&text, project_dir),
        "gofmt" => parse_gofmt(&output.stdout, project_dir),
        "staticcheck" => parse_staticcheck(&text, project_dir),
        "go_test" => parse_go_test(&text, project_dir),
        _ => parse_generic(&text),
    };
    rows.truncate(cap);
    rows.into_iter()
        .map(|row| QualityFinding::new(row.rule, level, row.file, row.line, row.message))
        .collect()
}

static CARGO_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<file>.+?):(?P<line>\d+):(?P<col>\d+): (?P<sev>error|warning)(?:\[(?P<code>[^\]]+)\])?: (?P<msg>.*)$",
    )
    .expect("cargo diagnostic regex")
});
static TSC_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<file>.+?)\((?P<line>\d+),(?P<col>\d+)\): (?P<sev>error|warning) (?P<code>TS\d+): (?P<msg>.*)$",
    )
    .expect("tsc diagnostic regex")
});
static RUFF_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<file>.+?):(?P<line>\d+):(?P<col>\d+): (?P<code>[A-Z]+[0-9]+) (?P<msg>.*)$")
        .expect("ruff diagnostic regex")
});
static PYRIGHT_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<file>.+?):(?P<line>\d+):(?P<col>\d+) - (?P<sev>error|warning|information): (?P<msg>.*)$",
    )
    .expect("pyright diagnostic regex")
});
static GO_VET_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<file>.+?\.go):(?P<line>\d+):(?P<col>\d+): (?P<msg>.*)$")
        .expect("go vet diagnostic regex")
});
static STATICCHECK_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?P<file>.+?):(?P<line>\d+):(?P<col>\d+): (?P<msg>.*) \((?P<code>[A-Z]+[0-9]+)\)$",
    )
    .expect("staticcheck diagnostic regex")
});
static GO_TEST_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<file>.+?\.go):(?P<line>\d+): (?P<msg>.*)$").expect("go test diagnostic regex")
});

fn parse_cargo(text: &str, project_dir: &Path) -> Vec<ParsedFinding> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if let Some(captures) = CARGO_LINE.captures(line) {
            if &captures["sev"] != "error" {
                continue;
            }
            let code = captures.name("code").map(|m| m.as_str().to_string());
            let file = relative_path(project_dir, &captures["file"]);
            let rule = match &code {
                Some(code) => format!("validator:cargo:{code}"),
                None => "validator:cargo".to_string(),
            };
            out.push(ParsedFinding {
                rule,
                file,
                line: captures["line"].parse().ok(),
                message: captures["msg"].trim().to_string(),
            });
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with("error:") || trimmed.starts_with("error[") {
            out.push(ParsedFinding {
                rule: "validator:cargo".to_string(),
                file: None,
                line: None,
                message: trimmed.to_string(),
            });
        }
    }
    out
}

fn parse_tsc(text: &str, project_dir: &Path) -> Vec<ParsedFinding> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(captures) = TSC_LINE.captures(line.trim_end()) else {
            continue;
        };
        if &captures["sev"] != "error" {
            continue;
        }
        out.push(ParsedFinding {
            rule: format!("validator:tsc:{}", &captures["code"]),
            file: relative_path(project_dir, &captures["file"]),
            line: captures["line"].parse().ok(),
            message: captures["msg"].trim().to_string(),
        });
    }
    out
}

#[derive(Deserialize)]
struct EslintFile {
    #[serde(rename = "filePath")]
    file_path: String,
    #[serde(default)]
    messages: Vec<EslintMessage>,
}

#[derive(Deserialize)]
struct EslintMessage {
    #[serde(default)]
    line: u32,
    #[serde(default)]
    severity: u32,
    message: String,
    #[serde(default, rename = "ruleId")]
    rule_id: Option<String>,
}

fn parse_eslint(stdout: &str, project_dir: &Path) -> Vec<ParsedFinding> {
    let Ok(files) = serde_json::from_str::<Vec<EslintFile>>(stdout) else {
        return parse_generic(stdout);
    };
    let mut out = Vec::new();
    for file in files {
        let path = relative_path(project_dir, &file.file_path);
        for message in file.messages {
            if message.severity < 2 {
                continue;
            }
            out.push(ParsedFinding {
                rule: format!(
                    "validator:eslint:{}",
                    message.rule_id.unwrap_or_else(|| "unknown".to_string())
                ),
                file: path.clone(),
                line: (message.line > 0).then_some(message.line),
                message: message.message,
            });
        }
    }
    out
}

fn parse_ruff(text: &str, project_dir: &Path) -> Vec<ParsedFinding> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(captures) = RUFF_LINE.captures(line.trim_end()) else {
            continue;
        };
        out.push(ParsedFinding {
            rule: format!("validator:ruff:{}", &captures["code"]),
            file: relative_path(project_dir, &captures["file"]),
            line: captures["line"].parse().ok(),
            message: captures["msg"].trim().to_string(),
        });
    }
    out
}

fn parse_pyright(text: &str, project_dir: &Path) -> Vec<ParsedFinding> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(captures) = PYRIGHT_LINE.captures(line.trim_end()) else {
            continue;
        };
        if &captures["sev"] != "error" {
            continue;
        }
        let (message, code) = trailing_code(captures["msg"].trim());
        out.push(ParsedFinding {
            rule: format!(
                "validator:pyright:{}",
                code.unwrap_or_else(|| "error".into())
            ),
            file: relative_path(project_dir, &captures["file"]),
            line: captures["line"].parse().ok(),
            message,
        });
    }
    out
}

/// Split a pyright message's trailing `(reportCode)` off the prose.
fn trailing_code(message: &str) -> (String, Option<String>) {
    if let Some(open) = message.rfind(" (") {
        if message.ends_with(')') {
            let code = &message[open + 2..message.len() - 1];
            if !code.is_empty() {
                return (message[..open].trim().to_string(), Some(code.to_string()));
            }
        }
    }
    (message.trim().to_string(), None)
}

fn parse_pytest(text: &str, project_dir: &Path) -> Vec<ParsedFinding> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_end();
        let (rest, rule) = if let Some(rest) = trimmed.strip_prefix("FAILED ") {
            (rest, "validator:pytest")
        } else if let Some(rest) = trimmed.strip_prefix("ERROR ") {
            (rest, "validator:pytest:error")
        } else {
            continue;
        };
        let (target, message) = rest.split_once(" - ").unwrap_or((rest, "failed"));
        let file = target.split("::").next().unwrap_or(target);
        out.push(ParsedFinding {
            rule: rule.to_string(),
            file: relative_path(project_dir, file),
            line: None,
            message: message.trim().to_string(),
        });
    }
    out
}

fn parse_go_vet(text: &str, project_dir: &Path) -> Vec<ParsedFinding> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(captures) = GO_VET_LINE.captures(line.trim_end()) else {
            continue;
        };
        out.push(ParsedFinding {
            rule: "validator:go_vet".to_string(),
            file: relative_path(project_dir, &captures["file"]),
            line: captures["line"].parse().ok(),
            message: captures["msg"].trim().to_string(),
        });
    }
    out
}

fn parse_gofmt(stdout: &str, project_dir: &Path) -> Vec<ParsedFinding> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(100)
        .map(|file| ParsedFinding {
            rule: "validator:gofmt".to_string(),
            file: relative_path(project_dir, file),
            line: None,
            message: "file is not gofmt-formatted".to_string(),
        })
        .collect()
}

fn parse_staticcheck(text: &str, project_dir: &Path) -> Vec<ParsedFinding> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(captures) = STATICCHECK_LINE.captures(line.trim_end()) else {
            continue;
        };
        out.push(ParsedFinding {
            rule: format!("validator:staticcheck:{}", &captures["code"]),
            file: relative_path(project_dir, &captures["file"]),
            line: captures["line"].parse().ok(),
            message: captures["msg"].trim().to_string(),
        });
    }
    out
}

fn parse_go_test(text: &str, project_dir: &Path) -> Vec<ParsedFinding> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_end();
        if let Some(captures) = GO_TEST_LINE.captures(trimmed) {
            out.push(ParsedFinding {
                rule: "validator:go_test".to_string(),
                file: relative_path(project_dir, &captures["file"]),
                line: captures["line"].parse().ok(),
                message: captures["msg"].trim().to_string(),
            });
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("--- FAIL: ") {
            let name = rest.split_whitespace().next().unwrap_or(rest);
            out.push(ParsedFinding {
                rule: "validator:go_test".to_string(),
                file: None,
                line: None,
                message: format!("test failed: {name}"),
            });
        }
    }
    out
}

fn parse_generic(text: &str) -> Vec<ParsedFinding> {
    text.lines()
        .filter(|line| line.to_ascii_lowercase().contains("error"))
        .take(100)
        .map(|line| ParsedFinding {
            rule: "validator:command".to_string(),
            file: None,
            line: None,
            message: line.trim().to_string(),
        })
        .collect()
}

/// Project-relative `/` path when `raw` is inside the project, else the raw
/// spelling (a tool error can name a file outside it).
fn relative_path(project_dir: &Path, raw: &str) -> Option<String> {
    let path = PathBuf::from(raw.replace('\\', "/"));
    let relative = if path.is_absolute() {
        path.strip_prefix(project_dir).ok()?.to_path_buf()
    } else {
        path
    };
    let mut parts = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return Some(raw.to_string()),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests_support::TempProject;

    fn output(stdout: &str, stderr: &str) -> BoundedOutput {
        BoundedOutput {
            status: BoundedStatus::Exited(Some(1)),
            stdout: stdout.to_string(),
            stderr: stderr.to_string(),
            duration_ms: 1,
        }
    }

    #[test]
    fn findings_from_uses_the_right_parser_per_tool() {
        let out = output("src/a.rs:1:1: error[E0001]: boom\n", "");
        let rows = findings_from(
            "cargo",
            Path::new("C:/demo"),
            &out,
            QualityLevel::Strict,
            10,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].rule, "validator:cargo:E0001");
        assert_eq!(rows[0].file.as_deref(), Some("src/a.rs"));
    }

    #[test]
    fn cargo_short_output_is_parsed_with_codes() {
        let text = "\
src/main.rs:10:5: error[E0308]: mismatched types
src/main.rs:4:1: warning: unused variable: `x`
error: could not compile `demo` (bin \"demo\") due to 1 previous error
";
        let findings = parse_cargo(text, Path::new("C:/demo"));
        assert_eq!(findings.len(), 2, "{findings:?}");
        assert_eq!(findings[0].rule, "validator:cargo:E0308");
        assert_eq!(findings[0].file.as_deref(), Some("src/main.rs"));
        assert_eq!(findings[0].line, Some(10));
        assert_eq!(findings[1].rule, "validator:cargo");
        assert!(findings[1].file.is_none());
    }

    #[test]
    fn tsc_output_is_parsed_with_ts_codes() {
        let text =
            "src/app.tsx(12,7): error TS2322: Type 'string' is not assignable to type 'number'.\n";
        let findings = parse_tsc(text, Path::new("C:/demo"));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, "validator:tsc:TS2322");
        assert_eq!(findings[0].file.as_deref(), Some("src/app.tsx"));
        assert_eq!(findings[0].line, Some(12));
    }

    #[test]
    fn eslint_json_keeps_errors_and_drops_warnings() {
        let json = r#"[
          {"filePath":"C:/demo/src/a.ts","messages":[
            {"line":3,"severity":2,"message":"Unexpected any","ruleId":"@typescript-eslint/no-explicit-any"},
            {"line":5,"severity":1,"message":"prefer const","ruleId":"prefer-const"}
          ]}
        ]"#;
        let findings = parse_eslint(json, Path::new("C:/demo"));
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].rule,
            "validator:eslint:@typescript-eslint/no-explicit-any"
        );
        assert_eq!(findings[0].file.as_deref(), Some("src/a.ts"));
        assert_eq!(findings[0].line, Some(3));
    }

    #[test]
    fn discovery_needs_the_manifest_and_the_local_tool() {
        let project = TempProject::new("validators-discovery");
        project.file("Cargo.toml", "[package]\nname = \"demo\"\n");
        project.file("src/a.rs", "fn a() {}\n");
        project.file("src/a.ts", "export const a = 1;\n");
        project.file("package.json", "{\"name\":\"demo\"}\n");

        let files = vec!["src/a.rs".to_string(), "src/a.ts".to_string()];
        let commands = discover(project.path(), &files);
        assert_eq!(commands.len(), 1, "{commands:?}");
        assert_eq!(commands[0].name, "cargo");
        assert!(commands[0]
            .env
            .iter()
            .any(|(key, value)| key == "CARGO_NET_OFFLINE" && value == "true"));

        project.file("node_modules/typescript/bin/tsc", "// tsc\n");
        project.file("node_modules/eslint/bin/eslint.js", "// eslint\n");
        let commands = discover(project.path(), &files);
        let names: Vec<&str> = commands.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["cargo", "tsc", "eslint"], "{commands:?}");
    }

    #[test]
    fn no_manifest_means_no_validator() {
        let project = TempProject::new("validators-none");
        project.file("src/a.rs", "fn a() {}\n");
        assert!(discover(project.path(), &["src/a.rs".to_string()]).is_empty());
    }

    #[test]
    fn python_validators_need_python_files_and_installed_tools() {
        let project = TempProject::new("validators-python");
        project.file("src/app.py", "def f():\n    return 1\n");
        project.file("tests/test_app.py", "def test_f():\n    assert True\n");
        let files = vec!["src/app.py".to_string(), "tests/test_app.py".to_string()];

        let none = discover_with(project.path(), &files, &|_| false);
        assert!(
            none.iter().all(|command| command.name != "ruff"),
            "{none:?}"
        );
        assert!(none.iter().all(|command| command.name != "pyright"));
        assert!(none.iter().all(|command| command.name != "pytest"));

        let all = discover_with(project.path(), &files, &|tool| {
            matches!(tool, "ruff" | "pyright" | "pytest")
        });
        let names: Vec<&str> = all.iter().map(|command| command.name.as_str()).collect();
        assert_eq!(names, vec!["ruff", "pyright", "pytest"], "{all:?}");
        assert!(all[0].args.iter().any(|arg| arg == "--no-fix"));
        assert!(all
            .iter()
            .all(|command| command.env.iter().any(|(key, _)| key == "NO_COLOR")));

        // A local virtualenv wins over PATH, and nothing else is added.
        project.file(".venv/Scripts/ruff.exe", "fake");
        let local = discover_with(project.path(), &files, &|_| false);
        assert_eq!(local.len(), 1, "{local:?}");
        assert_eq!(local[0].name, "ruff");
        assert!(local[0].program.ends_with("ruff.exe"));
    }

    #[test]
    fn go_validators_need_go_files_a_module_and_installed_tools() {
        let project = TempProject::new("validators-go");
        project.file("go.mod", "module demo\n\ngo 1.22\n");
        project.file("main.go", "package main\n\nfunc main() {}\n");
        project.file("pkg/svc/svc.go", "package svc\n");
        project.file("pkg/svc/svc_test.go", "package svc\n");
        let files = vec![
            "main.go".to_string(),
            "pkg/svc/svc.go".to_string(),
            "pkg/svc/svc_test.go".to_string(),
        ];

        let none = discover_with(project.path(), &files, &|_| false);
        assert!(none.is_empty(), "{none:?}");

        let all = discover_with(project.path(), &files, &|tool| {
            matches!(tool, "go" | "gofmt" | "staticcheck")
        });
        let names: Vec<&str> = all.iter().map(|command| command.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["go_vet", "go_test", "gofmt", "staticcheck"],
            "{all:?}"
        );
        assert!(all[0].args.contains(&"./pkg/svc".to_string()));
        assert!(all
            .iter()
            .filter(|command| command.program == "go")
            .all(|command| command
                .env
                .iter()
                .any(|(key, value)| key == "GOPROXY" && value == "off")));

        // No go.mod: the project does not declare Go, even with .go files.
        let bare = TempProject::new("validators-go-bare");
        bare.file("main.go", "package main\n");
        let commands = discover_with(bare.path(), &["main.go".to_string()], &|_| true);
        assert!(commands.is_empty(), "{commands:?}");
    }

    #[test]
    fn python_and_go_parsers_keep_codes_and_paths() {
        let ruff = parse_ruff(
            "src/a.py:3:1: F401 `os` imported but unused\n",
            Path::new("C:/demo"),
        );
        assert_eq!(ruff.len(), 1);
        assert_eq!(ruff[0].rule, "validator:ruff:F401");
        assert_eq!(ruff[0].file.as_deref(), Some("src/a.py"));

        let pyright = parse_pyright(
            "src/a.py:4:5 - error: Cannot access member (reportAttributeAccessIssue)\n\
             src/a.py:5:1 - warning: unused (reportUnusedImport)\n",
            Path::new("C:/demo"),
        );
        assert_eq!(pyright.len(), 1, "{pyright:?}");
        assert_eq!(
            pyright[0].rule,
            "validator:pyright:reportAttributeAccessIssue"
        );
        assert_eq!(pyright[0].message, "Cannot access member");

        let pytest = parse_pytest(
            "FAILED tests/test_a.py::test_one - AssertionError: boom\n",
            Path::new("C:/demo"),
        );
        assert_eq!(pytest.len(), 1);
        assert_eq!(pytest[0].file.as_deref(), Some("tests/test_a.py"));

        let vet = parse_go_vet("pkg/a.go:10:2: unreachable code\n", Path::new("C:/demo"));
        assert_eq!(vet.len(), 1);
        assert_eq!(vet[0].rule, "validator:go_vet");
        assert_eq!(vet[0].file.as_deref(), Some("pkg/a.go"));

        let fmt = parse_gofmt("main.go\npkg/a.go\n", Path::new("C:/demo"));
        assert_eq!(fmt.len(), 2);
        assert_eq!(fmt[0].rule, "validator:gofmt");

        let check = parse_staticcheck(
            "pkg/a.go:7:2: this value is never used (SA4006)\n",
            Path::new("C:/demo"),
        );
        assert_eq!(check[0].rule, "validator:staticcheck:SA4006");

        let test = parse_go_test(
            "--- FAIL: TestAdd (0.00s)\n\
             math_test.go:12: got 3, want 4\n",
            Path::new("C:/demo"),
        );
        assert_eq!(test.len(), 2, "{test:?}");
        assert!(test.iter().all(|row| row.rule == "validator:go_test"));
    }

    /// The crate-local process helper is the only spawn site.
    #[test]
    fn spawns_through_the_crate_helper() {
        let source = include_str!("validators.rs");
        let forbidden = ["Command", "::", "new("].concat();
        assert!(source.contains("process::hidden_command(&command.program)"));
        assert!(
            !source.contains(&forbidden),
            "spawn only through process::hidden_command"
        );
    }

    #[test]
    fn a_missing_program_is_unavailable_not_an_error() {
        let command = ValidatorCommand::build("ghost", "haru-quality-no-such-binary", &[], &[]);
        let result = run_bounded(&command, Path::new("."), Duration::from_secs(1));
        assert_eq!(result.status, BoundedStatus::Unavailable);
    }

    #[test]
    fn a_hung_command_times_out_and_is_killed() {
        #[cfg(windows)]
        let command =
            ValidatorCommand::build("sleep", "cmd", &["/C", "ping", "-n", "6", "127.0.0.1"], &[]);
        #[cfg(not(windows))]
        let command = ValidatorCommand::build("sleep", "sh", &["-c", "sleep 5"], &[]);

        let started = Instant::now();
        let result = run_bounded(&command, Path::new("."), Duration::from_millis(300));
        assert_eq!(result.status, BoundedStatus::TimedOut, "{result:?}");
        assert!(started.elapsed() < Duration::from_secs(4), "{result:?}");
    }

    #[test]
    fn a_quick_command_captures_output() {
        #[cfg(windows)]
        let command = ValidatorCommand::build("echo", "cmd", &["/C", "echo hello"], &[]);
        #[cfg(not(windows))]
        let command = ValidatorCommand::build("echo", "sh", &["-c", "echo hello"], &[]);
        let result = run_bounded(&command, Path::new("."), Duration::from_secs(10));
        assert!(result.status.success(), "{result:?}");
        assert!(result.stdout.contains("hello"), "{result:?}");
    }

    #[test]
    fn path_lookup_finds_a_real_tool_and_rejects_a_ghost() {
        assert!(path_has_command("cargo"), "cargo runs these tests");
        assert!(!path_has_command("haru-quality-no-such-binary"));
    }
}
