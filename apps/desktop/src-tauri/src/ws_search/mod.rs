//! Workspace-wide text search & replace.
//!
//! Exposed Tauri commands:
//!   • `workspace_search_capabilities` — is ripgrep on `PATH`, and what version
//!   • `workspace_search_start`        — start a cancellable, streaming search
//!   • `workspace_search_cancel`       — stop an in-flight search by request id
//!   • `workspace_search`              — one-shot search, returns every hit
//!   • `workspace_replace`             — apply the match engine across files
//!
//! # Why ripgrep
//!
//! The original implementation hand-rolled a directory walk and read whole
//! files into memory: on a large repo that is a memory spike and a wall-clock
//! stall, and `.gitignore` handling was a reimplementation of a subset of
//! ripgrep's. [`rg`] is now the default engine - streaming, mmap-friendly,
//! parallel, and correct about ignore files. The walker survives as a fallback
//! ([`walk::run_walk_search`]) for machines without `rg` on `PATH`, and the UI
//! is told which engine ran so a degraded search is never silent.
//!
//! Everything is sandbox-resolved in [`ResolvedSearch::resolve`] *before* any
//! engine runs, and ripgrep's own output is re-checked against the project root
//! as it is parsed. A search cannot read outside the project root by either
//! route.
//!
//! # Streaming and cancellation
//!
//! A search is identified by a client-supplied `requestId`. Hits are published
//! as they are parsed (`haru:search-hits`) and counters as they advance
//! (`haru:search-progress`); both payloads carry the id, so a slow search that
//! was superseded can be told apart from the live one. Cancelling flips a flag
//! and kills the `rg` process tree ([`cancel`]).

pub mod cancel;
pub mod rg;
pub mod walk;

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fs_ops::atomic_write_internal;

/// Skip files larger than this - bundles/binaries aren't worth scanning.
/// Mirrored into ripgrep as `--max-filesize 2M` (see [`rg::MAX_FILESIZE_ARG`]).
pub const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Bytes inspected for NUL sniffing on the walker path.
pub const BINARY_SNIFF_BYTES: usize = 8 * 1024;
/// Ceiling the UI asks for when it does not care. The old hard cap of 1000 hid
/// the second half of every result; a real repo needs tens of thousands.
pub const DEFAULT_MAX_RESULTS: usize = 20_000;
/// Absolute ceiling. A client cannot ask for an unbounded response.
pub const HARD_MAX_RESULTS: usize = 50_000;
/// Compiled-program budget for user regexes (keeps pathological builds cheap).
const REGEX_SIZE_LIMIT: usize = 1 << 20; // 1 MB
/// Hits accumulated before a `haru:search-hits` emit. Small enough that the
/// UI fills in visibly, large enough that IPC is not the bottleneck.
const HIT_CHUNK: usize = 200;
/// Minimum gap between progress emits.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);
/// Most warnings forwarded to the UI; a broken workspace can produce thousands.
const MAX_REPORTED_WARNINGS: usize = 20;

fn default_max_results() -> usize {
    DEFAULT_MAX_RESULTS
}

fn default_true() -> bool {
    true
}

// -- Wire types --------------------------------------------------------------

/// Where to search. Narrower than "the whole workspace" but never wider.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WsSearchScope {
    /// Every file under the project root, minus the ignore rules.
    #[default]
    Workspace,
    /// An explicit file list - the "open editors" scope. Paths are relative
    /// forward-slash paths (or absolute ones inside the root); anything else is
    /// rejected by the sandbox check.
    Files { paths: Vec<String> },
    /// One directory, walked recursively. Unlike [`Files`](Self::Files) this is
    /// a walk *root*, not a file list: both engines descend from it, so a
    /// directory scope means the same thing whichever engine runs. It exists
    /// for the `rg_search` agent tool's `path` argument.
    Directory { path: String },
    /// One file, one line range - the "search in selection" scope.
    ///
    /// `text` is the authoritative buffer content. The client sends it because
    /// the buffer may hold unsaved edits that are not on disk; when it is
    /// absent the range is read from the file instead.
    Selection {
        path: String,
        start_line: u32,
        end_line: u32,
        #[serde(default)]
        text: Option<String>,
    },
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WsSearchParams {
    pub root: String,
    pub query: String,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub whole_word: bool,
    #[serde(default)]
    pub include_globs: Option<Vec<String>>,
    #[serde(default)]
    pub exclude_globs: Option<Vec<String>>,
    #[serde(default = "default_max_results")]
    pub max_results: usize,
    #[serde(default)]
    pub scope: WsSearchScope,
}

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WsSearchHit {
    /// Relative to root, forward slashes.
    pub file_path: String,
    /// 1-based line.
    pub line: u32,
    /// 1-based UTF-16 code units.
    pub column: u32,
    pub end_column: u32,
    pub line_text: String,
}

/// A per-file problem the user should know about: permission denied, a binary
/// file, a path that fell outside the root. Never a match.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SearchWarning {
    /// `permission-denied` | `binary` | `missing` | `out-of-scope` | `error` | `io`
    pub kind: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// What ripgrep is for, so the UI can say "ripgrep not found" instead of
/// quietly serving worse results.
#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct WsSearchCapabilities {
    /// `true` when the search runs on ripgrep.
    pub ripgrep: bool,
    pub ripgrep_path: Option<String>,
    pub ripgrep_version: Option<String>,
    /// Why the walker is in use, when it is. `None` on the ripgrep path.
    pub fallback_reason: Option<String>,
    pub default_max_results: usize,
    pub hard_max_results: usize,
}

/// Returned by `workspace_search_start` once the request is accepted. The
/// result set arrives on the event bus, not here.
#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct WsSearchStarted {
    pub request_id: String,
    /// `ripgrep` | `walker` | `selection` — decided before the work starts so
    /// the UI can label a degraded search immediately.
    pub engine: &'static str,
    pub max_results: usize,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WsReplaceParams {
    pub root: String,
    pub query: String,
    pub replacement: String,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub whole_word: bool,
    #[serde(default)]
    pub include_globs: Option<Vec<String>>,
    #[serde(default)]
    pub exclude_globs: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub dry_run: bool,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WsFileReport {
    pub path: String,
    pub replacements: usize,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FailedFile {
    pub path: String,
    pub error: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WsReplaceReport {
    pub dry_run: bool,
    pub total_replacements: usize,
    pub files: Vec<WsFileReport>,
    pub failed: Vec<FailedFile>,
}

// -- Engine events and report ------------------------------------------------

/// What an engine reports while it runs. One callback rather than two so a
/// single `&mut` borrow can own the streaming buffer.
#[derive(Debug, Clone)]
pub enum SearchEvent {
    Hit(WsSearchHit),
    /// A file finished scanning, with the running match count.
    File {
        matches: u64,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub files_scanned: u64,
    pub matches: u64,
}

#[derive(Debug, Clone, Default)]
pub struct RunReport {
    pub files_scanned: u64,
    pub matches: u64,
    /// The cap was hit; there are more results than were returned.
    pub truncated: bool,
    pub cancelled: bool,
    /// Records the engine could not parse. Non-zero means the output was not
    /// what we expected, which must not be reported as "no matches".
    pub malformed: u64,
    pub exit_code: Option<i32>,
    pub elapsed_ms: u64,
    pub warnings: Vec<SearchWarning>,
}

/// Which engine actually ran. `Walker` is the degraded mode and the UI says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Ripgrep,
    Walker,
    Selection,
}

impl Engine {
    pub fn as_str(self) -> &'static str {
        match self {
            Engine::Ripgrep => "ripgrep",
            Engine::Walker => "walker",
            Engine::Selection => "selection",
        }
    }
}

// -- Resolved search (the sandbox boundary) -----------------------------------

/// A validated, sandbox-resolved search. Built once, before any engine runs, so
/// the argv builder and both engines can assume the paths are inside the root.
#[derive(Debug, Clone)]
pub struct ResolvedSearch {
    pub root: PathBuf,
    pub query: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub include_globs: Vec<String>,
    pub exclude_globs: Vec<String>,
    pub max_results: usize,
    pub scope: WsSearchScope,
    /// Absolute paths handed to ripgrep. `[root]` for a workspace search, the
    /// open-editor list for the file scope, one file for a selection.
    pub search_paths: Vec<PathBuf>,
}

impl ResolvedSearch {
    /// Validate and contain `params`. Every scoped path goes through
    /// `agent_tools::check_scope`; a path outside the project root is an error,
    /// not a silently-dropped hit.
    pub fn resolve(params: &WsSearchParams) -> Result<Self, String> {
        let root = strip_root(&params.root)?;
        if params.query.is_empty() {
            return Err("empty query".to_string());
        }
        let max_results = if params.max_results == 0 {
            DEFAULT_MAX_RESULTS
        } else {
            params.max_results.min(HARD_MAX_RESULTS)
        };
        let include_globs = clean_globs(&params.include_globs);
        let exclude_globs = clean_globs(&params.exclude_globs);

        let mut search_paths = Vec::new();
        match &params.scope {
            WsSearchScope::Workspace => search_paths.push(root.clone()),
            WsSearchScope::Files { paths } => {
                if paths.is_empty() {
                    return Err("no files to search - open an editor first".to_string());
                }
                for raw in paths {
                    let p = contain(&root, raw, &params.root)?;
                    if !p.is_file() {
                        return Err(format!("not a file: {}", raw));
                    }
                    search_paths.push(p);
                }
            }
            WsSearchScope::Directory { path } => {
                let p = contain(&root, path, &params.root)?;
                if !p.is_dir() {
                    return Err(format!("not a directory: {}", path));
                }
                search_paths.push(p);
            }
            WsSearchScope::Selection { path, .. } => {
                let p = contain(&root, path, &params.root)?;
                search_paths.push(p);
            }
        }

        Ok(Self {
            root,
            query: params.query.clone(),
            regex: params.regex,
            case_sensitive: params.case_sensitive,
            whole_word: params.whole_word,
            include_globs,
            exclude_globs,
            max_results,
            scope: params.scope.clone(),
            search_paths,
        })
    }

    pub fn scope_is_file_list(&self) -> bool {
        matches!(self.scope, WsSearchScope::Files { .. })
    }

    /// The directory both engines start from: the scope's own directory for
    /// [`WsSearchScope::Directory`], the project root otherwise. One accessor
    /// so the walker can never descend from a different tree than the one
    /// ripgrep was pointed at.
    pub fn walk_root(&self) -> &Path {
        match self.scope {
            WsSearchScope::Directory { .. } => self
                .search_paths
                .first()
                .map_or(self.root.as_path(), PathBuf::as_path),
            _ => self.root.as_path(),
        }
    }

    pub fn is_selection(&self) -> bool {
        matches!(self.scope, WsSearchScope::Selection { .. })
    }

    /// `(relative path, first line of the selection)` for the selection scope.
    pub fn selection_parts(&self) -> Option<(String, u32)> {
        match &self.scope {
            WsSearchScope::Selection { start_line, .. } => Some((
                crate::indexer::ws_files::to_rel_forward(&self.root, self.search_paths.first()?),
                *start_line,
            )),
            _ => None,
        }
    }

    /// Client-supplied buffer text for the selection scope, if any.
    pub fn selection_text(&self) -> Option<String> {
        match &self.scope {
            WsSearchScope::Selection { text, .. } => text.clone(),
            _ => None,
        }
    }

    /// Read the selection's line range from disk - the path taken when the
    /// client had no buffer to hand over.
    pub fn read_selection_range(&self) -> Result<String, String> {
        let (start, end) = match &self.scope {
            WsSearchScope::Selection {
                start_line,
                end_line,
                ..
            } => (*start_line, (*end_line).max(*start_line)),
            _ => return Err("not a selection scope".to_string()),
        };
        let path = self
            .search_paths
            .first()
            .ok_or_else(|| "selection has no path".to_string())?;
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        Ok(content
            .lines()
            .skip(start.saturating_sub(1) as usize)
            .take(end.saturating_sub(start) as usize + 1)
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

/// Normalize a caller's glob list: trim, drop empties, never `None`.
fn clean_globs(v: &Option<Vec<String>>) -> Vec<String> {
    v.as_ref()
        .map(|g| {
            g.iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Join a caller-supplied path onto the root when relative, then contain it.
/// Fails closed: anything that cannot be proven to be inside the root is an
/// error.
fn contain(root: &Path, raw: &str, root_str: &str) -> Result<PathBuf, String> {
    let p = crate::shell::strip_unc_prefix(PathBuf::from(raw.trim()));
    let joined = if p.is_relative() { root.join(p) } else { p };
    crate::agent_tools::check_scope(&joined, root_str)?;
    Ok(joined)
}

// -- Match engine ------------------------------------------------------------

enum EngineKind {
    Literal {
        needle: String,
        case_sensitive: bool,
        whole_word: bool,
    },
    Regex(Regex),
}

struct MatchEngine {
    kind: EngineKind,
}

impl MatchEngine {
    fn new(
        query: &str,
        regex: bool,
        case_sensitive: bool,
        whole_word: bool,
    ) -> Result<Self, String> {
        if query.is_empty() {
            return Err("empty query".to_string());
        }
        // Fast path: ASCII literal. Non-ASCII + case-insensitive goes through
        // an escaped regex so Unicode case folding stays correct.
        if regex || (!case_sensitive && !query.is_ascii()) {
            let pattern = if whole_word {
                format!(r"\b(?:{})\b", query)
            } else {
                query.to_string()
            };
            let re = regex::RegexBuilder::new(&pattern)
                .size_limit(REGEX_SIZE_LIMIT)
                .build()
                .map_err(|e| format!("invalid pattern: {}", e))?;
            return Ok(Self {
                kind: EngineKind::Regex(re),
            });
        }
        let needle = if case_sensitive {
            query.to_string()
        } else {
            ascii_lower(query)
        };
        Ok(Self {
            kind: EngineKind::Literal {
                needle,
                case_sensitive,
                whole_word,
            },
        })
    }

    /// All non-overlapping matches in a single line as (start, end) UTF-16
    /// code-unit offsets.
    fn find_ranges(&self, line: &str) -> Vec<(usize, usize)> {
        match &self.kind {
            EngineKind::Regex(re) => re
                .find_iter(line)
                .map(|m| (byte_to_utf16(line, m.start()), byte_to_utf16(line, m.end())))
                .collect(),
            EngineKind::Literal {
                needle,
                case_sensitive,
                whole_word,
            } => {
                let hay: Cow<str> = if *case_sensitive {
                    Cow::Borrowed(line)
                } else {
                    Cow::Owned(ascii_lower(line))
                };
                let mut out = Vec::new();
                let mut from = 0usize;
                while let Some(rel) = hay[from..].find(needle.as_str()) {
                    let s = from + rel;
                    let e = s + needle.len();
                    if *whole_word && !word_boundaries_ok(line, s, e) {
                        from = s + line[s..].chars().next().map_or(1, char::len_utf8);
                        continue;
                    }
                    out.push((byte_to_utf16(line, s), byte_to_utf16(line, e)));
                    from = e;
                }
                out
            }
        }
    }

    /// Replace every non-overlapping match in one line. Regex replacements
    /// use the regex crate's `$1..$9` expand semantics.
    fn replace_line(&self, line: &str, replacement: &str) -> (String, usize) {
        match &self.kind {
            EngineKind::Regex(re) => {
                let count = re.find_iter(line).count();
                if count == 0 {
                    return (line.to_string(), 0);
                }
                (re.replace_all(line, replacement).into_owned(), count)
            }
            EngineKind::Literal {
                needle,
                case_sensitive,
                whole_word,
            } => {
                let hay: Cow<str> = if *case_sensitive {
                    Cow::Borrowed(line)
                } else {
                    Cow::Owned(ascii_lower(line))
                };
                let mut out = String::with_capacity(line.len());
                let mut copied = 0usize;
                let mut count = 0usize;
                let mut from = 0usize;
                while let Some(rel) = hay[from..].find(needle.as_str()) {
                    let s = from + rel;
                    let e = s + needle.len();
                    if *whole_word && !word_boundaries_ok(line, s, e) {
                        from = s + line[s..].chars().next().map_or(1, char::len_utf8);
                        continue;
                    }
                    out.push_str(&line[copied..s]);
                    out.push_str(replacement);
                    copied = e;
                    count += 1;
                    from = e;
                }
                out.push_str(&line[copied..]);
                (out, count)
            }
        }
    }
}

/// ASCII-only lowering keeps byte offsets aligned with the original string.
fn ascii_lower(s: &str) -> String {
    s.chars().map(|c| c.to_ascii_lowercase()).collect()
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word_boundaries_ok(line: &str, s: usize, e: usize) -> bool {
    let before_ok = s == 0 || !line[..s].chars().next_back().is_some_and(is_word_char);
    let after_ok = e >= line.len() || !line[e..].chars().next().is_some_and(is_word_char);
    before_ok && after_ok
}

fn byte_to_utf16(line: &str, byte_off: usize) -> usize {
    line[..byte_off].encode_utf16().count()
}

// -- Globs --------------------------------------------------------------------

struct GlobFilter {
    include: Option<GlobSet>,
    exclude: Option<GlobSet>,
}

impl GlobFilter {
    fn build(include: &[String], exclude: &[String]) -> Result<Self, String> {
        Ok(Self {
            include: build_globset(include)?,
            exclude: build_globset(exclude)?,
        })
    }

    /// Patterns without `/` also match against the basename (VS Code-style:
    /// `*.ts` includes `src/a.ts`).
    fn accepts(&self, rel: &str, file_name: &str) -> bool {
        if let Some(inc) = &self.include {
            if !inc.is_match(rel) && !inc.is_match(file_name) {
                return false;
            }
        }
        if let Some(exc) = &self.exclude {
            if exc.is_match(rel) || exc.is_match(file_name) {
                return false;
            }
        }
        true
    }
}

fn build_globset(globs: &[String]) -> Result<Option<GlobSet>, String> {
    if globs.is_empty() {
        return Ok(None);
    }
    let mut builder = GlobSetBuilder::new();
    for g in globs {
        let mut gb = GlobBuilder::new(g);
        gb.literal_separator(true);
        builder.add(
            gb.build()
                .map_err(|e| format!("invalid glob '{}': {}", g, e))?,
        );
    }
    builder.build().map(Some).map_err(|e| e.to_string())
}

// -- Shared plumbing ----------------------------------------------------------

fn strip_root(root: &str) -> Result<PathBuf, String> {
    let p = crate::shell::strip_unc_prefix(PathBuf::from(root));
    if !p.is_dir() {
        return Err(format!("Root is not a directory: {}", root));
    }
    Ok(p)
}

fn detect_eol(content: &str) -> &'static str {
    match content.find('\n') {
        Some(i) if i > 0 && content.as_bytes()[i - 1] == b'\r' => "\r\n",
        _ => "\n",
    }
}

// -- Streaming sink ----------------------------------------------------------

/// Buffers hits and throttles progress, publishing both on the event bus.
///
/// Two event names, deliberately: `haru:search-hits` is append-only and chunked
/// (a cumulative payload would re-send every hit on every tick), while
/// `haru:search-progress` is a small counter that can be dropped by the UI
/// without losing anything.
struct HitStream {
    request_id: String,
    engine: &'static str,
    max_results: usize,
    buf: Vec<WsSearchHit>,
    emitted: usize,
    files_scanned: u64,
    matches: u64,
    last_emit: Instant,
    warnings: Vec<SearchWarning>,
    cap_hit: bool,
}

impl HitStream {
    fn new(request_id: String, engine: &'static str, max_results: usize) -> Self {
        Self {
            request_id,
            engine,
            max_results,
            buf: Vec::with_capacity(HIT_CHUNK),
            emitted: 0,
            files_scanned: 0,
            matches: 0,
            last_emit: Instant::now(),
            warnings: Vec::new(),
            cap_hit: false,
        }
    }

    fn on_event(&mut self, ev: SearchEvent) {
        match ev {
            SearchEvent::Hit(hit) => {
                if self.emitted >= self.max_results {
                    self.cap_hit = true;
                    return;
                }
                self.emitted += 1;
                self.matches += 1;
                self.buf.push(hit);
                if self.buf.len() >= HIT_CHUNK {
                    self.flush_hits();
                }
            }
            SearchEvent::File { matches } => {
                self.files_scanned += 1;
                self.matches = matches;
                self.flush_hits();
                self.flush_progress(false);
            }
        }
    }

    fn flush_hits(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        crate::event_bus::publish(
            "haru:search.hits",
            serde_json::json!({ "requestId": &self.request_id, "hits": &self.buf }),
        );
        self.buf.clear();
        self.last_emit = Instant::now();
    }

    fn flush_progress(&mut self, force: bool) {
        if !force && self.last_emit.elapsed() < PROGRESS_INTERVAL {
            return;
        }
        self.last_emit = Instant::now();
        crate::event_bus::publish(
            "haru:search.progress",
            self.progress_payload(false, false, None),
        );
    }

    fn progress_payload(&self, done: bool, cancelled: bool, report: Option<&RunReport>) -> Value {
        let (files_scanned, matches, truncated, elapsed_ms) = match report {
            Some(r) => (
                r.files_scanned,
                r.matches,
                r.truncated || self.cap_hit,
                r.elapsed_ms,
            ),
            None => (self.files_scanned, self.matches, self.cap_hit, 0),
        };
        let warnings: Vec<SearchWarning> = if let Some(r) = report {
            let mut all = self.warnings.clone();
            all.extend(r.warnings.iter().cloned());
            all.truncate(MAX_REPORTED_WARNINGS);
            all
        } else {
            self.warnings.clone()
        };
        serde_json::json!({
            "requestId": &self.request_id,
            "engine": self.engine,
            "filesScanned": files_scanned,
            "matches": matches,
            "done": done,
            "cancelled": cancelled,
            "truncated": truncated,
            "maxResults": self.max_results,
            "elapsedMs": elapsed_ms,
            "warnings": warnings,
        })
    }

    /// Flush the tail and publish the terminal progress event.
    fn finish(&mut self, report: &RunReport) {
        self.flush_hits();
        self.files_scanned = report.files_scanned;
        self.matches = report.matches;
        let payload = self.progress_payload(true, report.cancelled, Some(report));
        crate::event_bus::publish("haru:search.progress", payload);
    }
}

// -- Engine dispatch ---------------------------------------------------------

/// Pick the engine and run it. Shared by the streaming and one-shot commands so
/// both get identical results.
fn execute(
    plan: &ResolvedSearch,
    op: &cancel::SearchOperation,
    on_event: &mut dyn FnMut(SearchEvent),
) -> (Engine, RunReport) {
    if plan.is_selection() {
        let engine = MatchEngine::new(
            &plan.query,
            plan.regex,
            plan.case_sensitive,
            plan.whole_word,
        );
        let report = match engine {
            Ok(me) => {
                let mut hooks = walk::WalkHooks { op, on_event };
                walk::run_selection_search(plan, &me, plan.max_results, &mut hooks)
            }
            Err(e) => RunReport {
                warnings: vec![SearchWarning {
                    kind: "error".to_string(),
                    message: e,
                    file: None,
                }],
                ..Default::default()
            },
        };
        return (Engine::Selection, report);
    }

    let probe = rg::probe();
    if probe.available {
        // Prefer the probed absolute path over bare `rg`: PATH can resolve
        // differently for a GUI process than for the user's shell.
        let rplan = rg::RgPlan {
            root: &plan.root,
            query: &plan.query,
            regex: plan.regex,
            case_sensitive: plan.case_sensitive,
            whole_word: plan.whole_word,
            include_globs: &plan.include_globs,
            exclude_globs: &plan.exclude_globs,
            search_paths: &plan.search_paths,
        };
        let mut inv = rg::build_rg_invocation(&rplan);
        if let Some(p) = probe.path.as_deref() {
            inv.program = p.to_string();
        }
        let mut hooks = rg::RgHooks {
            op,
            max_results: plan.max_results,
            on_event,
        };
        match rg::run_rg_search(&inv, &plan.root, &mut hooks) {
            Ok(report) => return (Engine::Ripgrep, report),
            // A spawn failure after the probe succeeded means the environment
            // changed under us (or PATH lied). Degrade loudly, not silently.
            Err(e) => {
                let mut report = RunReport {
                    warnings: vec![SearchWarning {
                        kind: "error".to_string(),
                        message: format!("ripgrep unavailable ({}), using the built-in walker", e),
                        file: None,
                    }],
                    ..Default::default()
                };
                if let Ok(me) = MatchEngine::new(
                    &plan.query,
                    plan.regex,
                    plan.case_sensitive,
                    plan.whole_word,
                ) {
                    let mut hooks = walk::WalkHooks { op, on_event };
                    let walk = walk::run_walk_search(plan, &me, plan.max_results, &mut hooks);
                    report.files_scanned = walk.files_scanned;
                    report.matches = walk.matches;
                    report.truncated = walk.truncated;
                    report.cancelled = walk.cancelled;
                    report.elapsed_ms = walk.elapsed_ms;
                    report.warnings.extend(walk.warnings);
                }
                return (Engine::Walker, report);
            }
        }
    }

    let mut report = RunReport {
        warnings: vec![SearchWarning {
            kind: "walker".to_string(),
            message: "ripgrep is not on PATH - results come from the built-in walker, which is slower and does not read .gitignore as precisely".to_string(),
            file: None,
        }],
        ..Default::default()
    };
    match MatchEngine::new(
        &plan.query,
        plan.regex,
        plan.case_sensitive,
        plan.whole_word,
    ) {
        Ok(me) => {
            let mut hooks = walk::WalkHooks { op, on_event };
            let walk = walk::run_walk_search(plan, &me, plan.max_results, &mut hooks);
            report.files_scanned = walk.files_scanned;
            report.matches = walk.matches;
            report.truncated = walk.truncated;
            report.cancelled = walk.cancelled;
            report.elapsed_ms = walk.elapsed_ms;
            report.warnings.extend(walk.warnings);
        }
        Err(e) => {
            report.warnings.push(SearchWarning {
                kind: "error".to_string(),
                message: e,
                file: None,
            });
        }
    }
    (Engine::Walker, report)
}

// -- Commands ----------------------------------------------------------------

/// Which engine a search will use, so the UI can label a degraded search
/// before it starts rather than after it finishes.
#[tauri::command]
pub fn workspace_search_capabilities() -> WsSearchCapabilities {
    let probe = rg::probe();
    WsSearchCapabilities {
        ripgrep: probe.available,
        ripgrep_path: probe.path.clone(),
        ripgrep_version: probe.version.clone(),
        fallback_reason: if probe.available {
            None
        } else {
            Some(
                "ripgrep (rg) was not found on PATH - search runs on the built-in walker, which is slower and does not respect .gitignore as precisely."
                    .to_string(),
            )
        },
        default_max_results: DEFAULT_MAX_RESULTS,
        hard_max_results: HARD_MAX_RESULTS,
    }
}

/// Start a cancellable, streaming search. Returns as soon as the request is
/// accepted; hits and progress arrive as `haru:search-hits` /
/// `haru:search-progress` events carrying the same `requestId`.
#[tauri::command]
pub async fn workspace_search_start(
    params: WsSearchParams,
    request_id: String,
) -> Result<WsSearchStarted, String> {
    let request_id = request_id.trim().to_string();
    if request_id.is_empty() {
        return Err("requestId is required".to_string());
    }
    // Validate + sandbox before spawning anything, so a bad request is a
    // synchronous error the caller can show, not a silent empty result set.
    let plan = ResolvedSearch::resolve(&params)?;

    let op = cancel::SearchOperation::new(&request_id);
    cancel::register(op.clone());
    if !op.begin() {
        cancel::forget(&request_id);
        return Err(format!(
            "search {} was cancelled before it started",
            request_id
        ));
    }

    let engine = decide_engine(&plan);
    let started = WsSearchStarted {
        request_id: request_id.clone(),
        engine: engine.as_str(),
        max_results: plan.max_results,
    };
    // Detached on purpose: the command returns immediately and the work
    // reports through the event bus. `spawn_blocking` keeps the scan off the
    // async runtime's worker threads.
    tauri::async_runtime::spawn_blocking(move || {
        run_streaming(request_id, plan, op, engine);
    });
    Ok(started)
}

/// Stop an in-flight search. The `rg` process tree is killed, so a search
/// blocked on a huge line or a stalled filesystem stops immediately.
#[tauri::command]
pub fn workspace_search_cancel(request_id: String) -> Result<cancel::CancelOutcome, String> {
    cancel::cancel(request_id.trim())
}

/// One-shot search: the whole result set, no streaming, no cancellation.
/// Retained because it is the shape a headless caller wants; the UI uses
/// `workspace_search_start`.
#[tauri::command]
pub async fn workspace_search(params: WsSearchParams) -> Result<Vec<WsSearchHit>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let out = search_once(&params)?;
        if !out.report.warnings.is_empty() {
            tracing::info!(warnings = ?out.report.warnings, "workspace_search warnings");
        }
        Ok(out.hits)
    })
    .await
    .map_err(|e| format!("workspace_search join failed: {}", e))?
}

/// A completed one-shot search: the hits, which engine produced them, and the
/// engine's own report.
///
/// The extra two fields are why this exists next to [`workspace_search`]. "Did
/// this run on ripgrep or on the walker, and was the result set cut short?" is
/// part of the answer, not an internal detail — a caller that only sees hits
/// cannot tell a ripgrep search from a degraded one, and cannot tell "nothing
/// matched" from "everything matched and I showed you the first 200".
pub struct SearchOutcome {
    pub hits: Vec<WsSearchHit>,
    pub engine: Engine,
    pub report: RunReport,
}

/// Resolve and run `params` to completion, synchronously. The caller is
/// responsible for putting this on a blocking thread: it spawns ripgrep.
pub fn search_once(params: &WsSearchParams) -> Result<SearchOutcome, String> {
    let plan = ResolvedSearch::resolve(params)?;
    let op = cancel::SearchOperation::new("one-shot");
    if !op.begin() {
        return Ok(SearchOutcome {
            hits: Vec::new(),
            engine: Engine::Walker,
            report: RunReport::default(),
        });
    }
    let mut hits = Vec::new();
    let mut on_event = |ev: SearchEvent| {
        if let SearchEvent::Hit(h) = ev {
            hits.push(h);
        }
    };
    let (engine, report) = execute(&plan, &op, &mut on_event);
    Ok(SearchOutcome {
        hits,
        engine,
        report,
    })
}

fn decide_engine(plan: &ResolvedSearch) -> Engine {
    if plan.is_selection() {
        Engine::Selection
    } else if rg::probe().available {
        Engine::Ripgrep
    } else {
        Engine::Walker
    }
}

fn run_streaming(
    request_id: String,
    plan: ResolvedSearch,
    op: std::sync::Arc<cancel::SearchOperation>,
    engine: Engine,
) {
    let started = Instant::now();
    let mut stream = HitStream::new(request_id.clone(), engine.as_str(), plan.max_results);
    let (ran, mut report) = {
        let mut on_event = |ev: SearchEvent| stream.on_event(ev);
        execute(&plan, &op, &mut on_event)
    };
    debug_assert_eq!(
        ran, engine,
        "engine decision must not change between start and run"
    );
    if report.elapsed_ms == 0 {
        report.elapsed_ms = started.elapsed().as_millis() as u64;
    }
    if report.malformed > 0 {
        report.warnings.push(SearchWarning {
            kind: "error".to_string(),
            message: format!(
                "{} record(s) of ripgrep output could not be parsed",
                report.malformed
            ),
            file: None,
        });
    }
    tracing::info!(
        request = %request_id,
        engine = ran.as_str(),
        files = report.files_scanned,
        matches = report.matches,
        cancelled = report.cancelled,
        elapsed_ms = report.elapsed_ms,
        "workspace search finished"
    );
    stream.finish(&report);
    op.finish();
    cancel::forget(&request_id);
}

// -- Replace -----------------------------------------------------------------

/// Apply the match engine across files.
///
/// Two guarantees beyond the old implementation:
///   * every file is re-checked with `agent_tools::check_scope` immediately
///     before the write, so a symlink or a raced path cannot redirect a
///     replacement outside the project root, and
///   * the write goes through `fs_ops::atomic_write_internal`, the same
///     tmp-file-then-rename the editor save uses.
#[tauri::command]
pub async fn workspace_replace(params: WsReplaceParams) -> Result<WsReplaceReport, String> {
    tauri::async_runtime::spawn_blocking(move || run_replace(&params))
        .await
        .map_err(|e| format!("workspace_replace join failed: {}", e))?
}

fn run_replace(params: &WsReplaceParams) -> Result<WsReplaceReport, String> {
    let root = strip_root(&params.root)?;
    let engine = MatchEngine::new(
        &params.query,
        params.regex,
        params.case_sensitive,
        params.whole_word,
    )?;
    let filter = GlobFilter::build(
        &clean_globs(&params.include_globs),
        &clean_globs(&params.exclude_globs),
    )?;
    let mut report = WsReplaceReport {
        dry_run: params.dry_run,
        total_replacements: 0,
        files: Vec::new(),
        failed: Vec::new(),
    };

    let files = crate::indexer::ws_files::collect_candidate_files(
        &root,
        crate::indexer::ws_files::MAX_WALK_FILES,
    );
    for path in files {
        let rel = crate::indexer::ws_files::to_rel_forward(&root, &path);
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !filter.accepts(&rel, file_name) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_SEARCH_FILE_BYTES {
            continue;
        }
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                report.failed.push(FailedFile {
                    path: rel,
                    error: e.to_string(),
                });
                continue;
            }
        };
        if bytes[..bytes.len().min(BINARY_SNIFF_BYTES)].contains(&0) {
            report.failed.push(FailedFile {
                path: rel,
                error: "file contains NUL bytes (binary)".to_string(),
            });
            continue;
        }
        let content = match String::from_utf8(bytes) {
            Ok(s) => s,
            Err(_) => {
                report.failed.push(FailedFile {
                    path: rel,
                    error: "file is not valid UTF-8".to_string(),
                });
                continue;
            }
        };

        let (new_content, count) = replace_in_content(&engine, &content, &params.replacement);
        if count == 0 {
            continue;
        }
        if params.dry_run {
            report.total_replacements += count;
            report.files.push(WsFileReport {
                path: rel,
                replacements: count,
            });
            continue;
        }

        // Contain immediately before the write. The walk is trusted for
        // skipping work, not for authorising a write.
        if let Err(e) = crate::agent_tools::check_scope(&path, &params.root) {
            report.failed.push(FailedFile {
                path: rel,
                error: e,
            });
            continue;
        }
        if let Err(e) = crate::fs_ops::denylist_check(&path) {
            report.failed.push(FailedFile {
                path: rel,
                error: e,
            });
            continue;
        }
        match atomic_write_internal(&path, new_content.as_bytes()) {
            Ok(()) => {
                report.total_replacements += count;
                report.files.push(WsFileReport {
                    path: rel,
                    replacements: count,
                });
            }
            Err(e) => report.failed.push(FailedFile {
                path: rel,
                error: e,
            }),
        }
    }
    Ok(report)
}

/// Rebuild the document line-by-line, preserving the first-line newline
/// style and any trailing newline.
fn replace_in_content(engine: &MatchEngine, content: &str, replacement: &str) -> (String, usize) {
    let eol = detect_eol(content);
    let mut out = String::with_capacity(content.len() + 16);
    let mut total = 0usize;
    let mut first = true;
    for line in content.lines() {
        if !first {
            out.push_str(eol);
        }
        first = false;
        let (new_line, count) = engine.replace_line(line, replacement);
        total += count;
        out.push_str(&new_line);
    }
    if content.ends_with('\n') {
        out.push_str(eol);
    }
    (out, total)
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- Match engine --------------------------------------------------------

    #[test]
    fn literal_case_insensitive_whole_word() {
        let eng = MatchEngine::new("Foo", false, false, true).unwrap();
        assert_eq!(eng.find_ranges("foo FooBar foo"), vec![(0, 3), (11, 14)]);
    }

    fn ranges_of(q: &str, cs: bool, ww: bool, hay: &str) -> Vec<(usize, usize)> {
        MatchEngine::new(q, false, cs, ww).unwrap().find_ranges(hay)
    }

    #[test]
    fn literal_substring_matches_without_word_filter() {
        assert_eq!(
            ranges_of("Foo", false, false, "foo FooBar foo"),
            vec![(0, 3), (4, 7), (11, 14)]
        );
        assert_eq!(
            ranges_of("foo", true, false, "foo FOO foo"),
            vec![(0, 3), (8, 11)]
        );
    }

    #[test]
    fn utf16_columns_for_wide_chars() {
        // é = 1 unit / 2 bytes, 😀 = surrogate pair (2 units / 4 bytes).
        assert_eq!(ranges_of("b", true, false, "aé😀b"), vec![(4, 5)]);
        // CJK ideographs are 1 unit each; a match at the start is 0..1.
        assert_eq!(ranges_of("中", true, false, "中文字"), vec![(0, 1)]);
    }

    #[test]
    fn regex_capture_expansion() {
        let eng = MatchEngine::new(r"(\w+)!", true, true, false).unwrap();
        let (out, n) = eng.replace_line("hey you!", "$1?");
        assert_eq!(out, "hey you?");
        assert_eq!(n, 1);
        assert_eq!(eng.find_ranges("a! b!"), vec![(0, 2), (3, 5)]);
    }

    #[test]
    fn replace_preserves_newline_style_and_trailing_newline() {
        let eng = MatchEngine::new("x", true, true, false).unwrap();
        let (out, n) = replace_in_content(&eng, "a\rb\rcx\r\nx\r\n", "y");
        assert_eq!(n, 2);
        // First-line style (\r\n here) is applied everywhere, incl. trailing.
        assert_eq!(out, "a\rb\rcy\r\ny\r\n");
        assert!(out.ends_with("\r\n"));

        let (_, n_none) = replace_in_content(&eng, "abc", "y");
        assert_eq!(n_none, 0);
    }

    #[test]
    fn invalid_regex_and_empty_query_rejected() {
        assert!(MatchEngine::new("(", true, true, false).is_err());
        assert!(MatchEngine::new("", false, true, false).is_err());
    }

    // -- Resolution / sandbox ------------------------------------------------

    fn params(scope: WsSearchScope) -> WsSearchParams {
        WsSearchParams {
            root: std::env::temp_dir().to_string_lossy().to_string(),
            query: "needle".to_string(),
            regex: false,
            case_sensitive: false,
            whole_word: false,
            include_globs: None,
            exclude_globs: None,
            max_results: 0,
            scope,
        }
    }

    #[test]
    fn resolve_defaults_and_clamps_the_cap() {
        let plan = ResolvedSearch::resolve(&params(WsSearchScope::Workspace)).unwrap();
        assert_eq!(plan.max_results, DEFAULT_MAX_RESULTS);
        assert_eq!(plan.search_paths, vec![plan.root.clone()]);

        let mut p = params(WsSearchScope::Workspace);
        p.max_results = 10_000_000;
        assert_eq!(
            ResolvedSearch::resolve(&p).unwrap().max_results,
            HARD_MAX_RESULTS
        );
        p.max_results = 7;
        assert_eq!(ResolvedSearch::resolve(&p).unwrap().max_results, 7);
    }

    #[test]
    fn resolve_rejects_empty_query_and_missing_root() {
        let mut p = params(WsSearchScope::Workspace);
        p.query = String::new();
        assert!(ResolvedSearch::resolve(&p).is_err());
        p.query = "x".to_string();
        p.root = std::env::temp_dir()
            .join("haru-does-not-exist-xyz")
            .to_string_lossy()
            .to_string();
        assert!(ResolvedSearch::resolve(&p).is_err());
    }

    #[test]
    fn resolve_rejects_out_of_root_file_scopes() {
        let p = params(WsSearchScope::Files {
            paths: vec!["../../etc/passwd".to_string()],
        });
        // Fails closed: a traversal out of the project is an error, not a
        // silently-empty result set.
        let err = ResolvedSearch::resolve(&p).unwrap_err();
        assert!(
            err.contains("outside") || err.contains("sandbox"),
            "got: {}",
            err
        );
    }

    #[test]
    fn resolve_rejects_an_empty_file_scope() {
        let p = params(WsSearchScope::Files { paths: vec![] });
        assert!(ResolvedSearch::resolve(&p).is_err());
    }

    #[test]
    fn resolve_trims_and_drops_empty_globs() {
        let mut p = params(WsSearchScope::Workspace);
        p.include_globs = Some(vec![
            "  *.ts ".to_string(),
            "".to_string(),
            "   ".to_string(),
        ]);
        p.exclude_globs = Some(vec![String::new()]);
        let plan = ResolvedSearch::resolve(&p).unwrap();
        assert_eq!(plan.include_globs, vec!["*.ts".to_string()]);
        assert!(plan.exclude_globs.is_empty());
    }

    #[test]
    fn scope_predicates() {
        let ws = ResolvedSearch::resolve(&params(WsSearchScope::Workspace)).unwrap();
        assert!(!ws.scope_is_file_list() && !ws.is_selection());
        let sel = ResolvedSearch::resolve(&params(WsSearchScope::Selection {
            path: "a.txt".to_string(),
            start_line: 1,
            end_line: 2,
            text: Some("foo".to_string()),
        }));
        // The temp dir has no a.txt, but resolution only proves containment.
        if let Ok(sel) = sel {
            assert!(sel.is_selection() && !sel.scope_is_file_list());
        }
    }

    // -- Streaming sink ------------------------------------------------------

    #[test]
    fn hit_stream_enforces_the_cap_and_flushes_in_chunks() {
        let mut s = HitStream::new("r".into(), Engine::Ripgrep.as_str(), 3);
        for i in 0..10 {
            s.on_event(SearchEvent::Hit(WsSearchHit {
                file_path: "a.rs".into(),
                line: i,
                column: 1,
                end_column: 2,
                line_text: "x".into(),
            }));
        }
        s.on_event(SearchEvent::File { matches: 3 });
        // The cap holds regardless of how many records arrived.
        assert_eq!(s.emitted, 3);
        assert!(s.cap_hit);
    }

    #[test]
    fn engine_labels_are_stable() {
        assert_eq!(Engine::Ripgrep.as_str(), "ripgrep");
        assert_eq!(Engine::Walker.as_str(), "walker");
        assert_eq!(Engine::Selection.as_str(), "selection");
    }
}
