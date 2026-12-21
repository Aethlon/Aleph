//! ripgrep-backed workspace search.
//!
//! Everything that decides *what* to ask ripgrep is a pure function
//! ([`build_rg_invocation`]) so the argument construction - globs, case,
//! whole-word, literal-vs-regex, and the ignore rules - is unit-testable
//! without spawning anything. [`run_rg_search`] is the thin shell around it:
//! spawn, stream JSON records, kill on cancel.
//!
//! Two conventions are load-bearing and easy to get wrong:
//!
//!   * `crate::proc::hidden_cmd` is the *only* way to spawn here. HARU is a
//!     GUI (windows-subsystem) process; a bare `Command::new` pops a console
//!     window on Windows, and `output()` pops one just like `spawn()`.
//!   * `rg` is invoked with `--no-config`. A user `~/.ripgreprc` (or
//!     `$RIPGREP_CONFIG_PATH`) can carry `--no-ignore` or a conflicting `-g`,
//!     which would silently defeat the ignore rules this module promises.
//!
//! `.gitignore` handling is the reason ripgrep is worth the subprocess at all:
//! it is correct, hierarchical and cached, where the walker reimplements a
//! subset of it. Binary files are skipped by ripgrep's own detection, and
//! [`RgParser`] drops any record that still carries a NUL byte.

use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use once_cell::sync::OnceCell;
use serde::{Deserialize, Serialize};

use super::cancel::SearchOperation;
use super::{RunReport, SearchEvent, SearchWarning, WsSearchHit};

/// Directories that must never be searched, whatever the ignore files say.
/// `node_modules` in particular is *not* in ripgrep's defaults.
pub const ALWAYS_EXCLUDED_GLOBS: &[&str] = &[".git", "node_modules"];

/// Mirrors `MAX_SEARCH_FILE_BYTES` (2 MiB) in ripgrep's own size syntax so a
/// minified bundle is skipped by the searcher instead of being read into RAM.
pub const MAX_FILESIZE_ARG: &str = "2M";

/// Bounded stderr capture: a pathological workspace can produce a warning per
/// file, and this buffer is only used to surface a sample of them.
const MAX_STDERR_LINES: usize = 64;
const MAX_STDERR_LINE_BYTES: usize = 1024;

// -- Argument construction (pure) --------------------------------------------

/// Everything [`build_rg_invocation`] needs. Built by `ResolvedSearch::resolve`
/// in the parent module, so the sandbox check and the ignore rules are applied
/// before we get here rather than inside the argv builder.
pub struct RgPlan<'a> {
    pub root: &'a Path,
    pub query: &'a str,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub include_globs: &'a [String],
    pub exclude_globs: &'a [String],
    /// Absolute, already-sandbox-checked paths. `[root]` for a workspace-wide
    /// search; the open-editor file list for the "open editors" scope.
    pub search_paths: &'a [PathBuf],
}

/// A resolved spawn: program plus argv. Returning this instead of spawning is
/// what makes the argument construction testable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgInvocation {
    pub program: String,
    pub args: Vec<String>,
}

/// Build the ripgrep command line for `plan`.
///
/// Flag choices, and why:
///
/// | flag | why |
/// |---|---|
/// | `--json` | structured records with per-submatch byte offsets; no heading/context parsing |
/// | `--no-config` | a user `ripgreprc` could disable `.gitignore` handling |
/// | `--hidden` | parity with the walker, which searches dotfiles (`.github/`, `.haru/`) |
/// | `--glob !.git` `--glob !node_modules` | `--hidden` un-hides `.git`; `node_modules` is never in rg's defaults |
/// | `--max-filesize 2M` | skip bundles/binaries without reading them |
/// | `--ignore-case` | Unicode-aware, unlike the walker's ASCII-only lowering |
/// | `--fixed-strings` | literal search; the only mode where a `-` prefixed query is not a flag |
/// | `--word-regexp` | whole-word, equivalent to the engine's `\b…\b` |
/// | `-e <query>` | `-e` is unambiguous even when the query looks like a flag |
/// | `--` | a search path can never be mistaken for an option |
pub fn build_rg_invocation(plan: &RgPlan) -> RgInvocation {
    let mut args: Vec<String> =
        Vec::with_capacity(16 + plan.include_globs.len() * 2 + plan.exclude_globs.len() * 2);

    args.push("--json".to_string());
    args.push("--no-config".to_string());
    args.push("--hidden".to_string());
    args.push("--max-filesize".to_string());
    args.push(MAX_FILESIZE_ARG.to_string());

    for g in ALWAYS_EXCLUDED_GLOBS {
        args.push("--glob".to_string());
        args.push(format!("!{}", g));
    }
    // User excludes are negations too, and come first so a later `--glob`
    // include cannot re-admit them.
    for g in plan.exclude_globs {
        args.push("--glob".to_string());
        args.push(format!("!{}", g));
    }
    for g in plan.include_globs {
        args.push("--glob".to_string());
        args.push(g.clone());
    }

    if !plan.case_sensitive {
        args.push("--ignore-case".to_string());
    }
    if !plan.regex {
        args.push("--fixed-strings".to_string());
    }
    if plan.whole_word {
        args.push("--word-regexp".to_string());
    }

    args.push("-e".to_string());
    args.push(plan.query.to_string());

    args.push("--".to_string());
    for p in plan.search_paths {
        args.push(p.to_string_lossy().to_string());
    }

    RgInvocation {
        program: "rg".to_string(),
        args,
    }
}

// -- Path normalisation (pure) ------------------------------------------------

/// Turn a path ripgrep echoed back into a project-relative, forward-slash
/// path - or `None` when it is not under `root`.
///
/// This is the output-side half of the sandbox: the input side checks the
/// paths we hand to ripgrep, and this checks the paths ripgrep hands back. A
/// record we cannot place inside the project is dropped, never surfaced.
pub fn rel_from_root(root: &Path, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    // A client on Windows can send backslashes even when the server is Linux
    // (and vice versa for recorded results). Normalize here rather than
    // treating `\` as a filename character on the other platform.
    #[cfg(not(windows))]
    let raw = raw.replace('\\', "/");
    #[cfg(windows)]
    let raw = raw.to_string();
    let p = crate::shell::strip_unc_prefix(PathBuf::from(raw));
    let joined = if p.is_absolute() {
        p
    } else {
        root.to_path_buf().join(p)
    };
    rel_components(&joined, root)
}

fn rel_components(joined: &Path, root: &Path) -> Option<String> {
    let j: Vec<Component> = joined
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    let r: Vec<Component> = root
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    if j.len() <= r.len() {
        return None;
    }
    let eq = |a: &Component, b: &Component| {
        let a = a.as_os_str().to_string_lossy();
        let b = b.as_os_str().to_string_lossy();
        if cfg!(windows) {
            a.eq_ignore_ascii_case(&b)
        } else {
            a == b
        }
    };
    if !j.iter().zip(r.iter()).all(|(a, b)| eq(a, b)) {
        return None;
    }
    let out: Vec<String> = j[r.len()..]
        .iter()
        .map(|c| c.as_os_str().to_string_lossy().replace('\\', "/"))
        .collect();
    if out.is_empty() {
        return None;
    }
    Some(out.join("/"))
}

/// UTF-16 code units before `byte_off`, clamped down to a char boundary.
/// Submatch offsets come from ripgrep as byte offsets into the line.
fn byte_to_utf16(line: &str, byte_off: usize) -> usize {
    let mut off = byte_off.min(line.len());
    while off > 0 && !line.is_char_boundary(off) {
        off -= 1;
    }
    line[..off].encode_utf16().count()
}

// -- stderr classification (pure) ---------------------------------------------

/// Turn one `rg: …` stderr line into a warning the UI can render, or `None`
/// for anything that is not a per-file diagnostic.
///
/// Ripgrep reports unreadable files on stderr (`rg: src/x.rs: Access is
/// denied. (os error 5)`) even in `--json` mode, and those lines are the only
/// signal the user gets for a file the search silently could not read.
pub fn classify_stderr_line(line: &str) -> Option<SearchWarning> {
    let line = line.trim();
    if line.is_empty() || !line.starts_with("rg:") {
        return None;
    }
    let body = line.trim_start_matches("rg:").trim();
    let lower = body.to_ascii_lowercase();
    let kind = if lower.contains("access is denied")
        || lower.contains("permission denied")
        || lower.contains("os error 5")
        || lower.contains("os error 13")
    {
        "permission-denied"
    } else if lower.contains("binary") {
        "binary"
    } else if lower.contains("no such file") || lower.contains("os error 2") {
        "missing"
    } else {
        "error"
    };
    // `rg: <path>: <message>` — split on the last `: ` that leaves a message.
    let (file, message) = match body.rfind(": ") {
        Some(i) if i > 0 => (
            Some(body[..i].trim().to_string()),
            body[i + 2..].trim().to_string(),
        ),
        _ => (None, body.to_string()),
    };
    Some(SearchWarning {
        kind: kind.to_string(),
        message,
        file,
    })
}

// -- JSON record parsing (pure) -----------------------------------------------

#[derive(Deserialize, Debug, Default)]
struct RgMessage {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    data: Option<RgData>,
}

#[derive(Deserialize, Debug, Default)]
struct RgData {
    #[serde(default)]
    path: Option<RgText>,
    #[serde(default)]
    lines: Option<RgText>,
    #[serde(default)]
    line_number: Option<u64>,
    #[serde(default)]
    submatches: Option<Vec<RgSubmatch>>,
    #[serde(default)]
    binary_offset: Option<u64>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize, Debug, Default)]
struct RgText {
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize, Debug, Default)]
struct RgSubmatch {
    #[serde(default)]
    start: usize,
    #[serde(default)]
    end: usize,
}

/// Incremental `--json` reader. Fed one line at a time; emits hits through
/// `on_hit` as soon as a `match` record is parsed, so results stream in file
/// order instead of arriving in one lump at exit.
pub struct RgParser<'a> {
    root: &'a Path,
    on_event: &'a mut dyn FnMut(SearchEvent),
    current: Option<String>,
    pub files_scanned: u64,
    pub hits: u64,
    pub warnings: Vec<SearchWarning>,
    /// Number of records that could not be parsed. Surfaced, not swallowed:
    /// a truncated or wrong-version `rg` must not look like "no matches".
    pub malformed: u64,
}

impl<'a> RgParser<'a> {
    pub fn new(root: &'a Path, on_event: &'a mut dyn FnMut(SearchEvent)) -> Self {
        Self {
            root,
            on_event,
            current: None,
            files_scanned: 0,
            hits: 0,
            warnings: Vec::new(),
            malformed: 0,
        }
    }

    /// One binary warning per file, whichever detector fired first. ripgrep can
    /// report both a NUL in a match line and a `binary_offset` on the same file;
    /// the UI needs "this file was binary", not a duplicate pair.
    fn push_binary_warning(&mut self, file: Option<String>, message: String) {
        if let Some(name) = file.as_deref() {
            if self
                .warnings
                .iter()
                .any(|w| w.kind == "binary" && w.file.as_deref() == Some(name))
            {
                return;
            }
        }
        self.warnings.push(SearchWarning {
            kind: "binary".to_string(),
            message,
            file,
        });
    }

    pub fn feed(&mut self, raw_line: &str) {
        let line = raw_line.trim_end_matches(['\n', '\r']);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let msg: RgMessage = match serde_json::from_str(trimmed) {
            Ok(m) => m,
            Err(_) => {
                self.malformed += 1;
                return;
            }
        };
        match msg.kind.as_str() {
            "begin" => {
                self.current = msg
                    .data
                    .as_ref()
                    .and_then(|d| d.path.as_ref())
                    .and_then(|p| p.text.clone())
                    .and_then(|raw| rel_from_root(self.root, &raw));
            }
            "match" => {
                if let Some(hits) = self.collect_hits(&msg) {
                    for h in hits {
                        (self.on_event)(SearchEvent::Hit(h));
                        self.hits += 1;
                    }
                }
            }
            "end" => {
                // `binary_offset` is set exactly when ripgrep's binary
                // detection fired. Recursive runs drop such files entirely, so
                // this only fires for explicitly-passed paths.
                if let Some(offset) = msg.data.as_ref().and_then(|d| d.binary_offset) {
                    if let Some(path) = self.current.clone() {
                        self.push_binary_warning(
                            Some(path),
                            format!("binary file skipped (NUL byte at offset {offset})"),
                        );
                    }
                }
                self.current = None;
                self.files_scanned += 1;
                (self.on_event)(SearchEvent::File { matches: self.hits });
            }
            "error" => {
                let message = msg
                    .data
                    .as_ref()
                    .and_then(|d| d.message.clone())
                    .unwrap_or_else(|| "ripgrep reported an error".to_string());
                self.warnings.push(SearchWarning {
                    kind: "error".to_string(),
                    message,
                    file: self.current.clone(),
                });
            }
            // "summary" carries aggregate stats we derive ourselves.
            _ => {}
        }
    }

    fn collect_hits(&mut self, msg: &RgMessage) -> Option<Vec<WsSearchHit>> {
        let data = msg.data.as_ref()?;
        let raw_path = data
            .path
            .as_ref()
            .and_then(|p| p.text.clone())
            .or_else(|| self.current.clone())?;
        // Fail closed: a path we cannot place under the root is dropped whole,
        // along with its hits, rather than reported with a bogus relative path.
        let Some(file_path) = rel_from_root(self.root, &raw_path) else {
            self.warnings.push(SearchWarning {
                kind: "out-of-scope".to_string(),
                message: format!("ignored a result outside the project root: {}", raw_path),
                file: None,
            });
            return None;
        };
        let line_no = data.line_number?;
        let line_text = strip_eol(data.lines.as_ref()?.text.as_deref()?);
        // Defence in depth: ripgrep already skips binaries, but a record that
        // still carries a NUL would poison the editor's line rendering.
        if line_text.contains('\0') {
            self.push_binary_warning(
                Some(file_path),
                "binary content skipped (NUL byte in matching line)".to_string(),
            );
            return None;
        }
        let submatches = data.submatches.as_ref()?;
        let mut out = Vec::with_capacity(submatches.len());
        for sm in submatches {
            // A zero-length submatch cannot be highlighted or replaced
            // positionally; ripgrep does not emit them, but a defensive skip
            // costs one comparison and removes a whole class of bug.
            if sm.end <= sm.start {
                continue;
            }
            out.push(WsSearchHit {
                file_path: file_path.clone(),
                line: line_no as u32,
                column: byte_to_utf16(&line_text, sm.start) as u32 + 1,
                end_column: byte_to_utf16(&line_text, sm.end) as u32 + 1,
                line_text: line_text.clone(),
            });
        }
        if out.is_empty() {
            None
        } else {
            Some(out)
        }
    }
}

fn strip_eol(s: &str) -> String {
    match s.strip_suffix("\r\n") {
        Some(t) => t,
        None => s.strip_suffix('\n').unwrap_or(s),
    }
    .to_string()
}

// -- Availability probe ------------------------------------------------------

#[derive(Serialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RgProbe {
    pub available: bool,
    pub path: Option<String>,
    pub version: Option<String>,
}

static PROBE: OnceCell<RgProbe> = OnceCell::new();

/// Cached: the answer cannot change within a process run in any way that
/// matters, and a search must not pay two extra spawns to learn it.
pub fn probe() -> &'static RgProbe {
    PROBE.get_or_init(probe_uncached)
}

pub fn probe_uncached() -> RgProbe {
    let Some(path) = locate() else {
        return RgProbe::default();
    };
    let version = read_version(&path);
    RgProbe {
        available: version.is_some(),
        path: Some(path),
        version,
    }
}

#[cfg(windows)]
fn locate() -> Option<String> {
    let out = crate::proc::hidden_cmd("where.exe")
        .arg("rg")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

#[cfg(not(windows))]
fn locate() -> Option<String> {
    let out = crate::proc::hidden_cmd("which")
        .arg("rg")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_string)
}

fn read_version(path: &str) -> Option<String> {
    let out = crate::proc::hidden_cmd(path)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text
        .lines()
        .next()
        .map(str::trim)
        .filter(|l| !l.is_empty())?;
    Some(first.to_string())
}

// -- Streaming runner --------------------------------------------------------

pub struct RgHooks<'a> {
    pub op: &'a SearchOperation,
    pub max_results: usize,
    pub on_event: &'a mut dyn FnMut(SearchEvent),
}

/// Spawn `inv`, stream its records into `hooks`, and return a summary.
///
/// Cancellation has two halves, matching `cancel::SearchOperation`:
/// the flag is polled between records, and the child is killed - which is what
/// actually unblocks a reader parked on a huge line or a stalled filesystem.
pub fn run_rg_search(
    inv: &RgInvocation,
    root: &Path,
    hooks: &mut RgHooks,
) -> Result<RunReport, String> {
    let started = Instant::now();
    let mut child = spawn(inv)?;
    hooks.op.set_pid(child.id());

    // stderr must be drained concurrently: a workspace with thousands of
    // unreadable files fills the pipe buffer and would deadlock the reader.
    let drain = child
        .stderr
        .take()
        .map(|e| std::thread::spawn(move || drain_stderr(e)));

    let mut report = RunReport::default();
    let stdout = child.stdout.take();
    let Some(stdout) = stdout else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("ripgrep produced no stdout pipe".to_string());
    };

    let mut reader = BufReader::new(stdout);
    let mut buf = String::new();
    let mut emitted = 0usize;
    let mut truncated = false;

    {
        let mut on_event = &mut *hooks.on_event;
        let mut parser = RgParser::new(root, &mut on_event);
        loop {
            if hooks.op.is_cancelled() {
                break;
            }
            buf.clear();
            match reader.read_line(&mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    let before = parser.hits;
                    parser.feed(&buf);
                    emitted += (parser.hits - before) as usize;
                    if emitted >= hooks.max_results {
                        truncated = true;
                        break;
                    }
                }
                Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => {
                    report.warnings.push(SearchWarning {
                        kind: "io".to_string(),
                        message: format!("reading ripgrep output failed: {}", e),
                        file: None,
                    });
                    break;
                }
            }
        }
        report.files_scanned = parser.files_scanned;
        report.matches = parser.hits;
        report.malformed = parser.malformed;
        report.warnings.append(&mut parser.warnings);
    }

    // Truncating or cancelling both need the child gone before we return, or
    // ripgrep keeps burning a core on results nobody will read.
    if truncated || hooks.op.is_cancelled() {
        let _ = child.kill();
    }
    let status = child.wait();
    hooks.op.clear_pid();

    if let Some(handle) = drain {
        if let Ok(lines) = handle.join() {
            for line in lines {
                if let Some(w) = classify_stderr_line(&line) {
                    report.warnings.push(w);
                }
            }
        }
    }

    report.truncated = truncated;
    report.cancelled = hooks.op.is_cancelled();
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    // 0 = matches found, 1 = no matches, 2 = error, killed = no exit code.
    match status {
        Ok(status) => {
            report.exit_code = status.code();
            if report.exit_code == Some(2) {
                report.warnings.push(SearchWarning {
                    kind: "error".to_string(),
                    message: "ripgrep exited with an error (exit code 2)".to_string(),
                    file: None,
                });
            }
        }
        Err(e) => report.warnings.push(SearchWarning {
            kind: "io".to_string(),
            message: format!("reaping ripgrep failed: {}", e),
            file: None,
        }),
    }
    Ok(report)
}

fn drain_stderr(mut e: impl Read) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut reader = BufReader::new(&mut e);
    let mut line = String::new();
    while out.len() < MAX_STDERR_LINES {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                if line.len() > MAX_STDERR_LINE_BYTES {
                    line.truncate(MAX_STDERR_LINE_BYTES);
                }
                out.push(line.clone());
            }
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    out
}

/// `hidden_cmd` + the piped stdio a streaming reader needs. On unix the child
/// is put in its own process group so the shared `kill_process_tree` (which
/// signals the group) cannot reach back into HARU itself.
fn spawn(inv: &RgInvocation) -> Result<Child, String> {
    let mut cmd: Command = crate::proc::hidden_cmd(&inv.program);
    cmd.args(&inv.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .map_err(|e| format!("could not start ripgrep ({}): {}", inv.program, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[allow(clippy::too_many_arguments)]
    fn plan<'a>(
        root: &'a Path,
        query: &'a str,
        search_paths: &'a [PathBuf],
        regex: bool,
        cs: bool,
        ww: bool,
        inc: &'a [String],
        exc: &'a [String],
    ) -> RgPlan<'a> {
        RgPlan {
            root,
            query,
            regex,
            case_sensitive: cs,
            whole_word: ww,
            include_globs: inc,
            exclude_globs: exc,
            search_paths,
        }
    }

    #[test]
    fn workspace_search_argv_is_fixed_and_ignore_safe() {
        let root = PathBuf::from("/proj");
        let paths = vec![root.clone()];
        let inv = build_rg_invocation(&plan(
            &root,
            "needle",
            &paths,
            false,
            false,
            false,
            &[],
            &[],
        ));
        assert_eq!(inv.program, "rg");
        assert_eq!(
            inv.args,
            vec![
                "--json",
                "--no-config",
                "--hidden",
                "--max-filesize",
                "2M",
                "--glob",
                "!.git",
                "--glob",
                "!node_modules",
                "--ignore-case",
                "--fixed-strings",
                "-e",
                "needle",
                "--",
                "/proj",
            ]
        );
    }

    #[test]
    fn case_regex_word_flags_toggle_independently() {
        let root = PathBuf::from("/proj");
        let paths = vec![root.clone()];

        let inv = build_rg_invocation(&plan(&root, "x", &paths, true, true, true, &[], &[]));
        // regex + case-sensitive + whole-word: no --ignore-case, no
        // --fixed-strings, but --word-regexp.
        assert!(!inv.args.iter().any(|a| a == "--ignore-case"));
        assert!(!inv.args.iter().any(|a| a == "--fixed-strings"));
        assert!(inv.args.iter().any(|a| a == "--word-regexp"));

        let inv = build_rg_invocation(&plan(&root, "x", &paths, false, true, false, &[], &[]));
        assert!(!inv.args.iter().any(|a| a == "--ignore-case"));
        assert!(inv.args.iter().any(|a| a == "--fixed-strings"));
        assert!(!inv.args.iter().any(|a| a == "--word-regexp"));
    }

    #[test]
    fn globs_are_negated_excludes_then_bare_includes() {
        let root = PathBuf::from("/proj");
        let paths = vec![root.clone()];
        let inc = vec!["src/**/*.ts".to_string(), "*.rs".to_string()];
        let exc = vec!["dist".to_string(), "*.lock".to_string()];
        let inv = build_rg_invocation(&plan(&root, "x", &paths, false, false, false, &inc, &exc));
        let globs: Vec<&String> = inv
            .args
            .iter()
            .filter(|a| a.starts_with('!') || a.contains("*"))
            .collect();
        assert!(globs.contains(&&"!dist".to_string()));
        assert!(globs.contains(&&"!*.lock".to_string()));
        assert!(globs.contains(&&"src/**/*.ts".to_string()));
        assert!(globs.contains(&&"*.rs".to_string()));
        // A user include must never be negated.
        assert!(!globs.contains(&&"!src/**/*.ts".to_string()));
        // Always-excluded dirs survive whatever the caller passed.
        assert!(inv.args.iter().any(|a| a == "!.git"));
        assert!(inv.args.iter().any(|a| a == "!node_modules"));
        // Excludes are emitted before includes so an include cannot re-admit.
        let ex = inv.args.iter().position(|a| a == "!dist").unwrap();
        let inc_at = inv.args.iter().position(|a| a == "src/**/*.ts").unwrap();
        assert!(ex < inc_at);
    }

    #[test]
    fn query_and_paths_are_separated_by_an_end_of_options_marker() {
        let root = PathBuf::from("/proj");
        let paths = vec![PathBuf::from("/proj/a.rs"), PathBuf::from("/proj/b.rs")];
        // A query that looks like a flag must stay a query, and a path that
        // looks like a flag must stay a path.
        let inv = build_rg_invocation(&plan(
            &root,
            "-e --json",
            &paths,
            false,
            true,
            false,
            &[],
            &[],
        ));
        let sep = inv.args.iter().position(|a| a == "--").unwrap();
        assert_eq!(&inv.args[sep + 1..], &["/proj/a.rs", "/proj/b.rs"]);
        let e = inv.args.iter().position(|a| a == "-e").unwrap();
        assert_eq!(inv.args[e + 1], "-e --json");
    }

    #[test]
    fn rel_from_root_accepts_relative_absolute_and_dotted_forms() {
        let root = Path::new("/proj");
        assert_eq!(
            rel_from_root(root, "/proj/src/a.rs").as_deref(),
            Some("src/a.rs")
        );
        assert_eq!(rel_from_root(root, "src/a.rs").as_deref(), Some("src/a.rs"));
        assert_eq!(
            rel_from_root(root, "./src/a.rs").as_deref(),
            Some("src/a.rs")
        );
        assert_eq!(
            rel_from_root(root, "/proj\\src\\a.rs").as_deref(),
            Some("src/a.rs")
        );
    }

    #[test]
    fn rel_from_root_fails_closed_outside_the_root() {
        let root = Path::new("/proj");
        assert_eq!(rel_from_root(root, "/etc/passwd"), None);
        // A sibling directory with the root as a *prefix* is not under it.
        assert_eq!(rel_from_root(root, "/projector/a.rs"), None);
        assert_eq!(rel_from_root(root, ""), None);
        assert_eq!(rel_from_root(root, "/proj"), None);
    }

    #[test]
    fn utf16_columns_account_for_surrogate_pairs() {
        // 🚀 is 2 UTF-16 units / 4 bytes.
        assert_eq!(byte_to_utf16("aAcdY~🚀b", 4), 4);
        // → is 3 bytes but a single UTF-16 unit.
        assert_eq!(byte_to_utf16("→", 3), 1);
        // An offset that is not a char boundary clamps down instead of panicking.
        assert_eq!(byte_to_utf16("aé", 2), 1);
        assert_eq!(byte_to_utf16("abc", 99), 3);
    }

    #[test]
    fn classify_stderr_permission_denied_and_binary() {
        let w = classify_stderr_line("rg: src\\secret.rs: Access is denied. (os error 5)").unwrap();
        assert_eq!(w.kind, "permission-denied");
        assert_eq!(w.file.as_deref(), Some("src\\secret.rs"));
        assert!(w.message.contains("Access is denied"));

        let w = classify_stderr_line("rg: /proj/blob.dat: binary file matches").unwrap();
        assert_eq!(w.kind, "binary");

        let w = classify_stderr_line("rg: /proj/gone.rs: No such file or directory (os error 2)")
            .unwrap();
        assert_eq!(w.kind, "missing");

        // Non-rg noise and blank lines are not diagnostics.
        assert!(classify_stderr_line("").is_none());
        assert!(classify_stderr_line("   ").is_none());
        assert!(classify_stderr_line("npm warn deprecated").is_none());
    }

    // -- Parser --------------------------------------------------------------

    struct Harness {
        hits: Vec<WsSearchHit>,
        files: Vec<u64>,
        warnings: Vec<SearchWarning>,
    }

    fn parse(root: &Path, jsonl: &str) -> Harness {
        let mut h = Harness {
            hits: Vec::new(),
            files: Vec::new(),
            warnings: Vec::new(),
        };
        {
            let mut on_event = |ev: SearchEvent| match ev {
                SearchEvent::Hit(hit) => h.hits.push(hit),
                SearchEvent::File { matches } => h.files.push(matches),
            };
            let mut parser = RgParser::new(root, &mut on_event);
            for line in jsonl.lines() {
                parser.feed(line);
            }
            h.warnings = parser.warnings;
        }
        h
    }

    const SIMPLE: &str = concat!(
        r#"{"type":"begin","data":{"path":{"text":"/proj/src/a.ts"}}}"#,
        "\n",
        r#"{"type":"match","data":{"path":{"text":"/proj/src/a.ts"},"lines":{"text":"const foo = 1;\n"},"line_number":1,"absolute_offset":0,"submatches":[{"match":{"text":"foo"},"start":6,"end":9}]}}"#,
        "\n",
        r#"{"type":"end","data":{"path":{"text":"/proj/src/a.ts"},"binary_offset":null,"stats":{"matches":1}}}"#,
        "\n",
        r#"{"type":"summary","data":{"stats":{"matches":1,"searches":1}}}"#,
        "\n",
    );

    #[test]
    fn parser_turns_records_into_utf16_hits() {
        let h = parse(Path::new("/proj"), SIMPLE);
        assert_eq!(h.hits.len(), 1);
        let hit = &h.hits[0];
        assert_eq!(hit.file_path, "src/a.ts");
        assert_eq!(hit.line, 1);
        assert_eq!(hit.column, 7);
        assert_eq!(hit.end_column, 10);
        assert_eq!(hit.line_text, "const foo = 1;");
        assert_eq!(h.files.len(), 1);
        assert_eq!(h.files[0], 1);
        assert!(h.warnings.is_empty());
    }
    #[test]
    fn parser_strips_crlf_and_keeps_columns_stable() {
        let jsonl = concat!(
            r#"{"type":"begin","data":{"path":{"text":"a.rs"}}}"#,
            "\n",
            r#"{"type":"match","data":{"path":{"text":"a.rs"},"lines":{"text":"foofoo\r\n"},"line_number":7,"submatches":[{"match":{"text":"foo"},"start":0,"end":3},{"match":{"text":"foo"},"start":3,"end":6}]}}"#,
            "\n",
            r#"{"type":"end","data":{"path":{"text":"a.rs"},"binary_offset":null}}"#,
            "\n",
        );
        let h = parse(Path::new("/proj"), jsonl);
        assert_eq!(h.hits.len(), 2);
        assert_eq!(h.hits[0].line, 7);
        assert_eq!(h.hits[0].line_text, "foofoo");
        assert_eq!((h.hits[0].column, h.hits[0].end_column), (1, 4));
        assert_eq!((h.hits[1].column, h.hits[1].end_column), (4, 7));
    }

    #[test]
    fn parser_reports_and_drops_binary_files() {
        let jsonl = concat!(
            r#"{"type":"begin","data":{"path":{"text":"/proj/blob.dat"}}}"#,
            "\n",
            r#"{"type":"match","data":{"path":{"text":"/proj/blob.dat"},"lines":{"text":"foo\u0000bar"},"line_number":1,"submatches":[{"match":{"text":"foo"},"start":0,"end":3}]}}"#,
            "\n",
            r#"{"type":"end","data":{"path":{"text":"/proj/blob.dat"},"binary_offset":3}}"#,
            "\n",
        );
        let h = parse(Path::new("/proj"), jsonl);
        assert!(h.hits.is_empty(), "binary content must never become a hit");
        assert_eq!(h.warnings.len(), 1);
        assert_eq!(h.warnings[0].kind, "binary");
        assert_eq!(h.warnings[0].file.as_deref(), Some("blob.dat"));
        // The file still counts as scanned - it was visited.
        assert_eq!(h.files.len(), 1);
        assert_eq!(h.files[0], 0);
    }

    #[test]
    fn parser_drops_out_of_root_records_entirely() {
        let jsonl = concat!(
            r#"{"type":"begin","data":{"path":{"text":"/etc/passwd"}}}"#,
            "\n",
            r#"{"type":"match","data":{"path":{"text":"/etc/passwd"},"lines":{"text":"root:x:0\n"},"line_number":1,"submatches":[{"match":{"text":"root"},"start":0,"end":4}]}}"#,
            "\n",
            r#"{"type":"end","data":{"path":{"text":"/etc/passwd"},"binary_offset":null}}"#,
            "\n",
        );
        let h = parse(Path::new("/proj"), jsonl);
        assert!(h.hits.is_empty());
        assert!(h.warnings.iter().any(|w| w.kind == "out-of-scope"));
    }

    #[test]
    fn parser_records_malformed_and_error_records() {
        let jsonl = concat!(
            "not json at all\n",
            "\n",
            r#"{"type":"error","data":{"message":"regex parse error"}}"#,
            "\n",
        );
        let h = parse(Path::new("/proj"), jsonl);
        assert_eq!(h.warnings.len(), 1);
        assert_eq!(h.warnings[0].kind, "error");
        assert!(h.warnings[0].message.contains("regex parse error"));
    }

    #[test]
    fn parser_survives_truncated_json() {
        // A killed ripgrep leaves a half-written record; it must not panic and
        // must not be reported as a match.
        let h = parse(Path::new("/proj"), r#"{"type":"match","data":{"path""#);
        assert!(h.hits.is_empty());
    }

    #[test]
    fn drain_stderr_is_bounded() {
        let noise: String = (0..(MAX_STDERR_LINES * 3))
            .map(|i| format!("rg: x{}: Access is denied. (os error 5)\n", i))
            .collect();
        let lines = drain_stderr(noise.as_bytes());
        assert_eq!(lines.len(), MAX_STDERR_LINES);
    }
}
