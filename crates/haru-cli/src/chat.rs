//! The interactive agent window.
//!
//! Sequential by design: a prompt starts one run, its events stream into the
//! terminal, and the next prompt is a follow-up in the same thread. Ctrl+C
//! during a run aborts that run (the backend owns that signal); at the idle
//! prompt the first Ctrl+C clears the line and a second consecutive one
//! exits — see [`CtrlCState`].
//!
//! Rendering goes through [`Printer`], which writes to a generic sink so
//! tests can capture frames: streamed text is markdown-rendered line by
//! line, coalesced to ~60 fps frames, and written append-only. The only
//! in-place element is one quiet status line (`model · project · state ·
//! elapsed`) shown while a run is active on a colour TTY.

use std::io::Write;
use std::time::{Duration, Instant};

use haru_config::GlobalConfig;
use rustyline::completion::{Completer, Pair};
use rustyline::config::Config;
use rustyline::error::ReadlineError;
use rustyline::highlight::Highlighter;
use rustyline::hint::Hinter;
use rustyline::history::{DefaultHistory, History, SearchDirection};
use rustyline::validate::{ValidationContext, ValidationResult, Validator};
use rustyline::{Context, Editor};
use uuid::Uuid;

use crate::client::{Backend, CliEvent, RunRequest, StreamEvent};
use crate::ui::{self, LiveStatus, MarkdownStream, Palette, RunState, Scrollback};

pub struct ChatOptions {
    pub dir: String,
    pub prompt: Option<String>,
    pub thread: Option<String>,
    pub kind: Option<String>,
    pub apply: bool,
    pub model: Option<String>,
    pub provider: Option<String>,
}

// ------------------------------------------------------------ slash words

/// Single source for slash commands: completion, hints, and /help.
pub const SLASH_COMMANDS: &[(&str, &str)] = &[
    ("/help", "this list"),
    ("/new", "start a new thread"),
    ("/dir", "<path> change the project (Tab completes paths)"),
    ("/model", "<id> pin a model for this session and config"),
    ("/provider", "<id> connect a provider"),
    (
        "/login",
        "[dashboard-url] sign in to your Aleph account (web link)",
    ),
    ("/status", "backend, project, thread, last error"),
    ("/search", "<text> search prompt history"),
    ("/telemetry", "local behaviour summary"),
    ("/update", "check for a CLI update"),
    ("/clear", "clear the screen"),
    ("/exit", "quit"),
];

/// Commands whose name starts with `prefix` (order preserved).
pub fn slash_candidates(prefix: &str) -> Vec<(&'static str, &'static str)> {
    SLASH_COMMANDS
        .iter()
        .copied()
        .filter(|(name, _)| name.starts_with(prefix))
        .collect()
}

/// Ghost-text hint for a partially typed slash command at end of line:
/// the remaining suffix of the first match, e.g. "/he" -> "lp".
pub fn slash_hint(line: &str, pos: usize) -> Option<String> {
    if pos != line.len() || !line.starts_with('/') || line.contains(' ') || line.len() < 2 {
        return None;
    }
    let (name, _) = slash_candidates(line).into_iter().next()?;
    name.strip_prefix(line).map(str::to_string)
}

/// Newest history entry starting with `prefix` (entries chronological).
pub fn newest_history_match<'a>(entries: &'a [String], prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() {
        return None;
    }
    entries
        .iter()
        .rev()
        .find(|e| e.starts_with(prefix) && e.as_str() != prefix)
        .map(String::as_str)
}

/// Substring search over history, newest first by default. Returns
/// (index, entry) pairs.
pub fn search_history(
    entries: &[String],
    needle: &str,
    newest_first: bool,
) -> Vec<(usize, String)> {
    let mut hits: Vec<(usize, String)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| needle.is_empty() || e.contains(needle))
        .map(|(i, e)| (i, e.clone()))
        .collect();
    if newest_first {
        hits.reverse();
    }
    hits
}

/// Path candidates for a typed path prefix (names only, no separators in
/// the candidate beyond the typed directory part).
pub fn path_candidates(prefix: &str) -> Vec<String> {
    let (dir_part, base) = match prefix.rfind(['/', '\\']) {
        Some(idx) => (&prefix[..=idx], &prefix[idx + 1..]),
        None => ("", prefix),
    };
    let read_dir = if dir_part.is_empty() {
        std::path::PathBuf::from(".")
    } else {
        std::path::PathBuf::from(dir_part)
    };
    let Ok(entries) = std::fs::read_dir(&read_dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(base) && !name.contains(' ') {
                let suffix = if e.path().is_dir() { "/" } else { "" };
                Some(format!("{dir_part}{name}{suffix}"))
            } else {
                None
            }
        })
        .collect();
    out.sort();
    out
}

// ---------------------------------------------------------------- input

/// Is this input incomplete (Enter should continue editing instead of
/// submitting)? True for a trailing continuation backslash or an odd
/// number of ``` fence markers.
pub fn input_incomplete(input: &str) -> bool {
    let trailing_backslashes = input.chars().rev().take_while(|c| *c == '\\').count();
    if trailing_backslashes % 2 == 1 {
        return true;
    }
    input.matches("```").count() % 2 == 1
}

/// Make a readline result safe to send as a prompt: strip terminal
/// escapes and control characters (including any leaked bracketed-paste
/// markers), keep tabs and interior newlines, drop a leading BOM.
pub fn sanitize_input(line: &str) -> String {
    let clean = ui::sanitize_terminal(line);
    clean.trim_start_matches('\u{FEFF}').to_string()
}

/// Idle-prompt Ctrl+C semantics: first press clears the line (rustyline
/// already discarded the buffer) and hints; a second consecutive press
/// with no successful input between exits. Any submitted line resets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleCtrlC {
    Hint,
    Exit,
}

#[derive(Debug, Default)]
pub struct CtrlCState {
    hinted: bool,
}

impl CtrlCState {
    pub fn on_interrupted(&mut self) -> IdleCtrlC {
        if self.hinted {
            IdleCtrlC::Exit
        } else {
            self.hinted = true;
            IdleCtrlC::Hint
        }
    }
    pub fn on_line(&mut self) {
        self.hinted = false;
    }
}

/// rustyline helper: slash completion (+ /dir path completion), ghost
/// hints from commands and history, multiline validation.
#[derive(Clone, Copy)]
struct SlashHelper;

impl Completer for SlashHelper {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _ctx: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<Pair>)> {
        let upto = &line[..pos.min(line.len())];
        // "/dir <path>" completes filesystem paths.
        if let Some(rest) = upto.strip_prefix("/dir ") {
            if !rest.contains(' ') {
                let typed_start = upto.len() - rest.len();
                let candidates = path_candidates(rest)
                    .into_iter()
                    .map(|p| Pair {
                        display: p.clone(),
                        replacement: p,
                    })
                    .collect();
                return Ok((typed_start, candidates));
            }
            return Ok((pos, Vec::new()));
        }
        if upto.starts_with('/') && !upto.contains(' ') {
            let candidates = slash_candidates(upto)
                .into_iter()
                .map(|(name, desc)| Pair {
                    display: format!("{name} · {desc}"),
                    replacement: name.to_string(),
                })
                .collect();
            return Ok((0, candidates));
        }
        Ok((pos, Vec::new()))
    }
}

impl Hinter for SlashHelper {
    type Hint = String;

    fn hint(&self, line: &str, pos: usize, ctx: &Context<'_>) -> Option<String> {
        if pos != line.len() {
            return None;
        }
        if let Some(suffix) = slash_hint(line, pos) {
            return Some(suffix);
        }
        if line.is_empty() || line.starts_with('/') {
            return None;
        }
        // Newest history entry with this prefix, as ghost text.
        let history = ctx.history();
        let start = history.len().saturating_sub(1);
        let found = history
            .starts_with(line, start, SearchDirection::Reverse)
            .ok()??;
        found.entry.strip_prefix(line).map(str::to_string)
    }
}

impl Highlighter for SlashHelper {}

impl rustyline::Helper for SlashHelper {}

impl Validator for SlashHelper {
    fn validate(&self, ctx: &mut ValidationContext) -> rustyline::Result<ValidationResult> {
        if input_incomplete(ctx.input()) {
            Ok(ValidationResult::Incomplete)
        } else {
            Ok(ValidationResult::Valid(None))
        }
    }
}

// --------------------------------------------------------------- printer

/// How long a partial line may stay unshown before it is flushed as
/// plain text (fast-completing lines keep full markdown styling).
const PARTIAL_DELAY: Duration = Duration::from_millis(120);
const WIDTH_REFRESH: Duration = Duration::from_secs(1);

struct Printer<W: Write> {
    sink: W,
    palette: Palette,
    coalescer: ui::FrameCoalescer,
    status: LiveStatus,
    md: MarkdownStream,
    #[allow(dead_code)]
    scrollback: Scrollback,
    model: String,
    project: String,
    width: usize,
    width_checked: Instant,
    started: Instant,
    state: RunState,
    running: bool,
    tick: u64,
    partial_since: Option<Instant>,
    text_open: bool,
    any_text: bool,
    turns: u64,
    tokens: u64,
    tool_calls: u64,
    tool_events: u64,
    summary: String,
}

impl<W: Write> Printer<W> {
    fn new(sink: W, palette: Palette, width: usize, model: String, project: String) -> Self {
        Self {
            sink,
            palette,
            coalescer: ui::FrameCoalescer::frame(),
            status: LiveStatus::new(palette),
            md: MarkdownStream::new(palette, width),
            scrollback: Scrollback::with_default_cap(),
            model,
            project,
            width: width.max(8),
            width_checked: Instant::now(),
            started: Instant::now(),
            state: RunState::Idle,
            running: false,
            tick: 0,
            partial_since: None,
            text_open: false,
            any_text: false,
            turns: 0,
            tokens: 0,
            tool_calls: 0,
            tool_events: 0,
            summary: String::new(),
        }
    }

    /// Re-read the terminal width at most once a second (resize handling):
    /// wrapping state and the live status line both follow it.
    fn refresh_width(&mut self) {
        if self.width_checked.elapsed() >= WIDTH_REFRESH {
            self.width_checked = Instant::now();
            let w = ui::width();
            if w != self.width {
                self.width = w.max(8);
                self.md.set_width(self.width);
            }
        }
    }

    fn status_text(&mut self) -> String {
        self.refresh_width();
        self.tick = self.tick.wrapping_add(1);
        ui::status_line(
            &self.model,
            &self.project,
            &self.state,
            self.started.elapsed(),
            self.tick,
            self.width,
            self.palette,
        )
    }

    /// Show the status line (colour TTY only; a no-op in plain mode).
    fn begin(&mut self) {
        self.running = true;
        self.state = RunState::Running;
        let line = self.status_text();
        let bytes = self.status.show(&line);
        let _ = ui::write_frame(&mut self.sink, &bytes);
    }

    /// Stop showing the status line for good (finished/error/stopped).
    fn end_status(&mut self) {
        self.running = false;
        let bytes = self.status.suspend();
        let _ = ui::write_frame(&mut self.sink, &bytes);
    }

    /// Flush one coalesced frame: suspend the status line, write the
    /// pending payload, then re-show the status below it if the payload
    /// ended at a fresh line. Unchanged status costs zero extra bytes
    /// beyond the suspend/re-show pair around the payload.
    fn flush_pending(&mut self, force: bool) {
        let now = Instant::now();
        let payload = match force {
            true => self.coalescer.force_flush(now),
            false => self.coalescer.flush_if_due(now),
        };
        let Some(payload) = payload else { return };
        let mut bytes = String::with_capacity(payload.len() + 64);
        bytes.push_str(&self.status.suspend());
        let ended_newline = payload.ends_with('\n');
        bytes.push_str(&payload);
        if self.running && ended_newline {
            let line = self.status_text();
            bytes.push_str(&self.status.show(&line));
        }
        let _ = ui::write_frame(&mut self.sink, &bytes);
    }

    fn append_pending(&mut self, text: &str) {
        self.coalescer.push(text, Instant::now());
    }

    /// Append rendered lines to the frame buffer (and the scrollback
    /// mirror), each terminated with \n.
    fn append_lines(&mut self, lines: &[String]) {
        for line in lines {
            self.scrollback.push(line.clone());
            self.append_pending(line);
            self.append_pending("\n");
        }
    }

    /// Append a quiet note line, wrapped to the current width so card side
    /// notes fit narrow terminals too.
    fn append_note(&mut self, message: &str) {
        let lines = ui::wrap_line(&ui::note_line(message, self.palette), self.width);
        self.append_lines(&lines);
    }

    fn maybe_emit_partial(&mut self, force: bool) {
        if !self.md.has_partial() {
            self.partial_since = None;
            return;
        }
        let now = Instant::now();
        let since = *self.partial_since.get_or_insert(now);
        let aged = now.duration_since(since) >= PARTIAL_DELAY;
        let pressure = self.coalescer.pending_len() >= 1024;
        if force || aged || pressure {
            if let Some(partial) = self.md.take_partial() {
                self.append_pending(&partial);
            }
        }
    }

    fn close_text(&mut self) {
        if self.text_open || self.md.has_partial() {
            let lines = self.md.finish();
            self.append_lines(&lines);
            self.partial_since = None;
            self.text_open = false;
        }
        self.flush_pending(true);
    }

    /// Flush everything and take the status line down. Idempotent.
    fn finish_all(&mut self) {
        let lines = self.md.finish();
        self.append_lines(&lines);
        self.partial_since = None;
        self.text_open = false;
        self.flush_pending(true);
        self.end_status();
    }

    /// Render a summary through the same markdown pipeline (used when
    /// the run produced no streamed text).
    fn print_summary_text(&mut self, text: &str) {
        let lines = self.md.push_chunk(text);
        self.append_lines(&lines);
        let rest = self.md.finish();
        self.append_lines(&rest);
        self.flush_pending(true);
    }

    fn event(&mut self, event: StreamEvent) -> bool {
        match event {
            StreamEvent::Text(text) => {
                if text.is_empty() {
                    return true;
                }
                self.text_open = true;
                self.any_text = true;
                let lines = self.md.push_chunk(&text);
                if self.md.has_partial() && self.partial_since.is_none() {
                    self.partial_since = Some(Instant::now());
                }
                self.append_lines(&lines);
                self.maybe_emit_partial(false);
                self.flush_pending(false);
            }
            StreamEvent::ToolStart { name, hint } => {
                self.close_text();
                self.state = RunState::Tool(name.clone());
                let line = ui::tool_line(&one_line(&name), &one_line(&hint), None, self.palette);
                self.append_pending(&line);
                self.append_pending("\n");
                self.flush_pending(true);
            }
            StreamEvent::ToolEnd { name, ok, error } => {
                self.close_text();
                self.state = RunState::Running;
                self.tool_events += 1;
                let line = ui::tool_line(&one_line(&name), "", Some(ok), self.palette);
                self.append_pending(&line);
                self.append_pending("\n");
                if let Some(error) = error {
                    let detail = format!("    {}", self.palette.dim(one_line(&error)));
                    self.append_pending(&detail);
                    self.append_pending("\n");
                }
                self.flush_pending(true);
            }
            StreamEvent::Verification { ok, detail } => {
                self.close_text();
                let line = ui::verify_line(ok, &one_line(&detail), self.palette);
                self.append_pending(&line);
                self.append_pending("\n");
                self.flush_pending(true);
            }
            StreamEvent::Step { tokens, tool_calls } => {
                self.turns += 1;
                self.tokens = self.tokens.max(tokens);
                self.tool_calls = self.tool_calls.max(tool_calls);
            }
            StreamEvent::Ledger(progress) => {
                self.close_text();
                let line = ui::note_line(&progress.line(), self.palette);
                self.append_pending(&line);
                self.append_pending("\n");
                self.flush_pending(true);
            }
            StreamEvent::Retry { attempt, delay_ms } => {
                self.close_text();
                self.state = RunState::Waiting;
                let line = ui::note_line(
                    &format!(
                        "stream dropped · retrying in {:.1}s (attempt {attempt})",
                        delay_ms as f64 / 1000.0
                    ),
                    self.palette,
                );
                self.append_pending(&line);
                self.append_pending("\n");
                self.flush_pending(true);
            }
            StreamEvent::Finish { summary } => {
                self.close_text();
                self.summary = summary;
                self.state = RunState::Done;
            }
            StreamEvent::Error(message) => {
                self.close_text();
                self.end_status();
                if message == "stopped" {
                    self.append_pending(&ui::stopped_line(self.palette));
                } else {
                    self.append_pending(&ui::error_line(&one_line(&message), self.palette));
                }
                self.append_pending("\n");
                self.flush_pending(true);
                self.state = RunState::Stopped;
            }
            StreamEvent::Notice(message) => {
                self.close_text();
                let line = ui::note_line(&one_line(&message), self.palette);
                self.append_pending(&line);
                self.append_pending("\n");
                self.flush_pending(true);
            }
        }
        true
    }

    /// Typed event from [`Backend::run_rich`]: plan and tool-approval events
    /// render as the same cards the one-shot renderer prints, while every
    /// other variant goes through the flat stream printer above. With the
    /// palette off the cards degrade to plain box-drawing text (no escapes).
    fn cli_event(&mut self, event: CliEvent) -> bool {
        match event {
            CliEvent::Stream(event) => {
                self.event(event);
            }
            CliEvent::Finish(summary) => {
                self.event(StreamEvent::Finish { summary });
            }
            CliEvent::Failed(message) => {
                self.event(StreamEvent::Error(message));
            }
            CliEvent::Plan { goal, steps, .. } => {
                self.close_text();
                self.refresh_width();
                let head = ui::wrap_line(
                    &self.palette.bold(format!("plan · {}", one_line(&goal))),
                    self.width,
                );
                self.append_lines(&head);
                let steps: Vec<String> = steps.iter().map(|step| one_line(step)).collect();
                let card = ui::plan_card(&steps, self.width, self.palette);
                self.append_lines(&card);
                self.flush_pending(true);
            }
            CliEvent::ToolApproval { sentence, .. } => {
                self.close_text();
                self.refresh_width();
                let card = ui::approval_card(
                    "tool approval",
                    &one_line(&sentence),
                    self.width,
                    self.palette,
                );
                self.append_lines(&card);
                self.append_note("answer it in Aleph desktop · the daemon API has no CLI endpoint");
                self.flush_pending(true);
            }
            CliEvent::ToolApprovalResolved { approved } => {
                self.close_text();
                self.refresh_width();
                let message = format!(
                    "tool approval {}",
                    if approved { "granted" } else { "denied" }
                );
                self.append_note(&message);
                self.flush_pending(true);
            }
            CliEvent::Ignore => {}
        }
        true
    }
}

/// Tool names/hints/errors are single-line terminal text: no escapes,
/// no newlines, no tabs.
fn one_line(text: &str) -> String {
    ui::sanitize_terminal(text)
        .replace('\n', " ")
        .replace('\t', " ")
        .trim()
        .to_string()
}

// ------------------------------------------------------------------ repl

/// Open the interactive agent window: the full-window TUI when the terminal
/// supports it, the line editor otherwise (`--plain`, a pipe, `TERM=dumb`).
pub fn interactive(
    rt: &tokio::runtime::Runtime,
    config: &mut GlobalConfig,
    backend: Backend,
    options: ChatOptions,
    plain: bool,
) -> Result<(), String> {
    if crate::tui::supported_from_env(plain) {
        crate::tui::run(rt, config, backend, options)
    } else {
        repl(rt, config, backend, options)
    }
}

/// `haru --demo`: the interactive window on a scripted stream, or a plain
/// replay when there is no terminal.
pub fn demo(
    rt: &tokio::runtime::Runtime,
    config: &mut GlobalConfig,
    dir: String,
    plain: bool,
) -> Result<(), String> {
    let options = ChatOptions {
        dir,
        prompt: None,
        thread: None,
        kind: None,
        apply: false,
        model: None,
        provider: None,
    };
    crate::tui::demo(rt, config, options, plain)
}

/// The model label the header and the status line share.
pub fn model_label(config: &GlobalConfig, options: &ChatOptions) -> String {
    if let Some(model) = &options.model {
        model.clone()
    } else if config.is_connected() {
        format!("{} / {}", config.provider.id, config.provider.model)
    } else {
        "desktop default".to_string()
    }
}

/// The run request shared by the interactive TUI, the line REPL and the
/// one-shot paths: explicit flags win, then the connected provider, then the
/// desktop's own configuration.
pub fn build_run_request(
    config: &GlobalConfig,
    options: &ChatOptions,
    thread: &str,
    prompt: &str,
) -> RunRequest {
    let connected = config.is_connected();
    RunRequest {
        dir: options.dir.clone(),
        prompt: prompt.to_string(),
        thread_id: Some(thread.to_string()),
        provider: options
            .provider
            .clone()
            .or_else(|| connected.then(|| config.provider.id.clone())),
        model: options
            .model
            .clone()
            .or_else(|| connected.then(|| config.provider.model.clone())),
        endpoint: connected.then(|| config.provider.endpoint.clone()),
        api_key: config.resolved_api_key(),
        mode: Some("build".to_string()),
        kind: options.kind.clone(),
        apply: options.apply,
    }
}

pub fn repl(
    rt: &tokio::runtime::Runtime,
    config: &mut GlobalConfig,
    backend: Backend,
    mut options: ChatOptions,
) -> Result<(), String> {
    let mut thread = options
        .thread
        .clone()
        .unwrap_or_else(|| format!("cli-{}", Uuid::new_v4().simple()));
    let mut model_name = model_label(config, &options);
    ui::header(&model_name, &options.dir, &backend.label(), &thread);

    if !config.is_connected() {
        ui::note(
            "no CLI provider pinned; runs use the desktop's configured provider. `haru connect` pins one.",
        );
        println!();
    }

    if let Some(prompt) = options.prompt.take() {
        let failed = run_turn(
            rt,
            config,
            &backend,
            &options,
            &thread,
            &prompt,
            &model_name,
            &mut None,
        )?;
        return if failed {
            Err("run failed".to_string())
        } else {
            Ok(())
        };
    }

    let editor_config = Config::builder()
        .bracketed_paste(true)
        .completion_type(rustyline::CompletionType::Circular)
        .build();
    let mut editor: Editor<SlashHelper, DefaultHistory> =
        Editor::with_config(editor_config).map_err(|e| e.to_string())?;
    editor.set_helper(Some(SlashHelper));
    let _ = editor.history_mut().set_max_len(1000);
    let history = haru_config::dir().join("history.txt");
    let _ = editor.load_history(&history);

    let mut last_error: Option<String> = None;
    let mut ctrl_c = CtrlCState::default();
    loop {
        let line = match editor.readline("haru › ") {
            Ok(line) => {
                ctrl_c.on_line();
                line
            }
            Err(ReadlineError::Interrupted) => match ctrl_c.on_interrupted() {
                IdleCtrlC::Exit => break,
                IdleCtrlC::Hint => {
                    println!("{}", ui::dim("^C · again to exit"));
                    continue;
                }
            },
            Err(ReadlineError::Eof) => break,
            Err(error) => {
                ui::error(&format!("input: {error}"));
                break;
            }
        };
        let cleaned = sanitize_input(&line);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            continue;
        }
        // History file format is one entry per line: store a single-line
        // rendering; the prompt sent to the model keeps its newlines.
        let history_entry = trimmed.replace('\n', " ");
        let _ = editor.add_history_entry(&history_entry);
        let _ = editor.save_history(&history);

        // Slash commands are single-line only; a multiline paste that
        // happens to start with '/' is a prompt, not a command.
        if !trimmed.contains('\n') {
            if let Some(command) = trimmed.strip_prefix('/') {
                let (name, rest) = command.split_once(' ').unwrap_or((command, ""));
                match name {
                    "exit" | "quit" => break,
                    "help" => help(),
                    "new" => {
                        thread = format!("cli-{}", Uuid::new_v4().simple());
                        println!("  {} {}", ui::dim("thread"), thread);
                    }
                    "dir" => {
                        let path = rest.trim();
                        if path.is_empty() {
                            println!("  {} {}", ui::dim("project"), options.dir);
                        } else if std::path::Path::new(path).is_dir() {
                            options.dir = path.to_string();
                            println!("  {} {}", ui::dim("project"), options.dir);
                        } else {
                            ui::error(&format!("not a directory: {path}"));
                        }
                    }
                    "model" => {
                        let model = rest.trim();
                        if model.is_empty() {
                            println!("  {} {}", ui::dim("model"), model_name);
                        } else {
                            options.model = Some(model.to_string());
                            config.provider.model = model.to_string();
                            let _ = config.save();
                            model_name = model.to_string();
                            println!("  {} {}", ui::dim("model"), model);
                        }
                    }
                    "provider" => {
                        let provider = rest.trim();
                        if provider.is_empty() {
                            println!(
                                "  {} {}",
                                ui::dim("provider"),
                                if config.provider.id.is_empty() {
                                    "desktop default"
                                } else {
                                    config.provider.id.as_str()
                                }
                            );
                        } else if let Err(error) =
                            crate::connect::run(crate::connect::ConnectArgs {
                                provider: Some(provider.to_string()),
                                model: None,
                                key: None,
                                endpoint: None,
                                no_test: false,
                            })
                        {
                            ui::error(&error);
                        }
                    }
                    "status" => {
                        println!("  {} {}", ui::dim("project"), options.dir);
                        println!("  {} {}", ui::dim("thread"), thread);
                        println!("  {} {}", ui::dim("backend"), backend.label());
                        if let Some(error) = &last_error {
                            println!("  {} {}", ui::dim("last error"), ui::red(error));
                        }
                    }
                    "search" => {
                        let needle = rest.trim();
                        let entries = collect_history(&editor);
                        let hits = search_history(&entries, needle, true);
                        if hits.is_empty() {
                            ui::note(&format!("no history matches '{needle}'"));
                        } else {
                            for (_, entry) in hits.iter().take(20) {
                                println!("  {}", ui::dim(entry));
                            }
                        }
                    }
                    "telemetry" => {
                        if let Err(error) = crate::telemetry_cmd::print_summary(7) {
                            ui::error(&error);
                        }
                    }
                    "update" => {
                        if let Err(error) = crate::update::run(config, false) {
                            ui::error(&error);
                        }
                    }
                    "clear" => {
                        print!("\x1b[2J\x1b[H");
                        let _ = std::io::stdout().flush();
                        ui::header(&model_name, &options.dir, &backend.label(), &thread);
                    }
                    _ => ui::error(&format!("unknown command /{name} · /help")),
                }
                continue;
            }
        }

        let failed = run_turn(
            rt,
            config,
            &backend,
            &options,
            &thread,
            trimmed,
            &model_name,
            &mut last_error,
        )?;
        if failed {
            ui::note("the thread keeps its context; adjust and send again");
        }
        println!();
    }
    Ok(())
}

fn collect_history(editor: &Editor<SlashHelper, DefaultHistory>) -> Vec<String> {
    let history = editor.history();
    let mut entries = Vec::with_capacity(history.len());
    for index in 0..history.len() {
        if let Ok(Some(found)) = history.get(index, SearchDirection::Reverse) {
            entries.push(found.entry.into_owned());
        }
    }
    entries
}

fn run_turn(
    rt: &tokio::runtime::Runtime,
    config: &mut GlobalConfig,
    backend: &Backend,
    options: &ChatOptions,
    thread: &str,
    prompt: &str,
    model_label: &str,
    last_error: &mut Option<String>,
) -> Result<bool, String> {
    let request = build_run_request(config, options, thread, prompt);
    let mut printer = Printer::new(
        std::io::stdout(),
        ui::palette(),
        ui::width(),
        model_label.to_string(),
        options.dir.clone(),
    );
    printer.begin();
    let result = rt.block_on(backend.run_rich(&request, &mut |event| printer.cli_event(event)));
    match result {
        Ok(run) => {
            let failed = run.status == "failed" || run.status == "cancelled";
            if run.status == "queued" {
                printer.finish_all();
                return Ok(true);
            }
            if !failed {
                if !printer.any_text && !printer.summary.trim().is_empty() {
                    println!();
                    let summary = printer.summary.trim().to_string();
                    printer.print_summary_text(&summary);
                }
                printer.finish_all();
                ui::footer(
                    printer.turns.max(1),
                    printer.tool_calls.max(printer.tool_events),
                    printer.tokens,
                    printer.started.elapsed().as_millis(),
                );
            } else {
                printer.finish_all();
                if let Some(error) = run.error {
                    ui::error(&error);
                    *last_error = Some(error);
                }
            }
            crate::telemetry_cmd::maybe_sync(rt, config);
            Ok(failed)
        }
        Err(error) => {
            printer.finish_all();
            ui::error(&error);
            *last_error = Some(error);
            Ok(true)
        }
    }
}

fn help() {
    println!();
    println!("  {}", ui::bold("commands"));
    for (command, detail) in SLASH_COMMANDS {
        println!(
            "  {}  {}",
            ui::accent(format!("{command:<16}")),
            ui::dim(detail)
        );
    }
    println!();
    println!("  {}", ui::dim(ui::input_hint(ui::palette())));
    println!(
        "  {}",
        ui::dim("Enter sends · trailing \\ or an open ``` continues · Ctrl+R searches history")
    );
    println!(
        "  {}",
        ui::dim("Ctrl+C stops a streaming run; at the prompt it clears the line (again exits). Ctrl+D exits.")
    );
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printer_plain() -> Printer<Vec<u8>> {
        Printer::new(
            Vec::new(),
            Palette::PLAIN,
            80,
            "model-x".to_string(),
            "C:\\work\\proj".to_string(),
        )
    }

    fn out(printer: &Printer<Vec<u8>>) -> String {
        String::from_utf8(printer.sink.clone()).unwrap()
    }

    #[test]
    fn slash_candidates_and_hints() {
        assert!(slash_candidates("/he").iter().any(|(n, _)| *n == "/help"));
        assert!(slash_candidates("/xyz").is_empty());
        assert_eq!(slash_hint("/he", 3).as_deref(), Some("lp"));
        assert_eq!(slash_hint("/help", 5).as_deref(), Some(""));
        assert_eq!(slash_hint("hello", 5), None);
        assert_eq!(slash_hint("/dir src", 8), None);
        assert_eq!(slash_hint("/h", 1), None);
    }

    #[test]
    fn history_helpers() {
        let entries = vec![
            "fix the build".to_string(),
            "run the tests".to_string(),
            "fix the lint".to_string(),
        ];
        assert_eq!(newest_history_match(&entries, "fix"), Some("fix the lint"));
        assert_eq!(newest_history_match(&entries, ""), None);
        assert_eq!(newest_history_match(&entries, "nope"), None);
        let hits = search_history(&entries, "fix", true);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].1, "fix the lint"); // newest first
        let hits = search_history(&entries, "fix", false);
        assert_eq!(hits[0].1, "fix the build");
    }

    #[test]
    fn path_candidates_match_prefix_and_mark_dirs() {
        let root = std::env::temp_dir().join(format!("haru-chat-test-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(root.join("alpha")).unwrap();
        std::fs::write(root.join("alpine.txt"), "x").unwrap();
        std::fs::write(root.join("beta.txt"), "x").unwrap();
        let prefix = format!("{}\\al", root.display());
        let got = path_candidates(&prefix);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got
            .iter()
            .any(|p| p.ends_with("alpha/") || p.ends_with("alpha\\")));
        assert!(got.iter().any(|p| p.ends_with("alpine.txt")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn incomplete_input_detection() {
        assert!(input_incomplete("continue \\"));
        assert!(!input_incomplete("escaped \\\\"));
        assert!(input_incomplete("```rust\ncode"));
        assert!(!input_incomplete("```rust\ncode\n```"));
        assert!(!input_incomplete("plain prompt"));
        assert!(!input_incomplete(""));
    }

    #[test]
    fn sanitize_input_strips_paste_markers_and_controls() {
        let pasted = "\x1b[200~hello\x1b]0;title\x07 world\x1b[201~";
        assert_eq!(sanitize_input(pasted), "hello world");
        let multi = "line one\nline\ttwo\r\nline three";
        assert_eq!(sanitize_input(multi), "line one\nline\ttwo\nline three");
        assert_eq!(sanitize_input("\u{FEFF}prompt"), "prompt");
    }

    #[test]
    fn idle_ctrl_c_needs_two_consecutive_presses() {
        let mut c = CtrlCState::default();
        assert_eq!(c.on_interrupted(), IdleCtrlC::Hint);
        assert_eq!(c.on_interrupted(), IdleCtrlC::Exit);
        c.on_line();
        assert_eq!(c.on_interrupted(), IdleCtrlC::Hint);
    }

    #[test]
    fn one_line_flattens_multiline_text() {
        assert_eq!(one_line("a\nb\tc"), "a b c");
        assert_eq!(one_line("\x1b[31mred\x1b[0m"), "red");
    }

    #[test]
    fn printer_streams_markdown_without_escapes_in_plain_mode() {
        let mut p = printer_plain();
        p.begin();
        for chunk in [
            "# Ti",
            "tle\n\nsome **bo",
            "ld** text and `co",
            "de`.\n",
            "```\nfn main() {}\n```\n",
        ] {
            p.event(StreamEvent::Text(chunk.to_string()));
        }
        p.event(StreamEvent::Finish {
            summary: String::new(),
        });
        p.finish_all();
        let text = out(&p);
        assert!(!text.contains('\x1b'), "{text:?}");
        assert!(text.contains("Title"), "{text}");
        assert!(text.contains("some bold text and code."), "{text}");
        assert!(text.contains("fn main() {}"), "{text}");
        // No full-screen clear anywhere in streaming output.
        assert!(!text.contains("\x1b[2J"));
    }

    #[test]
    fn printer_flushes_text_before_tool_line() {
        let mut p = printer_plain();
        p.event(StreamEvent::Text("partial answer".to_string()));
        p.event(StreamEvent::ToolStart {
            name: "view_file".to_string(),
            hint: "src/main.rs".to_string(),
        });
        p.event(StreamEvent::ToolEnd {
            name: "view_file".to_string(),
            ok: true,
            error: None,
        });
        p.finish_all();
        let text = out(&p);
        let answer = text.find("partial answer").unwrap();
        let tool = text.find("view_file").unwrap();
        assert!(answer < tool, "{text}");
        assert!(text.contains('✓'), "{text}");
    }

    #[test]
    fn printer_stopped_is_distinct_from_error() {
        let mut p = printer_plain();
        p.event(StreamEvent::Text("working".to_string()));
        p.event(StreamEvent::Error("stopped".to_string()));
        p.finish_all();
        let text = out(&p);
        assert!(text.contains("stopped"), "{text}");
        assert!(text.contains('■'), "{text}");
        assert!(!text.contains('✗'), "{text}");
    }

    #[test]
    fn printer_error_line_uses_red_cross() {
        let mut p = printer_plain();
        p.event(StreamEvent::Error("boom\nDetails".to_string()));
        p.finish_all();
        let text = out(&p);
        assert!(text.contains('✗'), "{text}");
        assert!(text.contains("boom Details"), "{text}");
    }

    #[test]
    fn printer_colour_mode_shows_status_without_clear_screen() {
        let mut p = Printer::new(
            Vec::new(),
            Palette::COLOUR,
            80,
            "model-x".to_string(),
            "C:\\work\\proj".to_string(),
        );
        p.begin();
        p.event(StreamEvent::Text("hello\n".to_string()));
        p.event(StreamEvent::Finish {
            summary: String::new(),
        });
        p.finish_all();
        let text = out(&p);
        assert!(!text.contains("\x1b[2J"), "{text:?}");
        assert!(text.contains("model-x"), "{text}");
        assert!(text.contains("proj"), "{text}");
        assert!(text.contains("hello"), "{text}");
        // Status suspends with clear-to-eol (never a screen clear).
        assert!(text.contains("\x1b[K"), "{text:?}");
    }

    #[test]
    fn printer_summary_fallback_renders_markdown() {
        let mut p = printer_plain();
        p.print_summary_text("**done** in style");
        p.finish_all();
        let text = out(&p);
        assert!(text.contains("done in style"), "{text}");
        assert!(!text.contains("**"), "{text}");
    }

    struct CountingSink {
        bytes: Vec<u8>,
        flushes: usize,
        writes: usize,
    }
    impl Write for CountingSink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.writes += 1;
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.flushes += 1;
            Ok(())
        }
    }

    #[test]
    fn printer_coalesces_token_flushes() {
        let mut p = Printer::new(
            CountingSink {
                bytes: Vec::new(),
                flushes: 0,
                writes: 0,
            },
            Palette::PLAIN,
            80,
            "m".to_string(),
            "proj".to_string(),
        );
        // 2000 small tokens with no newlines until the end: the old
        // printer flushed the sink per token; this one must not.
        for _ in 0..500 {
            p.event(StreamEvent::Text("word ".to_string()));
        }
        p.event(StreamEvent::Text("\n".to_string()));
        p.finish_all();
        let sink = &p.sink;
        assert!(
            sink.flushes <= 12,
            "flushes {} for 501 tokens",
            sink.flushes
        );
        assert!(sink.writes <= 12, "writes {}", sink.writes);
        assert!(sink.bytes.len() > 2000);
    }

    #[test]
    fn printer_plan_event_renders_card_header_and_steps() {
        let mut p = printer_plain();
        assert!(p.cli_event(CliEvent::Plan {
            plan_id: "p1".into(),
            goal: "ship the UI".into(),
            steps: vec!["first step".into(), "second step".into()],
        }));
        p.finish_all();
        let text = out(&p);
        assert!(text.contains("plan · ship the UI"), "{text}");
        assert!(text.contains("┌─ plan"), "{text}");
        assert!(text.contains("1. first step"), "{text}");
        assert!(text.contains("2. second step"), "{text}");
        assert!(text.contains('└'), "{text}");
        assert!(!text.contains('\x1b'), "{text:?}");
    }

    #[test]
    fn printer_tool_approval_events_render_card_and_resolution() {
        let mut p = printer_plain();
        p.cli_event(CliEvent::ToolApproval {
            approval_id: "a1".into(),
            sentence: "Haru wants to run rm -rf build".into(),
        });
        p.cli_event(CliEvent::ToolApprovalResolved { approved: false });
        p.finish_all();
        let text = out(&p);
        assert!(text.contains("approval needed"), "{text}");
        assert!(text.contains("Haru wants to run rm -rf build"), "{text}");
        assert!(text.contains("no CLI endpoint"), "{text}");
        assert!(text.contains("tool approval denied"), "{text}");
        assert!(!text.contains('\x1b'), "{text:?}");
    }

    #[test]
    fn printer_rich_stream_still_renders_flat_events() {
        let mut p = printer_plain();
        p.cli_event(CliEvent::Stream(StreamEvent::Text(
            "hello **world**\n".to_string(),
        )));
        p.cli_event(CliEvent::Finish(String::new()));
        p.finish_all();
        let text = out(&p);
        assert!(text.contains("hello world"), "{text}");
    }

    #[test]
    fn printer_ledger_progress_is_a_quiet_counts_note() {
        let mut p = printer_plain();
        p.cli_event(CliEvent::Stream(StreamEvent::Ledger(
            crate::client::LedgerProgress {
                open: 2,
                accepted: 1,
                evidence: 3,
                ..Default::default()
            },
        )));
        p.finish_all();
        let text = out(&p);
        assert!(
            text.contains("ledger · 2 open · 1 accepted · 3 evidence"),
            "{text}"
        );
        // Progress only: no success mark, no titles, no terminal state.
        assert!(!text.contains('✓'), "{text}");
        assert_eq!(p.state, RunState::Idle);
    }

    #[test]
    fn printer_ignores_rich_events_with_nothing_to_render() {
        let mut p = printer_plain();
        assert!(p.cli_event(CliEvent::Ignore));
        p.finish_all();
        assert_eq!(out(&p), "");
    }

    #[test]
    fn printer_cards_fit_narrow_width() {
        let mut p = Printer::new(
            Vec::new(),
            Palette::PLAIN,
            24,
            "m".to_string(),
            "proj".to_string(),
        );
        p.cli_event(CliEvent::Plan {
            plan_id: "p1".into(),
            goal: "a goal long enough to need wrapping on a narrow terminal".into(),
            steps: vec!["a step that is long enough to wrap several times over".into()],
        });
        p.cli_event(CliEvent::ToolApproval {
            approval_id: "a1".into(),
            sentence: "run a command with a long description attached".into(),
        });
        p.cli_event(CliEvent::ToolApprovalResolved { approved: true });
        p.finish_all();
        let text = out(&p);
        assert!(!text.is_empty());
        for line in text.lines() {
            assert!(
                ui::visible_width(line) <= 24,
                "line wider than 24: {line:?} in {text}"
            );
        }
    }
}
